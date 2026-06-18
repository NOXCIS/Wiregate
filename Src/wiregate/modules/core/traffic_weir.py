"""Shared peer traffic rate-limit application via traffic-weir.

Single source of truth for applying a per-peer rate limit.  Both the
`/set_peer_rate_limit` HTTP route and the PeerJobs scheduler (the `rate_limit`
job action) call this, so the privileged traffic-weir invocation and the
database bookkeeping can never drift between the two callers.
"""
import logging

from ..DataBase import get_redis_manager

# Mirror the route's import fallback: every command here is privileged, so a
# direct sudo invocation is the correct degradation when the SecureCommand
# wrapper is unavailable (the sudoers entries pin the specific binaries).
try:
    from ..Security import execute_secure_command
except ImportError:
    def execute_secure_command(command, args=None):
        import subprocess
        if args is None:
            args = []
        if not command.startswith('/'):
            command = '/WireGate/' + command
        cmd = ['sudo', '-n', command] + args
        result = subprocess.run(cmd, capture_output=True, text=True)
        return {
            'success': result.returncode == 0,
            'stdout': result.stdout,
            'stderr': result.stderr,
            'returncode': result.returncode,
        }

logger = logging.getLogger('wiregate')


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

    manager = await get_redis_manager()
    updates = {
        'upload_rate_limit': upload_rate,
        'download_rate_limit': download_rate,
        'scheduler_type': scheduler_type,
    }
    if not await manager.update_record(configuration.Name, peer.id, updates):
        return False, f"Failed to update rate limits in database for peer {peer.id}"

    cmd = [
        '/WireGate/traffic-weir',
        '-interface', configuration.Name,
        '-peer', peer.id,
        '-upload-rate', str(upload_rate),
        '-download-rate', str(download_rate),
        '-protocol', protocol,
        '-scheduler', scheduler_type,
        '-allowed-ips', allowed_ips,
    ]
    result = execute_secure_command(cmd[0], cmd[1:])

    success_msg = (
        f"Successfully configured rate limiting for peer {peer.id} "
        f"on interface {configuration.Name}"
    )
    if success_msg in result['stdout']:
        return True, success_msg
    if result['returncode'] != 0:
        return False, (
            f"Failed to set rate limits. Exit code: {result['returncode']}\n"
            f"stdout: {result['stdout']}\n"
            f"stderr: {result['stderr']}\n"
            f"Command: {' '.join(cmd)}"
        )
    return False, "Unexpected response from traffic-weir"
