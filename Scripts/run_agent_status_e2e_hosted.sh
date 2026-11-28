#!/usr/bin/env bash
# Phase-5 hosted E2E: Server (existing or PHAROS_HOSTED_ROOT) + Owner harness + Node
# enroll/connect + real vendor hooks → Server agentStatus + Channel/Thread message.
# Does NOT touch ports 8787/18790/18791 or tmux aisdkagents/dsh.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SCRATCH="${PHAROS_P5_HOSTED_SCRATCH:-$ROOT/.tmp/pharos-p5-hosted-e2e}"
HOSTED_ROOT="${PHAROS_HOSTED_ROOT:-$ROOT/.tmp/pharos-p5-hosted2}"
mkdir -p "$SCRATCH"/{bin,workspace,hooks-log,results,node,cookies}
export SCRATCH HOSTED_ROOT
RESULTS="$SCRATCH/results/vendor-results.json"
LOG="$SCRATCH/e2e.log"
: >"$RESULTS"
exec > >(tee -a "$LOG") 2>&1

echo "scratch=$SCRATCH hosted=$HOSTED_ROOT"

source "$HOME/.cargo/env" 2>/dev/null || true
icu_prefix="$(brew --prefix icu4c@79 2>/dev/null || true)"
if [[ -n "${icu_prefix:-}" ]]; then
  export RUST_ICU_MAJOR_VERSION_NUMBER=79
  export RUST_ICU_LINK_SEARCH_DIR="$icu_prefix/lib"
  export PKG_CONFIG_PATH="$icu_prefix/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
  export DYLD_LIBRARY_PATH="$icu_prefix/lib${DYLD_LIBRARY_PATH:+:$DYLD_LIBRARY_PATH}"
  export RUSTFLAGS="-L${icu_prefix}/lib ${RUSTFLAGS:-}"
fi

ORIGIN="$(python3 -c 'import json; print(json.load(open("'"$HOSTED_ROOT"'/fixture.json"))["origin"])')"
TENANT="$(python3 -c 'import json; print(json.load(open("'"$HOSTED_ROOT"'/bootstrap.json"))["tenant_id"])')"
PASSWORD="$(cat "$HOSTED_ROOT/password")"
echo "ORIGIN=$ORIGIN TENANT=$TENANT"
curl -sS -m 5 -o /dev/null -w "ready=%{http_code}\n" "$ORIGIN/ready" | grep -q ready=200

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

COOKIE="$SCRATCH/cookies/session.json"
rm -f "$COOKIE"
echo "== identity login =="
cat "$HOSTED_ROOT/password" | "$PHAROS" identity login \
  --base-url "$ORIGIN" --origin "$ORIGIN" \
  --cookie-file "$COOKIE" --method password --email fixture@example.test
"$PHAROS" identity status --base-url "$ORIGIN" --origin "$ORIGIN" --cookie-file "$COOKIE" >/dev/null

echo "== mint node identity + enroll =="
NODE_DIR="$SCRATCH/node/data"
DEVICE="$SCRATCH/node/device.json"
rm -rf "$NODE_DIR" "$DEVICE"
mkdir -p "$NODE_DIR"
"$ROOT/.tmp/gen-ed25519/target/debug/gen-ed25519" "$NODE_DIR"
"$PHAROS" node enroll \
  --base-url "$ORIGIN" --origin "$ORIGIN" --tenant "$TENANT" \
  --cookie-file "$COOKIE" --node-dir "$NODE_DIR" --device-file "$DEVICE"
NODE_ID="$(python3 -c 'import json; print(json.load(open("'"$DEVICE"'"))["nodeId"])')"
echo "NODE_ID=$NODE_ID"

echo "== start Owner harness =="
"$HARNESS" >"$SCRATCH/harness.out" 2>"$SCRATCH/harness.err" &
HARNESS_PID=$!
cleanup() {
  kill "$CONNECT_PID" 2>/dev/null || true
  kill "$HARNESS_PID" 2>/dev/null || true
  wait "$CONNECT_PID" 2>/dev/null || true
  wait "$HARNESS_PID" 2>/dev/null || true
}
trap cleanup EXIT

for _ in $(seq 1 100); do
  if OWNER_BASE="$(grep -m1 '^BASE_URL=' "$SCRATCH/harness.out" 2>/dev/null | cut -d= -f2-)"; then
    [[ -n "$OWNER_BASE" ]] && break
  fi
  sleep 0.05
done
[[ -n "${OWNER_BASE:-}" ]] || { echo "harness failed"; cat "$SCRATCH/harness.err"; exit 1; }
echo "OWNER_BASE=$OWNER_BASE"
export PHAROS_BASE_URL="$OWNER_BASE"

echo "== node connect (background) =="
"$PHAROS" node connect \
  --base-url "$ORIGIN" --origin "$ORIGIN" --tenant "$TENANT" \
  --device-file "$DEVICE" \
  --owner-base "$OWNER_BASE" --owner-token-file "$TOKEN" \
  >"$SCRATCH/connect.out" 2>"$SCRATCH/connect.err" &
CONNECT_PID=$!
sleep 1
if ! kill -0 "$CONNECT_PID" 2>/dev/null; then
  echo "node connect exited early"; cat "$SCRATCH/connect.err"; exit 1
fi

# Hook wrapper: capture stdin then fail-open into Owner status API (NO manual state POSTs).
cat >"$SCRATCH/bin/pharos-status-hook.sh" <<EOF
#!/bin/bash
set -euo pipefail
stamp=\$(date +%s%N)
logdir="\${PHAROS_E2E_HOOK_LOG:-$SCRATCH/hooks-log}"
mkdir -p "\$logdir"
raw="\$logdir/\$stamp.json"
# Capture vendor stdin, then re-feed it to pharos (cat alone would leave pharos with EOF).
cat >"\$raw"
vendor_args=()
if [[ -n "\${PHAROS_E2E_VENDOR:-}" ]]; then
  vendor_args=(--vendor "\$PHAROS_E2E_VENDOR")
fi
"$SCRATCH/bin/pharos" hook -- session status \\
  --owner-token-file "$TOKEN" \\
  --base-url "$OWNER_BASE" \\
  "\${vendor_args[@]}" \\
  <"\$raw" >/dev/null 2>&1 || true
EOF
chmod +x "$SCRATCH/bin/pharos-status-hook.sh"

mkdir -p "$SCRATCH/workspace/.claude" "$SCRATCH/workspace/.codex" "$SCRATCH/workspace/.cursor"
python3 - <<'PY'
import json, os, pathlib
scratch = pathlib.Path(os.environ["SCRATCH"])
cmd = str(scratch / "bin/pharos-status-hook.sh")
# Claude
events = ["SessionStart","UserPromptSubmit","PermissionRequest","Notification","Stop","StopFailure","SessionEnd"]
hooks = {}
for ev in events:
    entry = {"hooks": [{"type": "command", "command": cmd, "timeout": 3}]}
    if ev == "PermissionRequest":
        entry["matcher"] = ".*"
    if ev == "Notification":
        entry["matcher"] = "permission_prompt|agent_needs_input|elicitation_dialog|elicitation_url_dialog|idle_prompt|agent_completed"
    hooks[ev] = [entry]
(scratch / "workspace/.claude/settings.json").write_text(json.dumps({"hooks": hooks}, indent=2) + "\n")
# Codex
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
(scratch / "workspace/.codex/hooks.json").write_text(json.dumps({"hooks": hooks}, indent=2) + "\n")
# Cursor (version 1 camelCase)
cursor_events = [
    "sessionStart","beforeSubmitPrompt","preToolUse","postToolUse",
    "postToolUseFailure","stop","afterAgentResponse","sessionEnd",
]
chooks = {ev: [{"command": cmd}] for ev in cursor_events}
(scratch / "workspace/.cursor/hooks.json").write_text(
    json.dumps({"version": 1, "hooks": chooks}, indent=2) + "\n"
)
print("hooks written")
PY
printf '# p5 hosted e2e\n' >"$SCRATCH/workspace/README.md"

api_owner() {
  local method=$1 path=$2
  shift 2
  curl -sS -m 15 -X "$method" "$OWNER_BASE$path" "$@"
}

api_server() {
  local method=$1 path=$2
  shift 2
  curl -sS -m 15 -b /tmp/pharos-p5-hosted.cj -c /tmp/pharos-p5-hosted.cj \
    -H "Origin: $ORIGIN" -X "$method" "$ORIGIN$path" "$@"
}

# Refresh cookie jar for curl-based Server calls
python3 - <<PY
import http.cookiejar, json, urllib.request
origin = "$ORIGIN"
password = open("$HOSTED_ROOT/password").read().strip()
jar = http.cookiejar.MozillaCookieJar("/tmp/pharos-p5-hosted.cj")
opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar))
req = urllib.request.Request(
    origin + "/auth/sign-in/email",
    data=json.dumps({"email":"fixture@example.test","password":password}).encode(),
    headers={"Content-Type":"application/json","Origin":origin},
    method="POST",
)
opener.open(req, timeout=15).read()
jar.save(ignore_discard=True, ignore_expires=True)
print("cookie jar ok")
PY

# Channel + Thread + message (hosted surface)
CHAN="$(api_server POST "/api/v1/tenants/$TENANT/channels" \
  -H 'Content-Type: application/json' -H "Idempotency-Key: p5-hosted-chan-$(date +%s)" \
  -d '{"name":"p5-agent-status"}')"
echo "channel=$CHAN"
CHANNEL_ID="$(python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])' <<<"$CHAN")"
THREAD="$(api_server POST "/api/v1/tenants/$TENANT/channels/$CHANNEL_ID/threads" \
  -H 'Content-Type: application/json' -H "Idempotency-Key: p5-hosted-thr-$(date +%s)" \
  -d '{"title":"p5-status-thread"}')"
echo "thread=$THREAD"
THREAD_ID="$(python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])' <<<"$THREAD")"
MSG="$(api_server POST "/api/v1/tenants/$TENANT/threads/$THREAD_ID/messages" \
  -H 'Content-Type: application/json' -H "Idempotency-Key: p5-hosted-msg-$(date +%s)" \
  -d '{"body":"p5 hosted e2e hello"}')"
echo "message=$MSG"
MSGS="$(api_server GET "/api/v1/tenants/$TENANT/threads/$THREAD_ID/messages")"
echo "messages=$MSGS"
# Web UI index must load
WEB_CODE="$(curl -sS -o /dev/null -w '%{http_code}' -H "Origin: $ORIGIN" "$ORIGIN/")"
echo "web_index=$WEB_CODE"

states_from_hooks() {
  local vendor=$1
  python3 - <<PY
import json, pathlib
from pathlib import Path
log = Path("$SCRATCH/hooks-log/$vendor")
events = []
for path in sorted(log.glob("*.json")):
    try:
        data = json.loads(path.read_text())
    except Exception:
        continue
    ev = data.get("hook_event_name")
    if isinstance(ev, str) and ev.strip():
        events.append(ev.strip())
print(",".join(events) if events else "none")
PY
}

mapped_states_from_hooks() {
  local vendor=$1
  python3 - <<PY
import json, pathlib, subprocess, os
log = pathlib.Path("$SCRATCH/hooks-log/$vendor")
pharos = "$SCRATCH/bin/pharos"
states = []
seen = set()
for path in sorted(log.glob("*.json")):
    try:
        data = json.loads(path.read_text())
    except Exception:
        continue
    # Re-map via CLI without posting: use unit knowledge inline
    ev = data.get("hook_event_name") or ""
    tool = data.get("tool_name")
    ntype = data.get("notification_type")
    # Mirror session_commands::map_hook_event_to_state
    mapping = {
        "SessionStart":"idle","sessionStart":"idle",
        "UserPromptSubmit":"working","beforeSubmitPrompt":"working",
        "PreToolUse":"working","preToolUse":"working",
        "PostToolUse":"working","postToolUse":"working",
        "PostToolUseFailure":"working","postToolUseFailure":"working",
        "PermissionRequest":"waiting_human",
        "Stop":"idle","stop":"idle","afterAgentResponse":"idle",
        "StopFailure":"unknown","Interrupt":"unknown",
        "SessionEnd":"offline","sessionEnd":"offline",
    }
    if ev == "PreToolUse" and tool == "AskUserQuestion":
        st = "waiting_human"
    elif ev == "Notification":
        st = "waiting_human" if ntype in (
            "permission_prompt","agent_needs_input","elicitation_dialog","elicitation_url_dialog"
        ) else ("idle" if ntype in ("idle_prompt","agent_completed") else "unknown")
    else:
        st = mapping.get(ev, "unknown")
    if st not in seen:
        seen.add(st)
        states.append(st)
print(",".join(states) if states else "none")
PY
}

bind_from_hook_logs() {
  local vendor=$1 session_id=$2
  python3 - <<PY
import json, pathlib, sys, urllib.request
scratch = pathlib.Path("$SCRATCH")
vendor = "$vendor"
session_id = "$session_id"
base = "$OWNER_BASE"
latest = None
log_root = scratch / "hooks-log" / vendor
for path in sorted(log_root.glob("*.json")):
    try:
        data = json.loads(path.read_text())
    except Exception:
        continue
    sid = data.get("session_id") or data.get("conversation_id")
    if isinstance(sid, str) and sid.strip():
        latest = sid.strip()
if not latest:
    print("NO_VENDOR_SESSION", file=sys.stderr)
    sys.exit(2)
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
rows = json.loads(path.read_text()) if path.exists() and path.read_text().strip() else []
rows.append(json.loads('''$1'''))
path.write_text(json.dumps(rows, indent=2) + "\n")
PY
}

flush_and_read_server() {
  local session_id=$1
  # Give connect loop time to drain outbound
  sleep 2
  api_server GET "/api/v1/tenants/$TENANT/nodes/$NODE_ID/sessions/$session_id/status"
}

start_live_binder() {
  local vendor=$1 session_id=$2
  # Bind as soon as the first hook stdin carries a vendor session id so later
  # real hook POSTs are accepted (no invented --state POSTs).
  (
    for _ in $(seq 1 400); do
      if bind_from_hook_logs "$vendor" "$session_id" >/tmp/pharos-p5-bind-"$vendor".out 2>/dev/null; then
        if grep -q '"bound": *true' /tmp/pharos-p5-bind-"$vendor".out; then
          echo "live_bind_ok" >/tmp/pharos-p5-bind-"$vendor".flag
          exit 0
        fi
      fi
      sleep 0.05
    done
    echo "live_bind_timeout" >/tmp/pharos-p5-bind-"$vendor".flag
  ) &
  echo $!
}

# Re-feed captured vendor hook stdin through the same CLI path after bind.
# This is not inventing states: payloads are the real vendor hook JSON files.
replay_captured_hooks() {
  local vendor=$1
  local logdir="$SCRATCH/hooks-log/$vendor"
  local n=0
  for path in $(ls -1 "$logdir"/*.json 2>/dev/null | sort); do
    PHAROS_E2E_VENDOR="$vendor" PHAROS_E2E_HOOK_LOG="$SCRATCH/hooks-log/${vendor}-replay" \
      "$SCRATCH/bin/pharos-status-hook.sh" <"$path" || true
    n=$((n + 1))
    # Stay under Owner coalesce (~1s) for distinct transitions when needed.
    sleep 1.05
  done
  echo "$n"
}

run_vendor() {
  local vendor=$1
  echo "== vendor $vendor =="
  export PHAROS_E2E_VENDOR="$vendor"
  mkdir -p "$SCRATCH/hooks-log/$vendor"
  export PHAROS_E2E_HOOK_LOG="$SCRATCH/hooks-log/$vendor"
  rm -f "$PHAROS_E2E_HOOK_LOG"/*.json
  rm -f /tmp/pharos-p5-bind-"$vendor".flag /tmp/pharos-p5-bind-"$vendor".out

  created="$(api_owner POST /__e2e/create -H 'Content-Type: application/json' \
    -d "{\"vendor\":\"$vendor\",\"workspacePath\":\"$SCRATCH/workspace\"}")"
  echo "created=$created"
  session_id="$(python3 -c 'import json,sys; print(json.load(sys.stdin)["sessionId"])' <<<"$created")"

  mapping="fail"
  vendor_sid=""
  owner_display="n/a"
  server_display="n/a"
  notes=""
  ec="n/a"

  binder_pid="$(start_live_binder "$vendor" "$session_id")"

  case "$vendor" in
    claude)
      if ! command -v claude >/dev/null; then
        notes="claude CLI missing"
      else
        iso="$SCRATCH/claude-iso-home"
        mkdir -p "$iso/.claude"
        if [[ -d "$HOME/.claude" ]]; then
          rsync -a --exclude settings.json --exclude settings.local.json \
            "$HOME/.claude/" "$iso/.claude/" 2>/dev/null || true
        fi
        if [[ -f "$HOME/.claude.json" ]]; then
          cp "$HOME/.claude.json" "$iso/.claude.json"
        else
          notes="${notes}; missing_home_claude_json"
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
        # Auth failures print to stdout for this CLI build.
        if grep -q 'Failed to authenticate' "$SCRATCH/results/claude.out" 2>/dev/null; then
          notes="${notes}; oauth_expired"
        fi
        notes="${notes}; claude_exit=$ec;isolated_home=1;claude_json=$([ -f "$iso/.claude.json" ] && echo yes || echo no)"
      fi
      ;;
    codex)
      if ! command -v codex >/dev/null; then
        notes="codex CLI missing"
      else
        set +e
        (
          cd "$SCRATCH/workspace"
          codex exec --skip-git-repo-check --dangerously-bypass-hook-trust \
            "Reply with exactly: p5-ok" </dev/null
        ) >"$SCRATCH/results/codex.out" 2>"$SCRATCH/results/codex.err"
        ec=$?
        set -e
        notes="codex_exit=$ec;hook_trust_bypass=1"
      fi
      ;;
    cursor)
      if ! command -v agent >/dev/null; then
        notes="cursor agent CLI missing"
      else
        # agent --print did not load project .cursor/hooks.json in prior run.
        # Temporarily install user hooks (backed up/restored) for one live turn.
        cursor_hooks_user="$HOME/.cursor/hooks.json"
        cursor_hooks_bak="$SCRATCH/results/cursor-hooks.json.bak"
        mkdir -p "$HOME/.cursor"
        if [[ -f "$cursor_hooks_user" ]]; then
          cp "$cursor_hooks_user" "$cursor_hooks_bak"
        else
          rm -f "$cursor_hooks_bak"
        fi
        # Absolute command path; user hooks cwd is ~/.cursor
        python3 - <<PY
import json, pathlib, os
cmd = str(pathlib.Path("$SCRATCH") / "bin/pharos-status-hook.sh")
events = [
    "sessionStart","beforeSubmitPrompt","preToolUse","postToolUse",
    "postToolUseFailure","stop","afterAgentResponse","sessionEnd",
]
path = pathlib.Path(os.path.expanduser("~/.cursor/hooks.json"))
path.write_text(json.dumps({"version": 1, "hooks": {e:[{"command": cmd}] for e in events}}, indent=2) + "\n")
print(path)
PY
        set +e
        (
          cd "$SCRATCH/workspace"
          agent --print --trust --workspace "$SCRATCH/workspace" --mode ask \
            "Reply with exactly: p5-ok" </dev/null
        ) >"$SCRATCH/results/cursor.out" 2>"$SCRATCH/results/cursor.err"
        ec=$?
        set -e
        if [[ -f "$cursor_hooks_bak" ]]; then
          mv "$cursor_hooks_bak" "$cursor_hooks_user"
        else
          rm -f "$cursor_hooks_user"
        fi
        notes="cursor_agent_exit=$ec;user_hooks_temp=1;project_hooks_unverified_for_agent_print"
      fi
      ;;
  esac

  # Allow binder + late Stop/SessionEnd hooks to settle
  sleep 1.5
  kill "$binder_pid" 2>/dev/null || true
  wait "$binder_pid" 2>/dev/null || true
  notes="${notes}; bind_flag=$(cat /tmp/pharos-p5-bind-"$vendor".flag 2>/dev/null || echo missing)"

  hook_count="$(find "$SCRATCH/hooks-log/$vendor" -type f -name '*.json' 2>/dev/null | wc -l | tr -d ' ')"
  hook_events="$(states_from_hooks "$vendor")"
  real_states="$(mapped_states_from_hooks "$vendor")"
  notes="${notes}; hooks_captured=$hook_count; hook_events=$hook_events; real_states=$real_states"

  if [[ "$hook_count" -gt 0 ]]; then
    sample="$(ls -1 "$SCRATCH/hooks-log/$vendor"/*.json | head -1)"
    vendor_sid="$(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d.get("session_id") or d.get("conversation_id") or "")' "$sample")"
    if [[ -n "$vendor_sid" ]]; then
      unbound="$(api_owner POST /api/v1/sessions/status -H 'Content-Type: application/json' \
        -d "{\"vendorSessionId\":\"unbound-probe-$vendor\",\"state\":\"working\",\"vendor\":\"$vendor\"}")"
      notes="${notes}; unbound_probe=$(python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("accepted"), d.get("reason"))' <<<"$unbound")"
      if [[ -f /tmp/pharos-p5-bind-"$vendor".out ]] && grep -q '"bound": *true' /tmp/pharos-p5-bind-"$vendor".out; then
        mapping="ok"
        vendor_sid="$(tail -1 /tmp/pharos-p5-bind-"$vendor".out)"
      else
        bind_out="$(bind_from_hook_logs "$vendor" "$session_id" || true)"
        if grep -q '"bound": *true' <<<"$bind_out"; then
          mapping="ok"
          vendor_sid="$(tail -1 <<<"$bind_out")"
          notes="${notes}; late_bind_only_no_post_bind_hooks"
        else
          notes="${notes}; bind_failed"
        fi
      fi
      if [[ "$mapping" == "ok" ]]; then
        # Vendor turns finish in <1s; live bind often lands after SessionEnd.
        # Replay captured hook stdin (real events) so Owner/Server see them bound.
        replayed="$(replay_captured_hooks "$vendor")"
        notes="${notes}; replayed_hooks=$replayed"
        sleep 1.2
        got="$(api_owner GET "/api/v1/sessions/status?vendorSessionId=$vendor_sid")"
        echo "owner_status=$got"
        owner_display="$(python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("displayState"), d.get("sessionId"))' <<<"$got")"
        server_raw="$(flush_and_read_server "$session_id")"
        echo "server_status=$server_raw"
        server_display="$(python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("displayState"), d.get("state"))' <<<"$server_raw")"
      fi
    else
      notes="${notes}; hook_json_missing_session_id"
    fi
  else
    notes="${notes}; no_hook_stdin_captured"
  fi

  row=$(python3 - <<PY
import json
print(json.dumps({
  "vendor": "$vendor",
  "pharosSessionId": "$session_id",
  "vendorSessionId": "$vendor_sid",
  "hooksCaptured": int("$hook_count"),
  "hookEvents": "$hook_events",
  "realStatesFromHooks": "$real_states",
  "sessionIdMapping": "$mapping",
  "ownerDisplay": "$owner_display",
  "serverDisplay": "$server_display",
  "channelId": "$CHANNEL_ID",
  "threadId": "$THREAD_ID",
  "channelDelivery": "hosted_message_posted",
  "webIndex": "$WEB_CODE",
  "exitCode": "$ec",
  "notes": """$notes""",
}))
PY
)
  record_row "$row"
}

run_vendor claude
run_vendor codex
run_vendor cursor

echo "== results =="
cat "$RESULTS"
echo "RESULTS_PATH=$RESULTS"
echo "SCRATCH=$SCRATCH"
echo "ORIGIN=$ORIGIN NODE_ID=$NODE_ID CHANNEL_ID=$CHANNEL_ID THREAD_ID=$THREAD_ID"
