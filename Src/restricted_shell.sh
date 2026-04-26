#!/bin/bash
# Restricted Shell Wrapper for WireGate
# Only allows specific commands needed for WireGuard, AmneziaWG, and iptables

# Define allowed commands and their argument patterns.
# Empty string means "any arguments" (command is unprivileged).
# "NOT_ALLOWED" means the command is blocked entirely.
ALLOWED_COMMANDS() {
    case "$1" in
        "wg") echo "show|showconf|genkey|pubkey|genpsk|set|setconf|addconf|syncconf|--help|-h" ;;
        "wg-quick") echo "up|down|save|strip|--help|-h" ;;
        "awg") echo "show|showconf|genkey|pubkey|genpsk|set|setconf|addconf|syncconf|--help|-h" ;;
        "awg-quick") echo "up|down|save|strip|--help|-h" ;;
        "amneziawg-go") echo "" ;;
        "iptables") echo "-A|-D|-I|-F|-X|-N|-P|-t|-s|-d|-p|-j|-i|-o|-m|-c|-v|-n|-L|-S|--help|-h" ;;
        "ip6tables") echo "-A|-D|-I|-F|-X|-N|-P|-t|-s|-d|-p|-j|-i|-o|-m|-c|-v|-n|-L|-S|--help|-h" ;;
        "tc") echo "qdisc|class|filter|show|add|del|change|replace|link|dev|--help|-h" ;;
        "ip") echo "addr|link|route|rule|neigh|tunnel|tuntap|netns|--help|-h" ;;
        "modprobe") echo "sch_hfsc|amneziawg" ;;
        "lsmod") echo "" ;;
        "ps") echo "aux|-p|-f|--help|-h" ;;
        "pkill") echo "-f|-TERM|-KILL|--help|-h" ;;
        "kill") echo "-TERM|-KILL|--help|-h" ;;
        "chmod") echo "" ;;
        "chown") echo "-R|--help|-h" ;;
        "mkdir") echo "-p|--help|-h" ;;
        "ln") echo "-s|-sf|--help|-h" ;;
        "rm") echo "-r|-f|-rf|--help|-h" ;;
        "find") echo "" ;;
        "mknod") echo "/dev/net/tun" ;;
        "grep") echo "-q|-o|-E|-v|-r|-l|-c|--help|-h" ;;
        "sed") echo "-i|-n|-e|-E|--help|-h" ;;
        "awk") echo "" ;;
        "wget") echo "-qO-|--help|-h" ;;
        "netstat") echo "-tulpn|--help|-h" ;;
        "hostname") echo "-i|--help|-h" ;;
        "base64") echo "" ;;
        "head") echo "-c|--help|-h" ;;
        "sleep") echo "" ;;
        "date") echo "+%s|+%Y-%m-%d_%H-%M-%S" ;;
        "echo") echo "" ;;
        "printf") echo "" ;;
        "cat") echo "" ;;
        "wc") echo "-l" ;;
        "sort") echo "" ;;
        "uniq") echo "" ;;
        "od") echo "" ;;
        "tr") echo "" ;;
        "cut") echo "-d|-f" ;;
        "seq") echo "" ;;
        "tor") echo "-f|--hash-password|--help|-h" ;;
        "torflux") echo "-config|-action|--help|-h" ;;
        "publish-tor-config.sh") echo "main|dns" ;;
        "cat-tor-config.sh") echo "main|dns" ;;
        "vanguards") echo "--one_shot_vanguards|--help|-h" ;;
        "traffic-weir") echo "-interface|-peer|-upload-rate|-download-rate|-protocol|-scheduler|-allowed-ips|-remove|-nuke|--help|-h" ;;
        "sudo") echo "" ;;
        *) echo "NOT_ALLOWED" ;;
    esac
}

DANGEROUS_CHARS=';&|`$(){}!<>'

has_dangerous_chars() {
    case "$1" in
        *[\;\&\|\`\$\(\)\{\}\!\<\>]*) return 0 ;;
        *) return 1 ;;
    esac
}

# Commands that legitimately use special characters in their arguments
# (regex patterns, sed expressions, etc.) - exempt from dangerous char check
TEXT_PROCESSING_COMMANDS="sed grep awk find tr cut"

is_text_processing_cmd() {
    local cmd_name="$1"
    case " $TEXT_PROCESSING_COMMANDS " in
        *" $cmd_name "*) return 0 ;;
        *) return 1 ;;
    esac
}

validate_command() {
    local cmd="$1"
    shift
    local cmd_name
    cmd_name=$(basename "$cmd")

    local allowed_patterns
    allowed_patterns=$(ALLOWED_COMMANDS "$cmd_name")

    if [[ "$allowed_patterns" == "NOT_ALLOWED" ]]; then
        echo "ERROR: Command '$cmd_name' is not allowed in restricted shell" >&2
        return 1
    fi

    # No arguments and no restrictions -- allow
    if [[ $# -eq 0 ]]; then
        return 0
    fi

    # Commands with empty pattern string accept any arguments (unprivileged)
    if [[ -z "$allowed_patterns" ]]; then
        return 0
    fi

    # Validate each argument against the allowed patterns
    local skip_dangerous_check=false
    if is_text_processing_cmd "$cmd_name"; then
        skip_dangerous_check=true
    fi

    for arg in "$@"; do
        if [[ "$skip_dangerous_check" == false ]] && has_dangerous_chars "$arg"; then
            echo "ERROR: Argument '$arg' contains dangerous characters" >&2
            return 1
        fi

        # File-path arguments (start with / or .) are allowed through since
        # the real security boundary is sudoers, not this script.
        if [[ "$arg" == /* || "$arg" == ./* || "$arg" == ../* ]]; then
            continue
        fi

        # Check if argument matches any allowed pattern
        local matched=false
        IFS='|' read -ra patterns <<< "$allowed_patterns"
        for pattern in "${patterns[@]}"; do
            if [[ "$arg" == $pattern ]]; then
                matched=true
                break
            fi
        done

        if [[ "$matched" == false ]]; then
            # Allow numeric arguments (permissions, PIDs, etc.)
            if [[ "$arg" =~ ^[0-9]+$ ]]; then
                continue
            fi
            # Allow key=value pairs (config arguments)
            if [[ "$arg" == *=* ]]; then
                continue
            fi
            # Allow simple identifiers: alphanumeric + underscore + hyphen + dot
            # Covers interface names (wg0, ADMINS), filenames (wiregate.sh), 
            # user:group (tor:tor), and similar safe values. Max 64 chars.
            if [[ "$arg" =~ ^[A-Za-z0-9][A-Za-z0-9_.:-]{0,63}$ ]]; then
                continue
            fi
            echo "ERROR: Argument '$arg' is not allowed for command '$cmd_name'" >&2
            return 1
        fi
    done

    return 0
}

# List of commands that require root privileges (need sudo when running as non-root)
PRIVILEGED_COMMANDS=(
    "wg"
    "awg"
    "wg-quick"
    "awg-quick"
    "ip"
    "iptables"
    "ip6tables"
    "iptables-restore"
    "ip6tables-restore"
    "modprobe"
    "mknod"
    "chown"
    "chmod"
    "traffic-weir"
    "torflux"
    "publish-tor-config.sh"
    "cat-tor-config.sh"
)

# Check if a command requires privileges
requires_privileges() {
    local cmd_name=$(basename "$1")
    for priv_cmd in "${PRIVILEGED_COMMANDS[@]}"; do
        if [[ "$cmd_name" == "$priv_cmd" ]]; then
            return 0
        fi
    done
    return 1
}

# List the command names that the ALLOWED_COMMANDS() case statement accepts.
list_allowed_commands() {
    grep -oE '^[[:space:]]+"[^"]+"\)' "$0" \
        | sed -E 's/^[[:space:]]+"([^"]+)"\)/\1/' \
        | sort -u \
        | tr '\n' ' '
}

# Main execution
if [[ $# -eq 0 ]]; then
    echo "Restricted Shell for WireGate"
    echo "Available commands: $(list_allowed_commands)"
    exit 0
fi

# Get command and arguments
COMMAND="$1"
shift

if ! validate_command "$COMMAND" "$@"; then
    exit 1
fi

# Resolve command to full path for sudoers matching
resolve_command() {
    local cmd="$1"
    if [[ "$cmd" == /* ]]; then
        echo "$cmd"
    else
        command -v "$cmd" 2>/dev/null || echo "$cmd"
    fi
}

FULL_COMMAND=$(resolve_command "$COMMAND")

# If running as non-root and command requires privileges, use sudo
if ! test -w /root 2>/dev/null && requires_privileges "$COMMAND"; then
    exec sudo "$FULL_COMMAND" "$@"
else
    exec "$FULL_COMMAND" "$@"
fi
