"""
Tor service layer.

Framework-agnostic helpers for reading / writing / publishing the Tor configs,
controlling the torflux-managed processes, and reading logs. The FastAPI route
handlers in routes/tor_api.py stay thin by delegating here; recoverable problems
are raised as :class:`TorError` whose message is surfaced verbatim to the client.
"""
import os
import socket
import shutil
import logging
import subprocess
from collections import deque

from ..Config import (
    TORRC_PATH,
    DNS_TORRC_PATH,
    TORRC_STAGE_PATH,
    DNS_TORRC_STAGE_PATH,
    PUBLISH_TOR_CONFIG_SCRIPT,
    CAT_TOR_CONFIG_SCRIPT,
)
from ..Security import execute_secure_command
from ..Security.Validation import validate_filename
from .constants import TOR_CONTROL_PORTS, TOR_LOG_DIR, TORFLUX_BIN

logger = logging.getLogger('wiregate')


class TorError(Exception):
    """Recoverable Tor operation error whose message is surfaced to the client."""


def _validate_config_type(config_type: str) -> None:
    if config_type not in ('main', 'dns'):
        raise TorError("Invalid config type. Must be 'main' or 'dns'")


def stage_path_for(config_type: str) -> str:
    return TORRC_STAGE_PATH if config_type == 'main' else DNS_TORRC_STAGE_PATH


def published_path_for(config_type: str) -> str:
    return TORRC_PATH if config_type == 'main' else DNS_TORRC_PATH


def read_stage_template(config_type: str) -> str:
    """Read the staged input template the wiregate user owns. Returns '' if absent."""
    stage = stage_path_for(config_type)
    if not os.path.exists(stage):
        return ''
    with open(stage, 'r') as f:
        return f.read()


def read_live_config(config_type: str) -> str:
    """Read the live ``/etc/tor/{torrc,dnstorrc}`` content.

    There are two on-disk torrc files in this image:

      * stage  (/WireGate/tor/torrc)  -- the input template that wiregate.sh
                                         generates from WGD_* env vars. Tor
                                         never reads or writes this file.
      * live   (/etc/tor/torrc)       -- what `tor -f` actually reads, and what
                                         vanguards rewrites via SAVECONF after
                                         applying HSLayer2/3Nodes, NumEntryGuards,
                                         NumDirectoryGuards.

    The dashboard / API must report the live file: otherwise the operator sees
    the input template (no vanguards lines, original `MaxMemInQueues 128 MB`
    instead of the SAVECONF-canonicalised `MaxMemInQueues 134217728`, etc.) and
    concludes -- incorrectly -- that vanguards never applied.

    Tor's SAVECONF writes the live file with mode 0600 even though
    publish-tor-config.sh originally created it 0640, so the unprivileged
    `wiregate` user cannot read it directly. We invoke cat-tor-config.sh via the
    secure command executor (which routes the scoped sudoers helper through
    `sudo -n` and validates the `main`/`dns` argument), falling back to the
    staged template if the live file doesn't exist yet (early boot, before Tor
    has started).
    """
    if config_type not in ('main', 'dns'):
        raise ValueError("config_type must be 'main' or 'dns'")

    published = published_path_for(config_type)
    if not os.path.exists(published):
        # Live file not yet published -- fall back to the staged template, which
        # the wiregate user owns and can read directly. This path is hit during
        # the brief window between container start and the first invocation of
        # publish_tor_configs in wiregate.sh.
        return read_stage_template(config_type)

    # The /etc/sudoers.d entry pins this to exactly the two argument forms
    # `cat-tor-config.sh main` and `cat-tor-config.sh dns`; the helper itself
    # canonicalises the target path and refuses anything outside
    # /etc/tor/{torrc,dnstorrc}.
    result = execute_secure_command(CAT_TOR_CONFIG_SCRIPT, [config_type])
    if result['success']:
        return result['stdout']

    # Helper not present (image without the new sudoers entry) or live file
    # vanished mid-read. Degrade to the staged template so the UI still shows
    # *something* meaningful instead of erroring out.
    logger.warning(
        "cat-tor-config.sh %s failed (rc=%s): %s; falling back to stage",
        config_type, result.get('returncode'), (result.get('stderr') or '').strip(),
    )
    return read_stage_template(config_type)


def publish_config(config_type: str) -> None:
    """Publish the staged torrc to /etc/tor via the scoped sudoers helper.

    Raises RuntimeError on failure so callers can distinguish a publish error
    (root-owned target) from an ordinary write error against the staged file.
    """
    if config_type not in ('main', 'dns'):
        raise ValueError("config_type must be 'main' or 'dns'")
    if not os.path.isfile(PUBLISH_TOR_CONFIG_SCRIPT):
        raise FileNotFoundError(f"Missing publish helper: {PUBLISH_TOR_CONFIG_SCRIPT}")
    if not os.access(PUBLISH_TOR_CONFIG_SCRIPT, os.X_OK):
        raise PermissionError(f"Publish helper not executable: {PUBLISH_TOR_CONFIG_SCRIPT}")
    # publish-tor-config.sh writes into /etc/tor (root-owned) and is therefore
    # privileged; execute_secure_command routes it through `sudo -n` and the
    # sudoers entry pins the helper to its exact `main` / `dns` arguments.
    result = execute_secure_command(PUBLISH_TOR_CONFIG_SCRIPT, [config_type])
    if not result['success']:
        err = (result.get('stderr') or '').strip()
        raise RuntimeError(err or f"publish helper failed with exit code {result.get('returncode')}")


def save_config(config_type: str, content: str, *, backup: bool = False) -> None:
    """Write ``content`` to the staged torrc and publish it to /etc/tor.

    Optionally backs up the existing staged file first. Propagates RuntimeError
    from :func:`publish_config` on publish failure and OSError on write failure.
    """
    _validate_config_type(config_type)
    stage_path = stage_path_for(config_type)
    if backup and os.path.exists(stage_path):
        shutil.copy2(stage_path, f"{stage_path}.bak")
    os.makedirs(os.path.dirname(stage_path), mode=0o755, exist_ok=True)
    with open(stage_path, 'w') as f:
        f.write(content)
    publish_config(config_type)


def reload_config(config_type: str) -> bool:
    """Signal a torflux config reload (HUP). Returns True on success."""
    result = execute_secure_command(TORFLUX_BIN, ['-config', config_type])
    if not result['success']:
        logger.debug("torflux reload stderr: %s", (result.get('stderr') or '').strip())
    return result['success']


def control_process(action: str, config_type: str) -> dict:
    """Start/stop a Tor instance via torflux. Returns the executor result dict.

    torflux needs root for its raw netlink sockets; execute_secure_command
    validates the argument vector and applies the `sudo -n /WireGate/torflux`
    grant. Authentication to Tor's control port is handled by torflux via
    CookieAuthentication (configured in wiregate.sh / make_torrc).
    """
    return execute_secure_command(TORFLUX_BIN, ['-config', config_type, '-action', action])


def _probe_control_port(port: int) -> bool:
    try:
        conn = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        conn.settimeout(1)
        conn.connect(('127.0.0.1', port))
        conn.close()
        return True
    except (socket.error, OSError, ConnectionRefusedError) as e:
        logger.debug("Tor control port %s not accessible: %s", port, e)
        return False


def get_process_status() -> dict:
    """Return {'main': bool, 'dns': bool} based on a control-port connect probe."""
    return {name: _probe_control_port(port) for name, port in TOR_CONTROL_PORTS.items()}


def detect_plugin(config_content: str) -> str:
    """Detect plugin type from config content via the ClientTransportPlugin line."""
    if not config_content:
        return 'obfs4'

    for raw_line in config_content.split('\n'):
        line = raw_line.strip()
        if line.startswith('ClientTransportPlugin'):
            # ClientTransportPlugin <plugin> exec ...
            parts = line.split()
            if len(parts) >= 2 and parts[1] in ('obfs4', 'webtunnel', 'snowflake'):
                return parts[1]
    # No ClientTransportPlugin found; fall back to keyword sniffing.
    if 'webtunnel' in config_content:
        return 'webtunnel'
    if 'snowflake' in config_content:
        return 'snowflake'
    return 'obfs4'


def _default_log_name(config_type: str) -> str:
    return "dnslog" if config_type == 'dns' else "log"


def _validate_log_filename(file_name: str) -> None:
    is_valid, error_msg = validate_filename(file_name)
    if not is_valid:
        raise TorError(f"Invalid log file name: {error_msg}")
    # Defence in depth on top of validate_filename.
    if '..' in file_name or os.path.isabs(file_name) or '/' in file_name or '\\' in file_name:
        raise TorError("Invalid log file name: path traversal detected")


def _resolve_log_path(file_name: str) -> str:
    log_path = os.path.join(TOR_LOG_DIR, file_name)
    if not os.path.abspath(log_path).startswith(os.path.abspath(TOR_LOG_DIR)):
        raise TorError("Invalid log file path: path outside allowed directory")
    return log_path


def list_log_files(config_type: str) -> list:
    """List Tor log file names available under /var/log/tor for this config type."""
    import glob

    log_files = []
    if not os.path.exists(TOR_LOG_DIR):
        return log_files

    main_log_file = _default_log_name(config_type)
    if os.path.exists(f"{TOR_LOG_DIR}/{main_log_file}"):
        log_files.append(main_log_file)

    log_files.extend([
        os.path.basename(f) for f in glob.glob(f"{TOR_LOG_DIR}/*.log")
        if os.path.basename(f) != main_log_file
    ])

    if os.path.exists(f"{TOR_LOG_DIR}/notices.log") and "notices.log" not in log_files:
        log_files.append("notices.log")

    return log_files


def read_logs(config_type: str, lines: int, file: str = '') -> str:
    """Return the last ``lines`` lines of the requested Tor log file.

    The dashboard (wiregate) user can read /var/log/tor/* directly, so a bounded
    in-memory tail via deque avoids both the external `tail` dependency and a
    sudo subprocess. ``lines`` is expected to be clamped by the route validation.
    """
    _validate_config_type(config_type)
    file_name = file or _default_log_name(config_type)
    _validate_log_filename(file_name)
    log_path = _resolve_log_path(file_name)

    if not os.path.exists(log_path):
        raise TorError(f"Log file not found: {file_name}")

    with open(log_path, 'r', encoding='utf-8', errors='replace') as log_file:
        return ''.join(deque(log_file, maxlen=lines))


def clear_logs(config_type: str, file: str = '') -> None:
    """Truncate the requested Tor log file.

    Tries an in-process truncate first (works when the file is wiregate-owned),
    falling back to `sudo -u tor truncate` for files Tor created mode 0600.
    """
    _validate_config_type(config_type)
    file_name = file or _default_log_name(config_type)
    _validate_log_filename(file_name)
    log_path = _resolve_log_path(file_name)

    if not os.path.exists(log_path):
        raise TorError(f"Log file not found: {file_name}")

    try:
        with open(log_path, 'w'):
            pass
    except PermissionError:
        subprocess.run(
            ['sudo', '-u', 'tor', '/usr/bin/truncate', '-s', '0', os.path.abspath(log_path)],
            check=True,
            capture_output=True,
        )
