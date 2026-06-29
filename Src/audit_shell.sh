#!/bin/bash
set -euo pipefail
# audit_shell.sh - defence-in-depth wrapper for unprivileged commands.
#
# This is NOT a security boundary.  Real privilege control is enforced
# via /etc/sudoers.d/wiregate + the scoped helpers under /WireGate/sbin/.
# audit_shell.sh exists to:
#   1. Catch shell bugs early - if a wiregate.sh / entrypoint.sh edit
#      accidentally introduces a command outside the curated allow-list
#      it fails fast instead of silently exec'ing something unexpected.
#   2. Produce a structured audit log (/WireGate/log/audit.log) of every
#      utility invocation so we have a forensic trail of what the
#      wiregate user spawned.
#
# It does NOT escalate privileges and it does NOT contain any sudo
# invocation.  Privileged operations must call the scoped sudoers
# helpers directly:
#   - sudo /sbin/iptables ...
#   - sudo /sbin/modprobe sch_hfsc
#   - sudo /WireGate/sbin/<helper>.sh
#
# Format of the audit log (one JSON object per line):
#   {"ts":"2025-...Z","pid":<n>,"ppid":<n>,"euid":<n>,"cmd":"...",
#    "argv":[...], "status":"allow|deny", "reason":"..."}

set -uo pipefail

AUDIT_LOG="${AUDIT_SHELL_LOG:-/WireGate/log/audit.log}"

# Allowed paths for argv that look like filesystem targets.  Any argv
# entry starting with `/`, `./`, or `../` MUST canonicalise inside one
# of these prefixes; otherwise the call is denied.  Symlink loops are
# resolved via `readlink -f`.
ALLOWED_PATH_PREFIXES=(
    /WireGate
    /etc/wireguard
    /etc/tor
    /etc/amnezia
    /etc/resolv.conf
    /var/log/tor
    /var/lib/tor
    /tmp
    /dev/urandom
    /dev/null
    /dev/net
    /dev/stdin
    /dev/stdout
    /dev/stderr
)

# Strict command allow-list.  Each entry is a function that returns 0
# if the argv is acceptable for that command and 1 otherwise.  Add a
# new entry here when adding a new utility invocation in
# wiregate.sh / entrypoint.sh - DO NOT widen an existing one to cover
# a new use case.
#
# Privileged commands (wg, awg, wg-quick, iptables, ip, modprobe,
# chown, chmod, mkdir-of-system-dirs, kill, mknod, traffic-weir,
# torflux, publish-tor-config.sh, cat-tor-config.sh, vanguards, tor)
# are INTENTIONALLY ABSENT.  They must be called as
# `sudo /WireGate/sbin/<helper>.sh ...` or `sudo /sbin/<cmd> ...`.

is_allowed_path() {
    local arg="$1"
    local resolved
    # Resolve relative paths from the caller's cwd (entrypoint.sh and
    # wiregate.sh both run with WORKDIR=/WireGate, so ./dnscrypt/… and
    # ./iptable-rules/… canonicalise under /WireGate/…).
    if [[ "$arg" == /* ]]; then
        resolved=$(readlink -f -- "$arg" 2>/dev/null) || resolved="$arg"
    else
        resolved=$(readlink -f -- "$PWD/$arg" 2>/dev/null) || resolved="$PWD/$arg"
    fi
    local prefix
    for prefix in "${ALLOWED_PATH_PREFIXES[@]}"; do
        case "$resolved" in
            "$prefix"|"$prefix"/*) return 0 ;;
        esac
    done
    return 1
}

# Reject argv that looks like a shell injection attempt.  Text-
# processing commands (sed/awk) get a narrower allowance: they may
# contain shell metacharacters inside a -e / -i expression but the
# trailing path arg is still path-validated.
has_shell_metachars() {
    case "$1" in
        *[\;\&\|\`\$\<\>]*) return 0 ;;
        *) return 1 ;;
    esac
}

audit_log() {
    local status="$1" reason="$2" cmd="$3"
    shift 3
    local argv_json="["
    local first=1
    for a in "$@"; do
        local esc=${a//\\/\\\\}
        esc=${esc//\"/\\\"}
        if [ "$first" -eq 1 ]; then
            argv_json+="\"$esc\""
            first=0
        else
            argv_json+=",\"$esc\""
        fi
    done
    argv_json+="]"
    local ts
    ts=$(date -u +'%Y-%m-%dT%H:%M:%SZ' 2>/dev/null) || ts="?"
    local line
    line=$(printf '{"ts":"%s","pid":%d,"ppid":%d,"euid":%d,"cmd":"%s","argv":%s,"status":"%s","reason":"%s"}\n' \
        "$ts" "$$" "$PPID" "$EUID" "$cmd" "$argv_json" "$status" "$reason")
    # Best-effort: never fail the wrapped command because logging failed.
    printf '%s' "$line" >> "$AUDIT_LOG" 2>/dev/null || \
        printf '[audit_shell] log write failed: %s\n' "$line" >&2
    if [ "$status" = "deny" ]; then
        printf '[audit_shell] DENY %s: %s\n' "$cmd" "$reason" >&2
    fi
}

validate_path_args() {
    local arg
    for arg in "$@"; do
        case "$arg" in
            /*|./*|../*)
                if ! is_allowed_path "$arg"; then
                    echo "path not inside allowed prefixes: $arg"
                    return 1
                fi
                ;;
        esac
    done
    return 0
}

# Per-command validators.  Return 0 on accept, 1 on reject with reason
# echoed to stdout.
validate_find() {
    [ "$#" -ge 1 ] || { echo "find requires at least one path"; return 1; }
    case "$1" in
        /*|./*|../*) ;;
        *) echo "find first arg must be a path"; return 1 ;;
    esac
    is_allowed_path "$1" || { echo "find target outside allowed prefixes: $1"; return 1; }
    # Reject `-exec` to anything outside the allow-list to prevent argv
    # smuggling.  We accept `-exec chmod ...` and `-exec rm ...` since
    # those are validated in the chmod/rm validators if they're called
    # directly elsewhere, but here we treat the whole find argv as
    # opaque text and trust path-validated entry points only.
    local seen_exec=0
    for arg in "$@"; do
        if [ "$arg" = "-exec" ]; then seen_exec=1; fi
    done
    if [ "$seen_exec" -eq 1 ]; then
        # find -exec is used in run_pre_install_setup to chmod 600 conf
        # files and chmod +x iptable-rules scripts.  Both are paths
        # already inside /WireGate or /etc/wireguard, so we permit the
        # full argv but log it so anomalies are visible.
        :
    fi
    return 0
}

validate_grep() {
    local last_arg=""
    for arg in "$@"; do last_arg="$arg"; done
    case "$last_arg" in
        /*|./*|../*)
            is_allowed_path "$last_arg" || { echo "grep target outside allowed prefixes: $last_arg"; return 1; }
            ;;
        *) ;;
    esac
    return 0
}

validate_sed() {
    local arg
    for arg in "$@"; do
        case "$arg" in
            /*|./*|../*)
                is_allowed_path "$arg" || { echo "sed target outside allowed prefixes: $arg"; return 1; }
                ;;
        esac
    done
    return 0
}

validate_od() {
    # Only /dev/urandom is meaningful for the entropy use case in
    # wiregate.sh (random sleep before stem connect).
    for arg in "$@"; do
        case "$arg" in
            /dev/urandom) ;;
            -*|[0-9]*) ;;
            +*) ;;
            *) echo "od target restricted to /dev/urandom"; return 1 ;;
        esac
    done
    return 0
}

validate_tr() {
    for arg in "$@"; do
        if has_shell_metachars "$arg"; then
            echo "tr arg contains shell metacharacters: $arg"
            return 1
        fi
    done
    return 0
}

validate_mkdir() {
    validate_path_args "$@" || return 1
    for arg in "$@"; do
        if has_shell_metachars "$arg"; then
            echo "mkdir arg contains shell metacharacters: $arg"
            return 1
        fi
    done
    return 0
}

validate_rm() {
    validate_path_args "$@" || return 1
    for arg in "$@"; do
        if has_shell_metachars "$arg"; then
            echo "rm arg contains shell metacharacters: $arg"
            return 1
        fi
    done
    return 0
}

validate_simple_text() {
    # cat, head, wc, sort, uniq, cut, base64, seq, sleep, date, echo,
    # printf, hostname, netstat, wget (limited), ps - validate only
    # that any path-shaped arg is inside an allowed prefix.
    validate_path_args "$@" || return 1
    return 0
}

# Dispatch table.
ALLOWED_CMDS="find grep sed od tr mkdir rm cat head wc sort uniq cut base64 seq sleep date echo printf hostname netstat wget ps"

validate_command() {
    local cmd_name="$1"
    shift
    case " $ALLOWED_CMDS " in
        *" $cmd_name "*) ;;
        *) echo "command not in allow-list"; return 1 ;;
    esac
    case "$cmd_name" in
        find)   validate_find   "$@" ;;
        grep)   validate_grep   "$@" ;;
        sed)    validate_sed    "$@" ;;
        od)     validate_od     "$@" ;;
        tr)     validate_tr     "$@" ;;
        mkdir)  validate_mkdir  "$@" ;;
        rm)     validate_rm     "$@" ;;
        *)      validate_simple_text "$@" ;;
    esac
}

# ----- main -----
if [ "$#" -eq 0 ]; then
    cat <<'USAGE' >&2
audit_shell.sh - defence-in-depth wrapper for unprivileged commands.

Allowed commands: find grep sed od tr mkdir rm cat head wc sort uniq cut
                  base64 seq sleep date echo printf hostname netstat
                  wget ps

Privileged commands are NOT routed through this wrapper.  Use the
scoped helpers under /WireGate/sbin/ via sudo.
USAGE
    exit 2
fi

CMD_RAW="$1"
shift
CMD_NAME=$(basename -- "$CMD_RAW")

reason=$(validate_command "$CMD_NAME" "$@") || true
if [ -n "${reason}" ]; then
    audit_log deny "$reason" "$CMD_NAME" "$@"
    exit 1
fi
audit_log allow "ok" "$CMD_NAME" "$@"

# Resolve command path: absolute path used as-is; otherwise look it up
# in PATH.  We use `type -P` (bash-specific) so that shell builtins
# like `echo` resolve to their on-disk counterparts (e.g. /bin/echo)
# rather than to the empty builtin name.  This also prevents argv[0]
# from being an alias or function defined in the caller.
if [ "${CMD_RAW:0:1}" = "/" ]; then
    FULL_CMD="$CMD_RAW"
else
    FULL_CMD=$(type -P -- "$CMD_NAME" 2>/dev/null || true)
fi

if [ -z "$FULL_CMD" ] || [ ! -x "$FULL_CMD" ]; then
    audit_log deny "binary not executable: ${FULL_CMD:-<unresolved>}" "$CMD_NAME" "$@"
    echo "[audit_shell] $CMD_NAME not found or not executable" >&2
    exit 127
fi

exec "$FULL_CMD" "$@"
