"""
HookScriptValidator — validates shell hook scripts written by the API.

Ensures that `iptable-rules/*.sh` scripts authored through the
updateConfigTables* endpoints and _create_and_persist_hook_script
contain only allow-listed constructs before they are persisted to
disk and later executed as root by run-wg-hook.sh / wg-quick-up.sh.
"""
import re
import os
from typing import Tuple

# ---------------------------------------------------------------------------
# Known variable name allow-list (the keys that shipped scripts set).
# ---------------------------------------------------------------------------
ALLOWED_VARIABLE_NAMES = frozenset({
    'WIREGUARD_INTERFACE',
    'WIREGUARD_LAN',
    'MASQUERADE_INTERFACE',
    'DNS_SERVER',
    'DNS_UDP_PORT',
    'CHAIN_NAME',
    'PROXY',
    'PROXY_PORT',
    '_SCRIPT',
    'SCRIPT_DIR',
    'NET',
})

# ---------------------------------------------------------------------------
# Shell metacharacters that MUST NOT appear in hook script content.
# ---------------------------------------------------------------------------
FORBIDDEN_METACHARS = re.compile(
    r'[;&|`]|\$\(|\$\{|\$\w*[({]|>|<|>>|<<'
)

# ---------------------------------------------------------------------------
# Allowed iptables/ip6tables token patterns.  Built from the union of
# every literal and flag that appears in shipped Src/iptable-rules/*.sh.
# ---------------------------------------------------------------------------

# Table names
_IPT_TABLES = r'(?:nat|filter|mangle|raw|security)'

# Chain names: must start with a letter, allow A-Z a-z 0-9 _ / -
_IPT_CHAIN = r'[A-Za-z][A-Za-z0-9_/-]*'

# Jump targets
_IPT_TARGETS = r'(?:ACCEPT|DROP|RETURN|MASQUERADE|DNAT|SNAT|LOG|REJECT)'

# Interface name pattern
_IFACE = r'[A-Za-z][A-Za-z0-9_-]{0,14}'

# IP address / CIDR / network pattern
_IP_ADDR = r'(?:[0-9]{1,3}(?:\.[0-9]{1,3}){3}(?:/[0-9]{1,2})?)'
_IP_RANGE = r'(?:[0-9]{1,3}(?:\.[0-9]{1,3}){3}(?:/[0-9]{1,2})?(?:,[0-9]{1,3}(?:\.[0-9]{1,3}){3}(?:/[0-9]{1,2})?)*)'

# Port number
_PORT = r'[0-9]{1,5}'
_PORT_RANGE = r'[0-9]{1,5}(?::[0-9]{1,5})?'

# Protocol
_PROTO = r'(?:tcp|udp|icmp|esp|ah|sctp|all)'

# Allowed modules
_IPT_MODULES = r'(?:conntrack|multiport|state|tcp|udp|comment|addrtype|mac|mark|owner|limit|recent|string|time|connmark|connbytes|hashlimit|set)'

# ---------------------------------------------------------------------------
# Compiled regex for a single iptables / ip6tables invocation token stream.
# This is intentionally restrictive; new rule patterns that don't match
# should be added to the allow-list here after review.
# ---------------------------------------------------------------------------

# Build the token regex for one iptables argument
_IPT_ARG_PATTERNS = [
    # -t <table>
    rf'-t[ \t]+{_IPT_TABLES}',
    # Operations
    r'-[ADIFNXP]',
    # Built-in netfilter chain names (bare args after -A/-D/-I/-N/-F/-X)
    r'(?:POSTROUTING|PREROUTING|FORWARD|INPUT|OUTPUT)',
    # Negation operator (inverts match)
    r'!',
    # -j <target> (literal targets and variable chain names)
    rf'-j[ \t]+{_IPT_TARGETS}',
    rf'-j[ \t]+\$CHAIN_NAME',
    # -i/-o <iface>
    rf'-[io][ \t]+{_IFACE}',
    rf'-[io][ \t]+\$WIREGUARD_INTERFACE',
    rf'-[io][ \t]+\$MASQUERADE_INTERFACE',
    rf'-[io][ \t]+lo',
    # -s/-d <addr/net>
    rf'-[sd][ \t]+{_IP_ADDR}',
    rf'-[sd][ \t]+{_IP_RANGE}',
    rf'-[sd][ \t]+\$WIREGUARD_LAN',
    rf'-[sd][ \t]+\$DNS_SERVER',
    rf'-[sd][ \t]+\$PROXY',
    rf'-[sd][ \t]+\$NET',
    # --destination with variable:variable or variable:port
    rf'--to-destination[ \t]+\$PROXY:\$PROXY_PORT',
    rf'--to-destination[ \t]+\$DNS_SERVER:{_PORT}',
    # -p <proto>
    rf'-p[ \t]+{_PROTO}',
    # --dport / --dports (multiport uses comma-separated lists)
    rf'--dport[ \t]+{_PORT}',
    rf'--dports[ \t]+[0-9]{{1,5}}(?:,[0-9]{{1,5}})*',
    # -m <module>
    rf'-m[ \t]+{_IPT_MODULES}',
    # --ctstate / --state
    r'--ctstate[ \t]+(?:RELATED,ESTABLISHED|NEW|INVALID|ESTABLISHED|RELATED|UNTRACKED)(?:,(?:RELATED,ESTABLISHED|NEW|INVALID|ESTABLISHED|RELATED|UNTRACKED))*',
    r'--state[ \t]+(?:RELATED,ESTABLISHED|NEW|INVALID|ESTABLISHED|RELATED)(?:,(?:RELATED,ESTABLISHED|NEW|INVALID|ESTABLISHED|RELATED))*',
    # --tcp-flags
    r'--tcp-flags[ \t]+(?:FIN,SYN,RST,ACK[ \t]+SYN|SYN[ \t]+SYN|ALL[ \t]+NONE|ALL[ \t]+ALL|ACK,FIN[ \t]+ACK,FIN|ACK,RST[ \t]+ACK,RST)',
    # Variable references (chain names, addresses)
    r'\$CHAIN_NAME',
    r'\$WIREGUARD_INTERFACE',
    r'\$WIREGUARD_LAN',
    r'\$MASQUERADE_INTERFACE',
    r'\$DNS_SERVER',
    r'\$PROXY',
    r'\$PROXY_PORT',
    r'\$DNS_UDP_PORT',
    r'\$NET',
]

# Full iptables command regex: iptables|ip6tables followed by tokens
_IPT_TOKEN = '(?:' + '|'.join(_IPT_ARG_PATTERNS) + ')'
_IPT_CMD_RE = re.compile(
    rf'^(iptables|ip6tables)\s+(({_IPT_TOKEN})\s*)+$'
)

# ---------------------------------------------------------------------------
# Allowed `ip` forms — only `ip -4 addr show …` (no mutations).
# ---------------------------------------------------------------------------
_IP_SAFE_RE = re.compile(
    r'^ip\s+-4\s+addr\s+show(?:\s+scope\s+global)?$'
)

_MAX_HOOK_SCRIPT_BYTES = 256_000
_MAX_HOOK_LOGICAL_LINE_LEN = 4096

# Variable assignment: known_key=value (quoted or plain).
# Quoted values (double or single) may contain any character — shell
# treats them literally.  Unquoted values are restricted to safe
# alphanumeric/path characters.
_VAR_ASSIGN_RE = re.compile(
    r'^(' + '|'.join(re.escape(k) for k in sorted(ALLOWED_VARIABLE_NAMES, key=len, reverse=True)) + r')=(?:[a-zA-Z0-9._/:-]+|"[^"]*"|\'[^\']*\')$'
)

# `for NET in ...; do` loop pattern (used in tor-postup)
_FOR_NET_RE = re.compile(
    r'^for\s+NET\s+in\s+(' + _IP_ADDR + r'(?:\s+' + _IP_ADDR + r')*)\s*;\s*do$'
)

# `source` / `.` with path under iptable-rules.  Handles:
#   source "$SCRIPT_DIR/../_postup_base.sh"
#   source "${_SCRIPT%/*}/../_postup_base.sh"
#   . "$SCRIPT_DIR/../_postdown_base.sh"
_SOURCE_RE = re.compile(
    r'^(?:source|\.)\s+["\']?([^;&|`<>]{0,512}\.sh)["\']?\s*$'
)

# `done` keyword (ends for loop)
_DONE_RE = re.compile(r'^done$')


def validate_hook_script(script_content: str, iptables_rules_root: str = '/WireGate/iptable-rules') -> Tuple[bool, str, int]:
    """Validate hook script content line-by-line.

    Returns:
        (ok, reason, line_no) — ok is True when every line passes.
        line_no is 1-based; 0 means the content as a whole was rejected.
    """
    if not script_content or not script_content.strip():
        return False, "Script content is empty", 0
    if len(script_content.encode('utf-8', errors='replace')) > _MAX_HOOK_SCRIPT_BYTES:
        return False, "Script content exceeds maximum size", 0

    lines = script_content.splitlines()
    iptables_rules_root = os.path.realpath(iptables_rules_root)

    # Pre-process: join shell line-continuation (backslash-newline) into
    # logical lines so that multi-line `for NET in ... ; do` constructs
    # are validated as a single logical line.
    logical_lines = []
    buf = ''
    for raw_line in lines:
        stripped_line = raw_line.rstrip()
        if stripped_line.endswith('\\'):
            buf += stripped_line[:-1] + ' '
        else:
            buf += stripped_line
            logical_lines.append(buf)
            buf = ''
    if buf:
        logical_lines.append(buf)

    for i, line in enumerate(logical_lines, start=1):

        # Blank lines and comment-only lines are always safe
        if not line or line.lstrip().startswith('#'):
            continue

        stripped = line.lstrip()
        if len(stripped) > _MAX_HOOK_LOGICAL_LINE_LEN:
            return False, f"Line {i}: exceeds maximum line length", i

        # ---- variable assignment ----
        m = _VAR_ASSIGN_RE.match(stripped)
        if m:
            continue

        # ---- source / . directive ----
        m = _SOURCE_RE.match(stripped)
        if m:
            source_target = m.group(1)
            # Replace known variable patterns with a safe placeholder
            # directory under iptable_rules_root so that ../ resolution
            # stays within the tree.
            source_target = source_target.replace('${_SCRIPT%/*}', 'PLACEHOLDER_DIR')
            source_target = source_target.replace('$_SCRIPT', 'PLACEHOLDER_DIR')
            source_target = source_target.replace('$SCRIPT_DIR', 'PLACEHOLDER_DIR')
            source_target = source_target.strip().strip('/')
            if not source_target or source_target == 'PLACEHOLDER_DIR':
                return False, f"Line {i}: source path is empty after variable expansion", i
            # Prepend the placeholder dir so ../ works
            if not source_target.startswith('PLACEHOLDER_DIR'):
                source_target = 'PLACEHOLDER_DIR/' + source_target
            # Resolve against the iptables_rules_root (PLACEHOLDER_DIR is a child of it)
            candidate = os.path.realpath(
                os.path.join(iptables_rules_root, source_target.replace('PLACEHOLDER_DIR', 'sub'))
            )
            if not candidate.startswith(iptables_rules_root + os.sep) and candidate != iptables_rules_root:
                return False, f"Line {i}: source target resolves outside iptable-rules: {candidate}", i
            continue

        # ---- for NET loop ----
        m = _FOR_NET_RE.match(stripped)
        if m:
            continue

        # ---- done keyword ----
        if _DONE_RE.match(stripped):
            continue

        # ---- iptables / ip6tables ----
        if _IPT_CMD_RE.match(stripped):
            continue

        # ---- ip -4 addr show (read-only) ----
        if _IP_SAFE_RE.match(stripped):
            continue

        # ---- shebang (first line only) ----
        if i == 1 and stripped.startswith('#!'):
            continue

        # Belt-and-suspenders: after all allowed patterns have been checked,
        # reject anything with shell metacharacters.
        if FORBIDDEN_METACHARS.search(stripped):
            return False, f"Line {i} contains forbidden shell metacharacters: {stripped[:80]}", i

        # Everything else is rejected
        return False, f"Line {i}: disallowed command or pattern: {stripped[:80]}", i

    return True, "", 0
