"""Shared peer traffic rate-limit application via traffic-weir.

Single source of truth for applying a per-peer rate limit.  Both the
`/set_peer_rate_limit` HTTP route and the PeerJobs scheduler (the `rate_limit`
job action) call this, so the privileged traffic-weir invocation and the
database bookkeeping can never drift between the two callers.
"""
import asyncio
import json
import logging
import os

from ..DataBase.Accessors import get_db

# Mirror the route's import fallback: every command here is privileged, so a
# direct sudo invocation is the correct degradation when the SecureCommand
# wrapper is unavailable (the sudoers entries pin the specific binaries).
try:
    from ..Security import execute_secure_command
except ImportError:
    def execute_secure_command(command, args=None, **kwargs):
        import subprocess
        if args is None:
            args = []
        stdin_input = kwargs.get('stdin_input')
        timeout = kwargs.get('timeout')
        if not command.startswith('/'):
            command = '/WireGate/' + command
        cmd = ['sudo', '-n', command] + args
        result = subprocess.run(
            cmd,
            input=stdin_input,
            capture_output=True,
            text=True,
            timeout=timeout,
        )
        return {
            'success': result.returncode == 0,
            'stdout': result.stdout,
            'stderr': result.stderr,
            'returncode': result.returncode,
        }

logger = logging.getLogger('wiregate')

TRAFFIC_WEIR_BIN = '/WireGate/traffic-weir'
SUCCESS_MSG = (
    "Successfully configured rate limiting for peer {peer} on interface {iface}"
)
BATCH_SUCCESS_MSG = (
    "Batch mode successfully configured rate limiting for {count} peer(s) "
    "on interface {iface}"
)
REMOVE_SUCCESS_MSG = (
    "Successfully removed rate limits for peer {peer} on interface {iface}"
)
REMOVE_BATCH_SUCCESS_MSG = (
    "Batch mode successfully removed rate limits for {count} peer(s) "
    "on interface {iface}"
)
# Per-peer subprocess overhead dominates at scale; batch one interface in one spawn.
DEFAULT_BATCH_TIMEOUT_SEC = int(os.environ.get('WIREGATE_WEIR_BATCH_TIMEOUT', '900'))
MIN_BATCH_TIMEOUT_SEC = 120
DEFAULT_SINGLE_TIMEOUT_SEC = int(os.environ.get('WIREGATE_WEIR_TIMEOUT', '120'))
WEIR_RETRY_ATTEMPTS = max(1, int(os.environ.get('WIREGATE_WEIR_RETRIES', '3')))
WEIR_RETRY_DELAY_SEC = float(os.environ.get('WIREGATE_WEIR_RETRY_DELAY', '0.25'))

_interface_locks: dict[str, asyncio.Lock] = {}
_interface_locks_guard = asyncio.Lock()


def _peer_success_message(peer_id: str, interface_name: str) -> str:
    return SUCCESS_MSG.format(peer=peer_id, iface=interface_name)


def _interface_from_args(args):
    for idx, arg in enumerate(args):
        if arg in ('-interface', '--interface') and idx + 1 < len(args):
            return args[idx + 1]
    return None


async def _get_interface_lock(interface_name: str) -> asyncio.Lock:
    async with _interface_locks_guard:
        lock = _interface_locks.get(interface_name)
        if lock is None:
            lock = asyncio.Lock()
            _interface_locks[interface_name] = lock
        return lock


def _run_traffic_weir(args, stdin_input=None, timeout=None):
    if timeout is None:
        timeout = DEFAULT_SINGLE_TIMEOUT_SEC
    return execute_secure_command(
        TRAFFIC_WEIR_BIN,
        args,
        stdin_input=stdin_input,
        timeout=timeout,
    )


async def _run_traffic_weir_async(args, stdin_input=None, timeout=None):
    from ..Security import async_execute_secure_command
    return await async_execute_secure_command(
        TRAFFIC_WEIR_BIN,
        args,
        stdin_input=stdin_input,
        timeout=timeout,
    )


async def _run_traffic_weir_locked(args, stdin_input=None, timeout=None):
    """Serialize traffic-weir per interface and retry transient tc failures."""
    interface_name = _interface_from_args(args)
    if not interface_name:
        return await _run_traffic_weir_async(args, stdin_input, timeout)

    lock = await _get_interface_lock(interface_name)
    async with lock:
        last_result = None
        for attempt in range(WEIR_RETRY_ATTEMPTS):
            last_result = await _run_traffic_weir_async(args, stdin_input, timeout)
            if last_result.get('returncode') == 0:
                return last_result
            if attempt + 1 < WEIR_RETRY_ATTEMPTS:
                delay = WEIR_RETRY_DELAY_SEC * (attempt + 1)
                logger.warning(
                    "traffic-weir attempt %d/%d failed on %s; retrying in %.2fs",
                    attempt + 1,
                    WEIR_RETRY_ATTEMPTS,
                    interface_name,
                    delay,
                )
                await asyncio.sleep(delay)
        return last_result


def _interpret_traffic_weir_result(result, interface_name, peer_id=None, cmd=None):
    if peer_id is not None:
        success_msg = _peer_success_message(peer_id, interface_name)
        if success_msg in result.get('stdout', ''):
            return True, success_msg
    if result.get('returncode') == 0:
        if peer_id is not None:
            return True, _peer_success_message(peer_id, interface_name)
        return True, result.get('stdout', '').strip() or 'traffic-weir succeeded'
    cmd_text = ' '.join(cmd) if cmd else TRAFFIC_WEIR_BIN
    return False, (
        f"Failed to set rate limits. Exit code: {result.get('returncode')}\n"
        f"stdout: {result.get('stdout')}\n"
        f"stderr: {result.get('stderr')}\n"
        f"Command: {cmd_text}"
    )


def _build_single_peer_args(
    configuration,
    peer_id,
    upload_rate,
    download_rate,
    allowed_ips,
    scheduler_type,
    protocol,
):
    return [
        '-interface', configuration.Name,
        '-peer', peer_id,
        '-upload-rate', str(upload_rate),
        '-download-rate', str(download_rate),
        '-protocol', protocol,
        '-scheduler', scheduler_type,
        '-allowed-ips', allowed_ips,
    ]


async def apply_peer_rate_limit_weir(
    configuration,
    peer_id,
    upload_rate,
    download_rate,
    allowed_ips,
    scheduler_type="htb",
    protocol=None,
):
    """Run traffic-weir for one peer without touching the database."""
    if protocol is None:
        protocol = configuration.get_iface_proto()
    if protocol is None:
        return False, (
            f"Cannot determine protocol for interface '{configuration.Name}': "
            f"the WireGuard configuration file is missing or unreadable."
        )
    if protocol not in ("wg", "awg"):
        return False, f"Invalid or unsupported protocol: {protocol}"
    if not allowed_ips:
        return False, "No allowed IPs found for peer"

    cmd_args = _build_single_peer_args(
        configuration,
        peer_id,
        upload_rate,
        download_rate,
        allowed_ips,
        scheduler_type,
        protocol,
    )
    result = await _run_traffic_weir_locked(cmd_args)
    return _interpret_traffic_weir_result(
        result,
        configuration.Name,
        peer_id=peer_id,
        cmd=[TRAFFIC_WEIR_BIN] + cmd_args,
    )


async def reapply_rate_limits_batch(configuration, peer_records, timeout=None):
    """Reapply stored rate limits for many peers in one traffic-weir invocation."""
    entries = []
    for peer in peer_records:
        peer_id = peer.get('id')
        allowed_ips = peer.get('allowed_ip')
        if not peer_id or not allowed_ips:
            logger.warning(
                "Skipping peer %s - missing id or allowed_ip for batch weir",
                peer_id or peer.get('name', '?'),
            )
            continue
        entries.append({
            'peer': peer_id,
            'upload_rate': int(peer.get('upload_rate_limit', 0) or 0),
            'download_rate': int(peer.get('download_rate_limit', 0) or 0),
            'allowed_ips': allowed_ips,
            'scheduler': peer.get('scheduler_type', 'htb') or 'htb',
        })

    if not entries:
        return True, "No rate-limited peers to reapply"

    protocol = configuration.get_iface_proto()
    if protocol is None:
        return False, (
            f"Cannot determine protocol for interface '{configuration.Name}': "
            f"the WireGuard configuration file is missing or unreadable."
        )
    if protocol not in ("wg", "awg"):
        return False, f"Invalid or unsupported protocol: {protocol}"

    stdin_json = json.dumps(entries, separators=(',', ':'))
    cmd_args = [
        '-interface', configuration.Name,
        '-protocol', protocol,
        '-batch',
    ]
    if timeout is None:
        # ~50ms budget per peer plus spawn overhead; clamp to a sane range.
        timeout = max(
            MIN_BATCH_TIMEOUT_SEC,
            min(DEFAULT_BATCH_TIMEOUT_SEC, 30 + len(entries) * 2),
        )

    logger.info(
        "Batch reapplying rate limits for %d peer(s) on %s (timeout=%ds)",
        len(entries),
        configuration.Name,
        timeout,
    )
    result = await _run_traffic_weir_locked(
        cmd_args,
        stdin_input=stdin_json,
        timeout=timeout,
    )
    batch_msg = BATCH_SUCCESS_MSG.format(count=len(entries), iface=configuration.Name)
    if batch_msg in result.get('stdout', '') and result.get('returncode') == 0:
        return True, batch_msg
    return _interpret_traffic_weir_result(
        result,
        configuration.Name,
        cmd=[TRAFFIC_WEIR_BIN] + cmd_args,
    )


async def _batch_update_rate_limits_db(manager, table_name, db_updates):
    """Apply many peer rate-limit DB updates in one transaction when supported."""
    if not db_updates:
        return True
    batch_fn = getattr(manager, 'update_records_batch', None)
    if callable(batch_fn):
        return await batch_fn(table_name, db_updates, invalidate_cache=False)
    for peer_id, updates in db_updates:
        if not await manager.update_record(table_name, peer_id, updates):
            return False
    return True


async def _invalidate_table_cache(manager, table_name):
    invalidate_fn = getattr(manager, '_invalidate_cache', None)
    if not callable(invalidate_fn):
        return
    result = invalidate_fn(table_name)
    if asyncio.iscoroutine(result):
        await result


async def apply_peer_rate_limits_batch(configuration, peer_entries):
    """Apply rate limits to many peers: DB updates then one traffic-weir -batch call."""
    if not peer_entries:
        return False, "No peers provided for batch rate limit"

    protocol = configuration.get_iface_proto()
    if protocol is None:
        return False, (
            f"Cannot determine protocol for interface '{configuration.Name}': "
            f"the WireGuard configuration file is missing or unreadable."
        )
    if protocol not in ("wg", "awg"):
        return False, f"Invalid or unsupported protocol: {protocol}"

    manager = await get_db()
    batch_records = []
    db_updates = []
    for entry in peer_entries:
        peer_key = entry.get('peer_key') if isinstance(entry, dict) else entry.peer_key
        upload_rate = entry.get('upload_rate') if isinstance(entry, dict) else entry.upload_rate
        download_rate = entry.get('download_rate') if isinstance(entry, dict) else entry.download_rate
        scheduler_type = (
            entry.get('scheduler_type', 'htb')
            if isinstance(entry, dict)
            else entry.scheduler_type
        )

        found, peer = configuration.searchPeer(peer_key)
        if not found:
            return False, (
                f"Peer {peer_key} not found in interface {configuration.Name}"
            )
        if not peer.allowed_ip:
            return False, f"No allowed IPs found for peer {peer.id}"

        updates = {
            'upload_rate_limit': upload_rate,
            'download_rate_limit': download_rate,
            'scheduler_type': scheduler_type,
        }
        db_updates.append((peer.id, updates))
        batch_records.append({
            'id': peer.id,
            'allowed_ip': peer.allowed_ip,
            'upload_rate_limit': upload_rate,
            'download_rate_limit': download_rate,
            'scheduler_type': scheduler_type,
        })

    if not await _batch_update_rate_limits_db(
        manager, configuration.Name, db_updates
    ):
        return False, "Failed to update rate limits in database (batch)"
    await _invalidate_table_cache(manager, configuration.Name)

    return await reapply_rate_limits_batch(configuration, batch_records)


async def remove_peer_rate_limit_weir(
    configuration,
    peer_id,
    allowed_ips,
    scheduler_type="htb",
    protocol=None,
):
    """Run traffic-weir remove for one peer without touching the database."""
    if protocol is None:
        protocol = configuration.get_iface_proto()
    if protocol is None:
        return False, (
            f"Cannot determine protocol for interface '{configuration.Name}': "
            f"the WireGuard configuration file is missing or unreadable."
        )
    if protocol not in ("wg", "awg"):
        return False, f"Invalid or unsupported protocol: {protocol}"
    if not allowed_ips:
        return False, "No allowed IPs found for peer"

    cmd_args = [
        '-interface', configuration.Name,
        '-peer', peer_id,
        '-protocol', protocol,
        '-scheduler', scheduler_type,
        '-allowed-ips', allowed_ips,
        '-remove',
    ]
    result = await _run_traffic_weir_locked(cmd_args)
    success_msg = REMOVE_SUCCESS_MSG.format(peer=peer_id, iface=configuration.Name)
    if success_msg in result.get('stdout', '') and result.get('returncode') == 0:
        return True, success_msg
    return _interpret_traffic_weir_result(
        result,
        configuration.Name,
        peer_id=peer_id,
        cmd=[TRAFFIC_WEIR_BIN] + cmd_args,
    )


async def apply_peer_rate_limit(configuration, peer, upload_rate, download_rate,
                                scheduler_type="htb"):
    """Apply a traffic-weir rate limit to a peer and persist it.

    Returns (success: bool, message: str).  Validates the peer's allowed-ips and
    interface protocol, stores the rates on the peer record, then runs the
    privileged traffic-weir binary.
    """
    allowed_ips = peer.allowed_ip
    if not allowed_ips:
        return False, "No allowed IPs found for peer"

    protocol = configuration.get_iface_proto()
    if protocol is None:
        return False, (
            f"Cannot determine protocol for interface '{configuration.Name}': "
            f"the WireGuard configuration file is missing or unreadable. "
            f"Ensure /etc/wireguard/{configuration.Name}.conf exists and the "
            f"wiregate user has read access to it."
        )
    if protocol not in ("wg", "awg"):
        return False, f"Invalid or unsupported protocol: {protocol}"

    manager = await get_db()
    updates = {
        'upload_rate_limit': upload_rate,
        'download_rate_limit': download_rate,
        'scheduler_type': scheduler_type,
    }
    if not await manager.update_record(configuration.Name, peer.id, updates):
        return False, f"Failed to update rate limits in database for peer {peer.id}"

    return await apply_peer_rate_limit_weir(
        configuration,
        peer.id,
        upload_rate,
        download_rate,
        allowed_ips,
        scheduler_type=scheduler_type,
        protocol=protocol,
    )


async def remove_peer_rate_limits_batch(configuration, peer_entries):
    """Remove rate limits for many peers: one DB batch then one traffic-weir -batch."""
    if not peer_entries:
        return False, "No peers provided for batch rate limit removal"

    protocol = configuration.get_iface_proto()
    if protocol is None:
        return False, (
            f"Cannot determine protocol for interface '{configuration.Name}': "
            f"the WireGuard configuration file is missing or unreadable."
        )
    if protocol not in ("wg", "awg"):
        return False, f"Invalid or unsupported protocol: {protocol}"

    manager = await get_db()
    weir_entries = []
    db_updates = []

    for entry in peer_entries:
        peer_key = entry.get('peer_key') if isinstance(entry, dict) else entry.peer_key

        found, peer = configuration.searchPeer(peer_key)
        if not found:
            return False, (
                f"Peer {peer_key} not found in interface {configuration.Name}"
            )

        peer_data = await manager.get_record(configuration.Name, peer.id)
        allowed_ips = (peer_data or {}).get('allowed_ip') or peer.allowed_ip
        if not allowed_ips:
            return False, f"No allowed IPs found for peer {peer.id}"

        scheduler_type = (peer_data or {}).get('scheduler_type', 'htb') or 'htb'
        db_updates.append((peer.id, {
            'upload_rate_limit': None,
            'download_rate_limit': None,
            'scheduler_type': None,
        }))
        weir_entries.append({
            'peer': peer.id,
            'allowed_ips': allowed_ips,
            'scheduler': scheduler_type,
            'remove': True,
        })

    if not await _batch_update_rate_limits_db(
        manager, configuration.Name, db_updates
    ):
        return False, "Failed to clear rate limits in database (batch)"
    await _invalidate_table_cache(manager, configuration.Name)

    stdin_json = json.dumps(weir_entries, separators=(',', ':'))
    cmd_args = [
        '-interface', configuration.Name,
        '-protocol', protocol,
        '-batch',
    ]
    timeout = max(
        MIN_BATCH_TIMEOUT_SEC,
        min(DEFAULT_BATCH_TIMEOUT_SEC, 30 + len(weir_entries) * 2),
    )

    logger.info(
        "Batch removing rate limits for %d peer(s) on %s (timeout=%ds)",
        len(weir_entries),
        configuration.Name,
        timeout,
    )
    result = await _run_traffic_weir_locked(
        cmd_args,
        stdin_input=stdin_json,
        timeout=timeout,
    )
    batch_msg = REMOVE_BATCH_SUCCESS_MSG.format(
        count=len(weir_entries), iface=configuration.Name
    )
    if batch_msg in result.get('stdout', '') and result.get('returncode') == 0:
        return True, batch_msg
    return _interpret_traffic_weir_result(
        result,
        configuration.Name,
        cmd=[TRAFFIC_WEIR_BIN] + cmd_args,
    )
