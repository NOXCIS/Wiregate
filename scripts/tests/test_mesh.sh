#!/bin/bash
# Mesh Network API tests (jq-free, logged, strict)
#
# Self-sufficient: creates its own configurations to mesh and tears them down.
# Node ids equal the configuration names (verified against the live API), so we
# never need to parse nested JSON objects — the config names we create are the
# node ids we operate on.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$SCRIPT_DIR/test_helpers.sh"

init_suite "mesh"

# Multipart upload helper — sets HTTP_STATUS/HTTP_BODY like api() so the
# assertion helpers work, and logs the exchange.
mesh_upload() {
    local url="$1" file="$2" csrf code f
    csrf=$(get_csrf_token)
    f=$(mktemp /tmp/wiregate_mesh_upload.XXXXXX)
    code=$(curl "${CURL_BASE_OPTS[@]}" -c "$COOKIE_FILE" -b "$COOKIE_FILE" \
        -H "X-CSRF-Token: $csrf" -F "file=@${file}" \
        -o "$f" -w '%{http_code}' "${TEST_APP_URL}${url}" 2>>"$API_LOG" || echo "000")
    HTTP_STATUS="$code"; HTTP_HEADERS=""; HTTP_BODY=$(cat "$f"); rm -f "$f"
    _log "UPLOAD ${url} -> HTTP ${code}, body: ${HTTP_BODY}"
}

# Upload of placeholder-key configs: accept success OR a clean validation
# rejection (status=false mentioning key/format), but not a 500/malformed error.
assert_upload_handled() {
    local name="$1"
    if [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ]; then
        test_pass "$name"
    elif [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "false" ] \
         && { body_contains "key" || body_contains "invalid" || body_contains "format" \
              || body_contains "valid" || body_contains "already"; }; then
        test_pass "$name (rejected as expected with placeholder keys)"
    else
        test_fail "$name" "unexpected upload result ($(_ctx))"
    fi
}

echo "=========================================="
echo "Mesh Network API Tests"
echo "=========================================="
echo ""

if ! ensure_session; then
    test_fail "Authentication" "could not authenticate under parallel load — server may be overloaded"
    finish_suite "Mesh Network API"
    exit 0
fi
echo ""

# ── Create the configurations we will mesh (node ids == these names) ─────────
ts=$(date +%s | cut -c6-)
NODE_A="MA${ts}"; NODE_B="MB${ts}"; NODE_C="MC${ts}"
created=()
for idx in A B C; do
    case $idx in A) name=$NODE_A; oct=71;; B) name=$NODE_B; oct=72;; C) name=$NODE_C; oct=73;; esac
    # Refresh before each pick so we see ports claimed by parallel suites; the
    # helper also tracks ports claimed in this shell for back-to-back creates.
    api GET "/api/getConfigurations" >/dev/null
    api POST "/api/addConfiguration" \
        "{\"ConfigurationName\":\"${name}\",\"Address\":\"10.${oct}.0.1/24\",\"ListenPort\":$(test_pick_free_listen_port 63900 63999),\"PrivateKey\":\"\",\"Protocol\":\"wg\"}"
    [ "$HTTP_STATUS" = "200" ] && [ "$(json_status)" = "true" ] && created+=("$name")
done
# Node ids for mesh ops must be configs that actually registered (not always NODE_A/B).
MESH_A=""; MESH_B=""; MESH_C=""
if [ ${#created[@]} -ge 1 ]; then MESH_A="${created[0]}"; fi
if [ ${#created[@]} -ge 2 ]; then MESH_B="${created[1]}"; fi
if [ ${#created[@]} -ge 3 ]; then MESH_C="${created[2]}"; fi
cleanup_configs() { for c in "${created[@]}"; do api POST "/api/deleteConfiguration" "{\"Name\":\"${c}\"}" >/dev/null; done; }
trap cleanup_configs EXIT

# ── Available configurations for meshing ─────────────────────────────────────
api GET "/api/mesh/configurations"
if assert_ok "Get available configurations for meshing"; then
    assert_field_present "Mesh configurations include data" "data"
fi

# ── List meshes (baseline) ───────────────────────────────────────────────────
api GET "/api/mesh/list"
assert_ok "List mesh networks"

# ── Create a mesh from two configs ───────────────────────────────────────────
mesh_id=""
if [ ${#created[@]} -ge 2 ]; then
    api POST "/api/mesh/create" "{\"configurations\":[\"${MESH_A}\",\"${MESH_B}\"],\"name\":\"TestMesh_${ts}\"}"
    if assert_ok "Create mesh network"; then
        mesh_id=$(json_field "id")   # top-level data.id (first "id" in body)
        if [ -n "$mesh_id" ]; then
            echo "  Created mesh: $mesh_id"
            test_pass "Create mesh returns id"
        else
            test_fail "Create mesh returns id" "no id in response ($(_ctx))"
        fi
    fi
else
    test_fail "Create mesh network" "need at least 2 configurations (created ${#created[@]}/3: ${created[*]:-none})"
fi

# ── Reject mesh with a single config ─────────────────────────────────────────
if [ -n "$MESH_A" ]; then
    api POST "/api/mesh/create" "{\"configurations\":[\"${MESH_A}\"],\"name\":\"InvalidMesh_${ts}\"}"
    if [ "$HTTP_STATUS" = "200" ]; then
        assert_status_false "Create mesh with insufficient configurations rejected"
    else
        test_pass "Create mesh with insufficient configurations rejected"
    fi
else
    test_skip "Create mesh with insufficient configurations rejected" "no configurations available"
fi

if [ -n "$mesh_id" ]; then
    # ── Mesh details ─────────────────────────────────────────────────────────
    api GET "/api/mesh/${mesh_id}"
    if assert_ok "Get mesh network details"; then
        assert_field_present "Mesh details include nodes" "nodes"
        assert_body_contains "Mesh details include node ${MESH_A}" "$MESH_A"
    fi

    # ── Add a single connection ──────────────────────────────────────────────
    api POST "/api/mesh/${mesh_id}/connection" \
        "{\"node_a_id\":\"${MESH_A}\",\"node_b_id\":\"${MESH_B}\",\"generate_preshared_key\":true}"
    assert_ok "Add connection to mesh"

    # ── Add bulk connections ─────────────────────────────────────────────────
    api POST "/api/mesh/${mesh_id}/connections/bulk" \
        "{\"connections\":[{\"node_a_id\":\"${MESH_A}\",\"node_b_id\":\"${MESH_B}\"}],\"generate_preshared_keys\":true}"
    assert_ok "Add bulk connections (full mesh)"

    # ── Preview ──────────────────────────────────────────────────────────────
    api GET "/api/mesh/${mesh_id}/preview"
    assert_ok "Preview mesh changes"

    # ── Apply (preview mode — non-destructive) ───────────────────────────────
    api POST "/api/mesh/${mesh_id}/apply" '{"mode":"preview"}'
    assert_well_formed "Apply mesh (preview mode)"

    # ── Remove the connection ────────────────────────────────────────────────
    api DELETE "/api/mesh/${mesh_id}/connection?node_a_id=${MESH_A}&node_b_id=${MESH_B}"
    assert_ok "Remove connection from mesh"

    # ── Upload external config (placeholder keys) ────────────────────────────
    tmpc=$(mktemp /tmp/wiregate_mesh_ext.XXXXXX.conf)
    cat > "$tmpc" <<'EOF'
[Interface]
PrivateKey = kJm+5Ui4XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX=
Address = 10.100.0.1/24
ListenPort = 51820

[Peer]
PublicKey = xTIBAXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX=
AllowedIPs = 10.100.0.2/32
EOF
    mesh_upload "/api/mesh/upload" "$tmpc"
    assert_upload_handled "Upload external config"
    rm -f "$tmpc"

    # ── Per-mesh upload ──────────────────────────────────────────────────────
    tmpc=$(mktemp /tmp/wiregate_mesh_permesh.XXXXXX.conf)
    cat > "$tmpc" <<'EOF'
[Interface]
PrivateKey = AB12+Ui4XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX=
Address = 10.200.0.1/24
ListenPort = 51821

[Peer]
PublicKey = CD34ABXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX=
AllowedIPs = 10.200.0.2/32
EOF
    mesh_upload "/api/mesh/${mesh_id}/upload" "$tmpc"
    assert_upload_handled "Per-mesh upload external config"
    rm -f "$tmpc"

    # ── Add a third config as a node, then remove it ─────────────────────────
    if [ -n "$MESH_C" ]; then
        api POST "/api/mesh/${mesh_id}/node" "{\"configuration\":\"${MESH_C}\"}"
        if [ "$HTTP_STATUS" = "200" ] && { [ "$(json_status)" = "true" ] || body_contains "already exists"; }; then
            test_pass "Add node to mesh"
        else
            test_fail "Add node to mesh" "unexpected response ($(_ctx))"
        fi
    else
        test_skip "Add node to mesh" "no additional config available"
    fi

    # ── Collision check + IP suggestion ──────────────────────────────────────
    api GET "/api/mesh/${mesh_id}/check-collisions"
    assert_ok "Check IP collisions"

    api GET "/api/mesh/${mesh_id}/suggest-ip"
    assert_ok "Suggest IP address"

    # ── Remove the third node ────────────────────────────────────────────────
    if [ -n "$MESH_C" ]; then
        api DELETE "/api/mesh/${mesh_id}/node/${MESH_C}"
        assert_ok "Remove node from mesh"
    else
        test_skip "Remove node from mesh" "no node added"
    fi

    # ── List meshes (should include ours) ────────────────────────────────────
    api GET "/api/mesh/list"
    if assert_ok "List mesh networks (verify creation)"; then
        assert_body_contains "Mesh list includes created mesh" "$mesh_id"
    fi

    # ── Delete the mesh ──────────────────────────────────────────────────────
    api DELETE "/api/mesh/${mesh_id}"
    mesh_deleted=0
    assert_ok "Delete mesh network" && mesh_deleted=1

    # ── Verify deletion ──────────────────────────────────────────────────────
    if [ "$mesh_deleted" = "1" ]; then
        sleep 1
        api GET "/api/mesh/${mesh_id}"
        if [ "$HTTP_STATUS" = "200" ]; then
            assert_status_false "Verify mesh deletion"
        else
            test_pass "Verify mesh deletion"
        fi
    else
        test_skip "Verify mesh deletion" "mesh was not deleted"
    fi
else
    for t in "Get mesh network details" "Add connection to mesh" \
             "Add bulk connections (full mesh)" "Preview mesh changes" \
             "Apply mesh (preview mode)" "Remove connection from mesh" \
             "Upload external config" "Per-mesh upload external config" \
             "Add node to mesh" "Check IP collisions" "Suggest IP address" \
             "Remove node from mesh" "List mesh networks (verify creation)" \
             "Delete mesh network" "Verify mesh deletion"; do
        test_skip "$t" "no mesh network available"
    done
fi

# ── Non-existent mesh must report not-found ──────────────────────────────────
api GET "/api/mesh/non-existent-mesh-${ts}"
if [ "$HTTP_STATUS" = "200" ]; then
    assert_status_false "Get non-existent mesh"
else
    test_pass "Get non-existent mesh"
fi

cleanup_configs

finish_suite "Mesh Network API"
exit $?
