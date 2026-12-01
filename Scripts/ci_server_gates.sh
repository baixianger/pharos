#!/usr/bin/env bash
# Synthetic Server/Node gates. Run from repository root in the ICU-enabled CI job.
set -euo pipefail
: "${RUNNER_TEMP:?RUNNER_TEMP required}"
: "${CARGO_TARGET_DIR:?CI must set an absolute Cargo target directory}"
[[ "$CARGO_TARGET_DIR" = /* ]] || { echo 'CARGO_TARGET_DIR must be absolute' >&2; exit 1; }
root=$PWD
cd rust
list_and_run() {
  local package=$1 target=$2 name=$3 feature=$4
  local -a args=(--locked -p "$package" --features "$feature" --test "$target" -j 1)
  cargo test "${args[@]}" "$name" -- --list > "$RUNNER_TEMP/discovery.txt"
  grep -Fx "$name: test" "$RUNNER_TEMP/discovery.txt"
  cargo test "${args[@]}" "$name"
}
cargo test --locked -p pharos-server-host --features worker --lib -j 1 real_two_tenant_host_webhook_automatically_creates_maintenance_task -- --list > "$RUNNER_TEMP/host-flow-list.txt"
grep -Fx 'feedback::product_feedback_host_flow_test::real_two_tenant_host_webhook_automatically_creates_maintenance_task: test' "$RUNNER_TEMP/host-flow-list.txt"
# The existing full worker lib run executes this test; discovery above ensures it exists.
export PHAROS_FEEDBACK_SECURITY_RECEIPTS="$RUNNER_TEMP/feedback-security.json"
cargo test --locked -p pharos-server-host --features worker --lib -j 1 private_security_release_http_human_approval_and_ack -- --list > "$RUNNER_TEMP/security-list.txt"
grep -Fx 'feedback::tests::private_security_release_http_human_approval_and_ack: test' "$RUNNER_TEMP/security-list.txt"
cargo test --locked -p pharos-server-host --features worker --lib -j 1 private_security_release_http_human_approval_and_ack
test -s "$PHAROS_FEEDBACK_SECURITY_RECEIPTS"
list_and_run pharos-server-host product_feedback_host product_feedback_host_disabled_by_default_and_rejects_unbound_config worker
list_and_run pharos-server-host product_feedback_host_positive real_two_tenant_product_feedback_host_starts_and_releases_lease worker
# The HostedTask fixture writes four redacted HTTP records into a private directory.
hosted_task_private=$(umask 077; mktemp -d "$RUNNER_TEMP/hosted-task.XXXXXXXX")
hosted_task_receipts="$hosted_task_private/receipts.json"
test "$(stat -c '%a' "$hosted_task_private")" = 700
cargo test --locked -p pharos-server-host --test hosted_collaboration_http -j 1 identity_bound_channel_to_node_result_and_review -- --exact --list > "$hosted_task_private/discovery.txt"
grep -Fx 'identity_bound_channel_to_node_result_and_review: test' "$hosted_task_private/discovery.txt"
PHAROS_TEST_HOSTED_TASK_EVIDENCE="$hosted_task_receipts" cargo test --locked -p pharos-server-host --test hosted_collaboration_http -j 1 identity_bound_channel_to_node_result_and_review -- --exact
test -s "$hosted_task_receipts"
test "$(stat -c '%a' "$hosted_task_receipts")" = 600
export PHAROS_NATIVE_HUMAN_RECEIPTS="$RUNNER_TEMP/native-human.json"
list_and_run pharos-server-http native_human scoped_node_poll_and_human_response_survive_lost_ack server-identity
test -s "$PHAROS_NATIVE_HUMAN_RECEIPTS"
native_private="$RUNNER_TEMP/native-dual-private"
mkdir -m 700 "$native_private"
export PHAROS_NATIVE_DUAL_RECEIPTS="$native_private/receipts.json"
list_and_run pharos-server-http native_human ephemeral_http_both_card_shapes_are_scoped_and_consumed_once server-identity
test -s "$PHAROS_NATIVE_DUAL_RECEIPTS"
test "$(stat -c '%a' "$native_private")" = 700
test "$(stat -c '%a' "$PHAROS_NATIVE_DUAL_RECEIPTS")" = 600
cargo build --locked -p pharos-daemon --example node_hitl_bridge_fixture --example node_directory_bridge_fixture -j 1
export PHAROS_TEST_HITL_CLI="$CARGO_TARGET_DIR/debug/pharos"
export PHAROS_TEST_HITL_NODE_EXAMPLE="$CARGO_TARGET_DIR/debug/examples/node_hitl_bridge_fixture"
export PHAROS_TEST_DIRECTORY_CLI="$PHAROS_TEST_HITL_CLI"
export PHAROS_TEST_DIRECTORY_NODE_EXAMPLE="$CARGO_TARGET_DIR/debug/examples/node_directory_bridge_fixture"
export PHAROS_NODE_DIRECTORY_RECEIPTS="$RUNNER_TEMP/node-directory.json"
test -x "$PHAROS_TEST_HITL_CLI" && test -x "$PHAROS_TEST_HITL_NODE_EXAMPLE" && test -x "$PHAROS_TEST_DIRECTORY_NODE_EXAMPLE"
cargo test --locked -p pharos-server-http --features server-identity --test native_human -j 1 actual_node_worker_reads_and_answers_through_server_router -- --ignored --list > "$RUNNER_TEMP/native-joint-list.txt"
grep -Fx 'actual_node_worker_reads_and_answers_through_server_router: test' "$RUNNER_TEMP/native-joint-list.txt"
cargo test --locked -p pharos-server-http --features server-identity --test native_human -j 1 actual_node_worker_reads_and_answers_through_server_router -- --ignored --nocapture
cargo test --locked -p pharos-server-host --test node_directory_joint -j 1 real_host_shipping_cli_and_synthetic_owner_resolver -- --ignored --list > "$RUNNER_TEMP/directory-joint-list.txt"
grep -Fx 'real_host_shipping_cli_and_synthetic_owner_resolver: test' "$RUNNER_TEMP/directory-joint-list.txt"
cargo test --locked -p pharos-server-host --test node_directory_joint -j 1 real_host_shipping_cli_and_synthetic_owner_resolver -- --ignored --nocapture
test -s "$PHAROS_NODE_DIRECTORY_RECEIPTS"
export PHAROS_ORG_RECEIPTS="$RUNNER_TEMP/organization.json"
export PHAROS_GUEST_PENDING_RECEIPTS="$RUNNER_TEMP/guest-pending.json"
export PHAROS_DIRECTORY_RECEIPTS="$RUNNER_TEMP/directory.json"
list_and_run pharos-server-host guest_channel_http guest_http_real_abc_human_and_agent_grants_are_independent worker
(unset PHAROS_ORG_RECEIPTS; list_and_run pharos-server-host guest_channel_http human_guest_revoke_blocks_main_thread_without_revoking_agent worker)
list_and_run pharos-server-host guest_pending_http guest_pending_invitation_actions_real_http worker
list_and_run pharos-server-host directory_host real_host_directory_publish_read_remove_and_tenant_fence worker
for file in "$PHAROS_ORG_RECEIPTS" "$PHAROS_GUEST_PENDING_RECEIPTS" "$PHAROS_DIRECTORY_RECEIPTS"; do test -s "$file"; done
cargo test --locked -p pharos-api --test server_identity_openapi -j 1
cd "$root"
if ! Scripts/export_openapi.sh --check; then
  echo "OpenAPI drift detected. Run: Scripts/export_openapi.sh && git add contracts/openapi && commit." >&2
  exit 1
fi
python3 Scripts/check_openapi.py contracts/openapi/current.json \
  --baseline contracts/openapi/incomplete-baseline.json
python3 Scripts/check_openapi.py contracts/openapi/server.json \
  --baseline contracts/openapi/incomplete-baseline.json
# Fresh exports for downstream contract validators (same bytes as committed snapshots).
cp contracts/openapi/server.json "$RUNNER_TEMP/server-openapi.json"
cp contracts/openapi/current.json "$RUNNER_TEMP/node-openapi.json"
python3 -m venv "$RUNNER_TEMP/server-contract-venv"
py="$RUNNER_TEMP/server-contract-venv/bin/python"
"$py" -m pip install -r Tests/Contracts/requirements-kanban.txt
server="$RUNNER_TEMP/server-openapi.json"
for name in agent_capabilities channel_stream directory feedback feedback_security guest_invitation guest_pending guest_stream human_request native_human organization superagent task_invitations webhook; do
  "$py" "Tests/Contracts/validate_server_${name}.py" "$server"
done
"$py" Tests/Contracts/validate_server_organization_http.py "$server" "$PHAROS_ORG_RECEIPTS"
"$py" Tests/Contracts/test_webhook_validator.py
"$py" Tests/Contracts/validate_server_webhook_http.py "$server" "$RUNNER_TEMP/host-webhook-private/receipts.json"
"$py" Tests/Contracts/validate_server_draft_http.py "$server" "$PHAROS_GUEST_PENDING_RECEIPTS"
"$py" Tests/Contracts/validate_server_draft_http.py "$server" "$PHAROS_DIRECTORY_RECEIPTS"
"$py" Tests/Contracts/validate_server_draft_http.py "$server" "$PHAROS_NATIVE_HUMAN_RECEIPTS"
"$py" Tests/Contracts/validate_native_ephemeral_http.py "$server" "$PHAROS_NATIVE_DUAL_RECEIPTS"
"$py" Tests/Contracts/validate_server_draft_http.py "$server" "$PHAROS_FEEDBACK_SECURITY_RECEIPTS"
"$py" Tests/Contracts/validate_server_draft_http.py "$server" "$hosted_task_receipts"
test -s "$RUNNER_TEMP/product-feedback-evidence.json"
"$py" Tests/Contracts/validate_server_draft_http.py "$server" "$RUNNER_TEMP/product-feedback-evidence.json"
"$py" Tests/Contracts/validate_node_directory_resolve_http.py "$RUNNER_TEMP/node-openapi.json" "$PHAROS_NODE_DIRECTORY_RECEIPTS"
