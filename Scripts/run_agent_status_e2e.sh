#!/usr/bin/env bash
# Phase-5 ADR-0016 E2E against an isolated Owner harness (does not touch 18790,
# 8787, 18791, tmux aisdkagents, or dsh). Writes a results JSON under the scratch root.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SCRATCH="${PHAROS_P5_SCRATCH:-$(mktemp -d /tmp/pharos-p5-e2e.XXXXXX)}"
export SCRATCH
mkdir -p "$SCRATCH"/{bin,workspace,hooks-log,results}
RESULTS="$SCRATCH/results/vendor-results.json"
LOG="$SCRATCH/e2e.log"
exec > >(tee -a "$LOG") 2>&1

echo "scratch=$SCRATCH"

source "$HOME/.cargo/env" 2>/dev/null || true
icu_prefix="$(brew --prefix icu4c@79 2>/dev/null || true)"
if [[ -n "${icu_prefix:-}" ]]; then
  export RUST_ICU_MAJOR_VERSION_NUMBER=79
  export RUST_ICU_LINK_SEARCH_DIR="$icu_prefix/lib"
  export PKG_CONFIG_PATH="$icu_prefix/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
  export DYLD_LIBRARY_PATH="$icu_prefix/lib${DYLD_LIBRARY_PATH:+:$DYLD_LIBRARY_PATH}"
  export RUSTFLAGS="-L${icu_prefix}/lib ${RUSTFLAGS:-}"
fi

echo "== build harness + CLI =="
(
  cd "$ROOT/rust"
  cargo build -q -p pharos-http --example agent_status_e2e_harness
  cargo build -q -p pharos-cli --bin pharos
)
HARNESS="$ROOT/rust/target/debug/examples/agent_status_e2e_harness"
PHAROS="$ROOT/rust/target/debug/pharos"
cp "$PHAROS" "$SCRATCH/bin/pharos"
chmod +x "$SCRATCH/bin/pharos"
export PATH="$SCRATCH/bin:/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:$HOME/.local/bin"

TOKEN="$SCRATCH/owner-token"
printf 'e2e-owner-token\n' >"$TOKEN"
chmod 600 "$TOKEN"

echo "== start harness =="
"$HARNESS" >"$SCRATCH/harness.out" 2>"$SCRATCH/harness.err" &
HARNESS_PID=$!
cleanup() {
  kill "$HARNESS_PID" 2>/dev/null || true
  wait "$HARNESS_PID" 2>/dev/null || true
}
trap cleanup EXIT

for _ in $(seq 1 100); do
  if BASE_URL="$(grep -m1 '^BASE_URL=' "$SCRATCH/harness.out" 2>/dev/null | cut -d= -f2-)"; then
    [[ -n "$BASE_URL" ]] && break
  fi
  sleep 0.05
done
[[ -n "${BASE_URL:-}" ]] || { echo "harness failed to print BASE_URL"; cat "$SCRATCH/harness.err"; exit 1; }
echo "BASE_URL=$BASE_URL"
export PHAROS_BASE_URL="$BASE_URL"

# Hook wrapper: capture stdin JSON then fail-open into Owner status API.
cat >"$SCRATCH/bin/pharos-status-hook.sh" <<EOF
#!/bin/bash
set -euo pipefail
stamp=\$(date +%s%N)
logdir="\${PHAROS_E2E_HOOK_LOG:-$SCRATCH/hooks-log}"
mkdir -p "\$logdir"
raw="\$logdir/\$stamp.json"
# Capture vendor stdin, then re-feed it to pharos (cat alone would leave pharos with EOF).
cat >"\$raw"
# Best-effort vendor label from env (set by driver).
vendor_args=()
if [[ -n "\${PHAROS_E2E_VENDOR:-}" ]]; then
  vendor_args=(--vendor "\$PHAROS_E2E_VENDOR")
fi
"$SCRATCH/bin/pharos" hook -- session status \\
  --owner-token-file "$TOKEN" \\
  --base-url "$BASE_URL" \\
  "\${vendor_args[@]}" \\
  <"\$raw" >/dev/null 2>&1 || true
EOF
chmod +x "$SCRATCH/bin/pharos-status-hook.sh"

mkdir -p "$SCRATCH/workspace/.claude" "$SCRATCH/workspace/.codex"
python3 - <<'PY'
import json, os, pathlib
scratch = pathlib.Path(os.environ["SCRATCH"])
cmd = str(scratch / "bin/pharos-status-hook.sh")
events = [
    "SessionStart",
    "UserPromptSubmit",
    "PermissionRequest",
    "Notification",
    "Stop",
    "StopFailure",
    "SessionEnd",
]
hooks = {}
for ev in events:
    entry = {"hooks": [{"type": "command", "command": cmd, "timeout": 3}]}
    if ev in ("PermissionRequest", "Notification"):
        entry["matcher"] = ".*" if ev == "PermissionRequest" else "permission_prompt|agent_needs_input|elicitation_dialog|elicitation_url_dialog|idle_prompt|agent_completed"
    hooks[ev] = [entry]
path = scratch / "workspace/.claude/settings.json"
path.write_text(json.dumps({"hooks": hooks}, indent=2) + "\n")
print(path)
PY

python3 - <<'PY'
import json, os, pathlib
scratch = pathlib.Path(os.environ["SCRATCH"])
cmd = str(scratch / "bin/pharos-status-hook.sh")
events = {
    "SessionStart": {},
    "UserPromptSubmit": {},
    "PermissionRequest": {"matcher": "*"},
    "Stop": {"matcher": "*"},
    "Interrupt": {},
    "SessionEnd": {},
}
hooks = {}
for ev, extra in events.items():
    body = {"type": "command", "async": True, "timeout": 3, "command": cmd}
    if ev == "SessionEnd":
        body.pop("async", None)
    group = {"hooks": [body]}
    group.update(extra)
    hooks[ev] = [group]
path = scratch / "workspace/.codex/hooks.json"
path.write_text(json.dumps({"hooks": hooks}, indent=2) + "\n")
print(path)
PY

printf '# p5 e2e\n' >"$SCRATCH/workspace/README.md"

api() {
  local method=$1 path=$2
  shift 2
  curl -sS -m 15 -X "$method" "$BASE_URL$path" "$@"
}

bind_from_hook_logs() {
  local vendor=$1 session_id=$2
  python3 - <<PY
import json, pathlib, sys
scratch = pathlib.Path("$SCRATCH")
vendor = "$vendor"
session_id = "$session_id"
base = "$BASE_URL"
latest = None
log_root = scratch / "hooks-log" / vendor
if not log_root.is_dir():
    log_root = scratch / "hooks-log"
for path in sorted(log_root.glob("*.json")):
    try:
        data = json.loads(path.read_text())
    except Exception:
        continue
    sid = data.get("session_id")
    if isinstance(sid, str) and sid.strip():
        latest = sid.strip()
if not latest:
    print("NO_VENDOR_SESSION", file=sys.stderr)
    sys.exit(2)
import urllib.request
req = urllib.request.Request(
    base + "/__e2e/bind",
    data=json.dumps({"sessionId": session_id, "vendorSessionId": latest, "vendor": vendor}).encode(),
    headers={"Content-Type": "application/json"},
    method="POST",
)
print(urllib.request.urlopen(req, timeout=10).read().decode())
print(latest)
PY
}

record_row() {
  python3 - <<PY
import json, pathlib
path = pathlib.Path("$RESULTS")
rows = json.loads(path.read_text()) if path.exists() else []
rows.append(json.loads('''$1'''))
path.write_text(json.dumps(rows, indent=2) + "\n")
PY
}

run_vendor() {
  local vendor=$1
  echo "== vendor $vendor =="
  export PHAROS_E2E_VENDOR="$vendor"
  mkdir -p "$SCRATCH/hooks-log/$vendor"
  # Point wrapper at per-vendor log dir for this run.
  export PHAROS_E2E_HOOK_LOG="$SCRATCH/hooks-log/$vendor"
  rm -f "$PHAROS_E2E_HOOK_LOG"/*.json

  created="$(api POST /__e2e/create -H 'Content-Type: application/json' \
    -d "{\"vendor\":\"$vendor\",\"workspacePath\":\"$SCRATCH/workspace\"}")"
  echo "created=$created"
  session_id="$(python3 -c 'import json,sys; print(json.load(sys.stdin)["sessionId"])' <<<"$created")"

  status_unbound="n/a"
  status_bound="n/a"
  mapping="fail"
  transitions="none"
  delivery="not_exercised"
  notes=""
  vendor_sid=""

  case "$vendor" in
    claude)
      if ! command -v claude >/dev/null; then
        notes="claude CLI missing"
      else
        # Short non-interactive turn; do not use --bare (skips hooks).
        # Global ~/.claude settings/enterprise policy can suppress project hooks;
        # use an isolated HOME that keeps auth material but installs our hooks.
        iso="$SCRATCH/claude-iso-home"
        mkdir -p "$iso/.claude"
        if [[ -d "$HOME/.claude" ]]; then
          rsync -a --exclude settings.json --exclude settings.local.json \
            "$HOME/.claude/" "$iso/.claude/" 2>/dev/null || true
        fi
        # Claude reads ~/.claude.json for auth/onboarding; missing file → exit 1.
        if [[ -f "$HOME/.claude.json" ]]; then
          cp "$HOME/.claude.json" "$iso/.claude.json"
        fi
        cp "$SCRATCH/workspace/.claude/settings.json" "$iso/.claude/settings.json"
        set +e
        (
          cd "$SCRATCH/workspace"
          HOME="$iso" claude -p "Reply with exactly: p5-ok" \
            --allowedTools "" \
            --max-turns 1
        ) >"$SCRATCH/results/claude.out" 2>"$SCRATCH/results/claude.err"
        ec=$?
        set -e
        notes="claude_exit=$ec;isolated_home_hooks=1"
      fi
      ;;
    codex)
      if ! command -v codex >/dev/null; then
        notes="codex CLI missing"
      else
        set +e
        (
          cd "$SCRATCH/workspace"
          # Project hooks require trust; automation bypass is intentional for this fixture.
          codex exec --skip-git-repo-check --dangerously-bypass-hook-trust \
            "Reply with exactly: p5-ok" </dev/null
        ) >"$SCRATCH/results/codex.out" 2>"$SCRATCH/results/codex.err"
        ec=$?
        set -e
        notes="codex_exit=$ec;hook_trust_bypass=1"
      fi
      ;;
    cursor)
      notes="Cursor hooks use a different schema (version+camelCase); zero-touch status install not Step-1; skipped live"
      delivery="n/a"
      ;;
    agy)
      notes="agy/Gemini hooks use named groups; Pharos status install Unverified; skipped live"
      delivery="n/a"
      ;;
  esac

  hook_count="$(find "$SCRATCH/hooks-log/$vendor" -type f -name '*.json' 2>/dev/null | wc -l | tr -d ' ')"
  notes="${notes}; hooks_captured=$hook_count"

  if [[ "$hook_count" -gt 0 ]]; then
    # Probe unbound then bind.
    sample="$(ls -1 "$SCRATCH/hooks-log/$vendor"/*.json | head -1)"
    vendor_sid="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("session_id",""))' "$sample")"
    if [[ -n "$vendor_sid" ]]; then
      unbound="$(api POST /api/v1/sessions/status -H 'Content-Type: application/json' \
        -d "{\"vendorSessionId\":\"$vendor_sid\",\"state\":\"working\",\"vendor\":\"$vendor\"}")"
      status_unbound="$(python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("accepted"), d.get("reason"))' <<<"$unbound")"
      bind_out="$(bind_from_hook_logs "$vendor" "$session_id" || true)"
      if grep -q '"bound": *true' <<<"$bind_out"; then
        mapping="ok"
        vendor_sid="$(tail -1 <<<"$bind_out")"
        # Replay representative states.
        for st in idle working waiting_human offline; do
          resp="$(api POST /api/v1/sessions/status -H 'Content-Type: application/json' \
            -d "{\"vendorSessionId\":\"$vendor_sid\",\"state\":\"$st\",\"vendor\":\"$vendor\"}")"
          echo "state $st -> $resp"
        done
        # Force coalesce bypass by waiting >1s then working again
        sleep 1.1
        api POST /api/v1/sessions/status -H 'Content-Type: application/json' \
          -d "{\"vendorSessionId\":\"$vendor_sid\",\"state\":\"working\",\"vendor\":\"$vendor\"}" >/dev/null
        got="$(api GET "/api/v1/sessions/status?vendorSessionId=$vendor_sid")"
        status_bound="$(python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("accepted"), d.get("displayState"), d.get("sessionId"))' <<<"$got")"
        sess="$(api GET "/api/v1/sessions/$session_id")"
        echo "session=$sess"
        transitions="posted_idle_working_waiting_human_offline_and_read"
        # Expiry (~2m) not waited in overnight loop; covered by unit tests.
        notes="${notes}; expiry_live=skipped_unit_covered"
      else
        notes="${notes}; bind_failed"
      fi
    else
      notes="${notes}; hook_json_missing_session_id"
    fi
  else
    notes="${notes}; no_hook_stdin_captured"
  fi

  # Channel/Thread delivery requires hosted Server + membership; not on this Owner harness.
  if [[ "$delivery" == "not_exercised" ]]; then
    delivery="owner_harness_has_no_hosted_channel_surface"
  fi

  row=$(python3 - <<PY
import json
print(json.dumps({
  "vendor": "$vendor",
  "pharosSessionId": "$session_id",
  "vendorSessionId": "$vendor_sid",
  "hooksCaptured": int("$hook_count"),
  "unboundProbe": "$status_unbound",
  "boundRead": "$status_bound",
  "sessionIdMapping": "$mapping",
  "statusTransitions": "$transitions",
  "channelDelivery": "$delivery",
  "notes": """$notes""",
}))
PY
)
  record_row "$row"
}

run_vendor claude
run_vendor codex
run_vendor cursor
run_vendor agy

echo "== results =="
cat "$RESULTS"
echo "RESULTS_PATH=$RESULTS"
echo "SCRATCH=$SCRATCH"
