#!/bin/sh
# =============================================================================
# WireGate sbin pure-validation library
# =============================================================================
# Source this file from /WireGate/sbin/ helpers to share pure validation
# functions that appear in at least two scripts. All functions here are
# side-effect-free — no filesystem mutations, no privileged operations.
#
# Usage (from a sbin helper):
#   . /WireGate/sbin/lib/common.sh
#
# Keep privileged operations (chmod, chown, kill, ln, mkdir, cat, etc.) and
# literal paths INLINE in the respective scripts.
# =============================================================================

# ---------------------------------------------------------------------------
# matches_regex — validate a value against a POSIX ERE pattern.
# Returns 0 (true) when $1 matches ^$2$.
#
# Usage: if matches_regex "$iface" '[A-Za-z][A-Za-z0-9_-]{0,14}'; then ...
# ---------------------------------------------------------------------------
matches_regex() {
    printf '%s' "$1" | grep -Eq "^$2$"
}

# ---------------------------------------------------------------------------
# reject_path_like_basename — return 0 when $1 does NOT contain path
# separators, parent-dir sequences, or a leading dot.
# Returns 1 (reject) when basename is path-like.
#
# Usage: reject_path_like_basename "$basename" || exit 2
# ---------------------------------------------------------------------------
reject_path_like_basename() {
    case "$1" in
        */*|*..*|.*) return 1 ;;
        *) return 0 ;;
    esac
}

# ---------------------------------------------------------------------------
# resolve_and_verify_prefix — resolve a symlink and verify the canonical
# path stays under an expected prefix. Prints the resolved path on stdout
# and returns 0 when safe; returns 1 with a diagnostic on stderr otherwise.
#
# Usage:
#   resolved=$(resolve_and_verify_prefix "/etc/wireguard/$iface.conf" "/etc/wireguard") || exit 1
# ---------------------------------------------------------------------------
resolve_and_verify_prefix() {
    local _path="$1" _prefix="$2"
    local _resolved
    _resolved=$(readlink -f "$_path" 2>/dev/null) || {
        printf '%s: cannot resolve %s\n' "$(basename "$0")" "$_path" >&2
        return 1
    }
    case "$_resolved" in
        "$_prefix"|"$_prefix"/*) printf '%s' "$_resolved"; return 0 ;;
        *)
            printf '%s: refusing to act on %s (resolved to %s, outside %s)\n' \
                "$(basename "$0")" "$_path" "$_resolved" "$_prefix" >&2
            return 1
            ;;
    esac
}

# ---------------------------------------------------------------------------
# validate_wg_variant — return 0 when $1 is 'wg' or 'awg', 1 otherwise.
#
# Usage: validate_wg_variant "$variant" || exit 2
# ---------------------------------------------------------------------------
validate_wg_variant() {
    case "$1" in
        wg|awg) return 0 ;;
        *)
            printf '%s: variant must be wg or awg (got %s)\n' \
                "$(basename "$0")" "$1" >&2
            return 1
            ;;
    esac
}
