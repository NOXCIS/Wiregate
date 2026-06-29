#!/bin/sh
set -euo pipefail
# Constrained hook script runner — replaces `eval` of PostUp/PreUp/PostDown/PreDown
# content in wg-quick-up.sh and wg-quick-down.sh.
#
# Usage: run-wg-hook.sh <hook-script-path>
#
# The script:
#   1. Resolves and verifies the script path under /WireGate/iptable-rules/
#   2. Runs `sh -n` syntax check
#   3. Executes with `sh "$script"` from the script's directory (so relative
#      `source` of _postup_base.sh etc. continues to work)
#   4. Rejects extra args / env injection
#
# This runs as root via sudo; the sudoers grant constrains it to a single
# argument and the inline validation below prevents path traversal.
. /WireGate/sbin/lib/common.sh

if [ "$#" -ne 1 ]; then
    printf 'usage: %s <hook-script-path>\n' "$(basename "$0")" >&2
    exit 2
fi

hook_script=$1

# The hook script MUST reside under /WireGate/iptable-rules/ after symlink
# resolution.  This prevents execution of arbitrary paths.
iptables_rules_root="/WireGate/iptable-rules"
resolved=$(resolve_and_verify_prefix "$hook_script" "$iptables_rules_root") || exit 1

# Must be a regular file
if [ ! -f "$resolved" ]; then
    printf '%s: %s is not a regular file\n' "$(basename "$0")" "$resolved" >&2
    exit 1
fi

# Syntax check — refuse to execute a broken script
if ! sh -n "$resolved" 2>/dev/null; then
    printf '%s: syntax check failed for %s\n' "$(basename "$0")" "$resolved" >&2
    exit 1
fi

# Execute from the script's directory so relative `source` of base scripts
# (_postup_base.sh etc.) resolves correctly.  Use `sh` (not `eval`) so the
# script content is never interpolated into the current shell context.
script_dir=$(dirname "$resolved")
cd "$script_dir" || {
    printf '%s: cannot cd to %s\n' "$(basename "$0")" "$script_dir" >&2
    exit 1
}

if [ -f /WireGate/.testing_mode ]; then
    export TESTING_MODE=true
fi

exec sh "$resolved"
