#!/usr/bin/env bash
# Opt-in per-provider live regression suite (t256u part 2).
#
# NEVER part of the default gates. It needs live vendor CLIs, a built
# `pharos` CLI, and (for dsh) a real dsh Host. It induces each supported
# agent-initiated dialog type through Pharos, answers it via the real API, and
# verifies the answer was delivered on the provider's real channel. On success it
# records CLI version + date + evidence into docs/providers/live-evidence.json
# and re-blesses the generated docs/providers/CAPABILITIES.md — never by hand.
#
# Usage:
#   PHAROS_LIVE_REGRESSION=1 ./scripts/provider-live-regression.sh
#   PHAROS_LIVE_REGRESSION=1 ./scripts/provider-live-regression.sh --provider dsh
#
# Opt-ins / knobs:
#   PHAROS_LIVE_PROVIDER          space/comma list (default: codex dsh cursor-acp claude agy)
#   PHAROS_LIVE_PORT              loopback port for the spawned server (default 8899;
#                                 :3080 and :8787 are refused; never touch the user's DSH Host)
#   PHAROS_LIVE_CLI_BIN           pharos binary (default rust/target/debug/pharos)
#   PHAROS_LIVE_SCRATCH           evidence root (default ~/personal/pharos-msg-test/provider-live-regression)
#   PHAROS_LIVE_TIMEOUT           seconds to wait for a dialog / final answer (default 240)
#   PHAROS_LIVE_API_TIMEOUT       seconds for each HTTP API call (default 120; was 30,
#                                 which aborted a live POST /sessions while a cargo
#                                 workspace test was starving the machine)
#   PHAROS_LIVE_DATE              YYYY-MM-DD recorded in the sidecar (default today; pass the
#                                 Copenhagen date explicitly so evidence is unambiguous)
#   PHAROS_LIVE_ALLOW_VERSION_BUMP=1  accept a detected CLI bump for this run (still reported,
#                                 never silently recorded)
#   PHAROS_CODEX_HOME             isolated CODEX_HOME for the product path (default $outdir/codex-home)
#   PHAROS_CURSOR_AGENT_EXECUTABLE  cursor-agent binary or stdio wrapper (box ACP fallback)
#   PHAROS_LIVE_FORCE_AGY=1       retry agy even when the suite would skip it for quota
#   --no-update                   run and report but do not write the sidecar / re-bless the doc
#   --keep                        keep the scratch server data dirs (logs/evidence are always kept)
#
# Notes:
# - Codex approval evidence reuses the existing `codex_hitl_live` gate
#   (PHAROS_RUST_SESSION_HITL_LIVE=1); it does not fork a conflicting gate.
# - Cursor argv has no request/reply channel and is skipped by design; cursor-acp
#   is induced through pharos serve. On the Mac mini, cursor-agent may be blocked
#   by a locked login keychain — set PHAROS_CURSOR_AGENT_EXECUTABLE to a stdio
#   wrapper that talks to a signed-in box `cursor-agent acp` (never unlock the
#   mini keychain).
# - Agy is skipped while its Individual quota is exhausted (noted 2026-11-12);
#   set PHAROS_LIVE_FORCE_AGY=1 to retry. This is not treated as a code bug.
# - Antigravity question elicitation is gated off until a real frame is captured;
#   only its permission approval is induced.
# - Never prints secrets; secret answers use a dummy value and the provider reply
#   only ever persists SECRET_ANSWER_PLACEHOLDER.
#
# Exit codes: 0 all requested providers passed (or gate not set => skip),
#             1 a provider failed, 2 usage / environment error, 3 CLI version bump
#             accepted via PHAROS_LIVE_ALLOW_VERSION_BUMP=1.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUST_DIR="$ROOT/rust"
SIDECAR="$ROOT/docs/providers/live-evidence.json"
CLI_BIN="${PHAROS_LIVE_CLI_BIN:-$RUST_DIR/target/debug/pharos}"
SCRATCH_BASE="${PHAROS_LIVE_SCRATCH:-$HOME/personal/pharos-msg-test/provider-live-regression}"
PORT="${PHAROS_LIVE_PORT:-8899}"
TIMEOUT="${PHAROS_LIVE_TIMEOUT:-240}"
DATE="${PHAROS_LIVE_DATE:-$(date +%Y-%m-%d)}"
PROVIDERS_RAW="${PHAROS_LIVE_PROVIDER:-codex dsh cursor-acp claude agy}"
UPDATE=1
KEEP=0

usage() {
  sed -n '2,38p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
  exit 0
}

while (($#)); do
  case "$1" in
    --provider) PROVIDERS_RAW="${2:?--provider needs a value}"; shift 2 ;;
    --provider=*) PROVIDERS_RAW="${1#*=}"; shift ;;
    --port) PORT="${2:?--port needs a value}"; shift 2 ;;
    --port=*) PORT="${1#*=}"; shift ;;
    --no-update) UPDATE=0; shift ;;
    --keep) KEEP=1; shift ;;
    -h|--help) usage ;;
    *) echo "unknown argument: $1 (try --help)" >&2; exit 2 ;;
  esac
done

if [[ "${PHAROS_LIVE_REGRESSION:-}" != "1" ]]; then
  echo "skip: provider live regression is opt-in; re-run with PHAROS_LIVE_REGRESSION=1" >&2
  echo "      (it starts live vendor CLIs and a loopback Pharos web server)" >&2
  exit 0
fi
if [[ "$PORT" == "3080" || "$PORT" == "8787" ]]; then
  echo "refusing port :$PORT: that is the user's DSH Host / default Pharos port" >&2
  exit 2
fi
if ! command -v python3 >/dev/null 2>&1; then
  echo "python3 is required for the live driver" >&2
  exit 2
fi
if ! command -v curl >/dev/null 2>&1; then
  echo "curl is required for readiness checks" >&2
  exit 2
fi
if [[ ! -x "$CLI_BIN" ]]; then
  echo "pharos binary not found at $CLI_BIN" >&2
  echo "build it first: (cd rust && cargo build -p pharos-cli)" >&2
  exit 2
fi

# Dedupe the requested provider list without mapfile (macOS ships bash 3.2).
REQUESTED=""
for provider in $(printf '%s\n' "${PROVIDERS_RAW//,/ }" | tr ' ' '\n' | sed '/^$/d'); do
  case " $REQUESTED " in
    *" $provider "*) ;;
    *) REQUESTED="${REQUESTED:+$REQUESTED }$provider" ;;
  esac
done

if [[ -z "$REQUESTED" ]]; then
  echo "no providers requested (PHAROS_LIVE_PROVIDER/--provider was empty)" >&2
  exit 2
fi

echo "== provider live regression =="
echo "root:    $ROOT"
echo "cli:     $CLI_BIN"
echo "scratch: $SCRATCH_BASE"
echo "date:    $DATE (Europe/Copenhagen)"
echo "update:  $UPDATE"
echo

FAILED_TEXT=""
BUMPED_TEXT=""
RECORDED_TEXT=""
EVIDENCE_TEXT=""

fail() { FAILED_TEXT="${FAILED_TEXT}${FAILED_TEXT:+$'\n'}$*"; }
recorded() { RECORDED_TEXT="${RECORDED_TEXT}${RECORDED_TEXT:+$'\n'}$*"; }
bumped() { BUMPED_TEXT="${BUMPED_TEXT}${BUMPED_TEXT:+$'\n'}$*"; }
remember_evidence() { EVIDENCE_TEXT="${EVIDENCE_TEXT}${EVIDENCE_TEXT:+$'\n'}$*"; }

cleanup_server() {
  local pid="${1:-}"
  if [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null; then
    kill "$pid" 2>/dev/null || true
    local waits=0
    while kill -0 "$pid" 2>/dev/null && ((waits < 20)); do
      sleep 0.2
      waits=$((waits + 1))
    done
    kill -9 "$pid" 2>/dev/null || true
  fi
}

provider_cli() {
  case "$1" in
    codex) printf '%s' "${PHAROS_CODEX_BIN:-codex}" ;;
    dsh) printf '%s' "${PHAROS_DSH_BIN:-dsh}" ;;
    cursor-acp|cursor) printf '%s' "${PHAROS_CURSOR_BIN:-cursor-agent}" ;;
    claude) printf '%s' "${PHAROS_CLAUDE_BIN:-claude}" ;;
    agy) printf '%s' "${PHAROS_AGY_BIN:-agy}" ;;
    *) printf '%s' "" ;;
  esac
}

provider_version() {
  local binary="$1"
  local raw
  raw="$(command -v "$binary" >/dev/null 2>&1 && "$binary" --version 2>/dev/null || true)"
  if [[ -z "$raw" ]]; then
    printf '%s' ""
    return 0
  fi
  python3 - "$raw" <<'PY'
import re, sys
raw = sys.argv[1].strip().splitlines()[0]
for token in raw.split():
    token = token.strip(",;()")
    candidate = token[1:] if token[:1] in ("v", "V") else token
    if candidate[:1].isdigit() and "." in candidate and re.fullmatch(r"[0-9A-Za-z.\-]+", candidate):
        print(candidate)
        break
else:
    print(raw)
PY
}

drift_status() {
  # exit 0 = match or no recorded version, exit 2 = CLI version bump.
  python3 - "$SIDECAR" "$1" "$2" <<'PY'
import json, sys
sidecar_path, provider, installed = sys.argv[1:4]
with open(sidecar_path, encoding="utf-8") as fh:
    sidecar = json.load(fh)
entry = sidecar["providers"][provider]
recorded = entry.get("liveCliVersion") or entry.get("knownCliVersion")
if not recorded:
    sys.exit(0)
if recorded == installed:
    sys.exit(0)
print("recorded %s -> installed %s" % (recorded, installed))
sys.exit(2)
PY
}

run_codex_approval_roundtrip() {
  local log="$1"
  (
    cd "$RUST_DIR"
    PHAROS_RUST_SESSION_HITL_LIVE=1 \
      cargo test -p pharos-hitl --test codex_hitl_live -- --nocapture
  ) 2>&1 | tee "$log"
  return "${PIPESTATUS[0]}"
}

drive_provider_via_pharos() {
  # $1 provider, $2 port, $3 evidence dir, $4 prompt
  local provider="$1" port="$2" outdir="$3" prompt="$4"
  local server_log="$outdir/server.log"
  local data_dir="$outdir/data"
  local workspace="$outdir/workspace"
  mkdir -p "$data_dir" "$workspace"
  : >"$server_log"

  local base="http://127.0.0.1:$port"
  local pid=""
  case "$provider" in
    dsh)
      # Isolated DSH_HOME under the evidence dir — never the user's ~/.dsh /
      # :3080 Host. Credentials are copied in by the adapter.
      mkdir -p "$outdir/dsh-home"
      PHAROS_DSH_HOME="${PHAROS_DSH_HOME:-$outdir/dsh-home}" \
      PHAROS_DSH_WORKSPACE="$workspace" \
        "$CLI_BIN" serve --addr "127.0.0.1:$port" --data-dir "$data_dir" \
        --session-adapter "$provider" >>"$server_log" 2>&1 &
      pid=$!
      ;;
    claude)
      if [[ -n "${PHAROS_CLAUDE_BIN:-}" ]]; then
        PHAROS_CLAUDE_BIN="$PHAROS_CLAUDE_BIN" \
          "$CLI_BIN" serve --addr "127.0.0.1:$port" --data-dir "$data_dir" \
          --session-adapter "$provider" >>"$server_log" 2>&1 &
      else
        "$CLI_BIN" serve --addr "127.0.0.1:$port" --data-dir "$data_dir" \
          --session-adapter "$provider" >>"$server_log" 2>&1 &
      fi
      pid=$!
      ;;
    codex)
      mkdir -p "$outdir/codex-home"
      PHAROS_CODEX_HOME="${PHAROS_CODEX_HOME:-$outdir/codex-home}" \
        "$CLI_BIN" serve --addr "127.0.0.1:$port" --data-dir "$data_dir" \
        --session-adapter "$provider" >>"$server_log" 2>&1 &
      pid=$!
      ;;
    cursor-acp)
      if [[ -n "${PHAROS_CURSOR_AGENT_EXECUTABLE:-}" ]]; then
        PHAROS_CURSOR_AGENT_EXECUTABLE="$PHAROS_CURSOR_AGENT_EXECUTABLE" \
          "$CLI_BIN" serve --addr "127.0.0.1:$port" --data-dir "$data_dir" \
          --session-adapter "$provider" >>"$server_log" 2>&1 &
      else
        "$CLI_BIN" serve --addr "127.0.0.1:$port" --data-dir "$data_dir" \
          --session-adapter "$provider" >>"$server_log" 2>&1 &
      fi
      pid=$!
      ;;
    *)
      "$CLI_BIN" serve --addr "127.0.0.1:$port" --data-dir "$data_dir" \
        --session-adapter "$provider" >>"$server_log" 2>&1 &
      pid=$!
      ;;
  esac

  local ready=0
  local waits=0
  while ((waits < 60)); do
    if curl -fsS "$base/health" >/dev/null 2>&1; then
      ready=1
      break
    fi
    if ! kill -0 "$pid" 2>/dev/null; then
      break
    fi
    sleep 0.5
    waits=$((waits + 1))
  done
  if [[ "$ready" != "1" ]]; then
    echo "pharos serve failed to start for $provider (see $server_log)" >&2
    tail -40 "$server_log" >&2 || true
    cleanup_server "$pid"
    return 1
  fi

  local status=0
  python3 - "$base" "$outdir" "$provider" "$prompt" "$TIMEOUT" "$DATE" <<'PY' || status=$?
import json, sys, time, threading, urllib.error, urllib.request, uuid

base, outdir, provider, prompt, timeout, date = sys.argv[1:7]
timeout = int(timeout)
KIND_ORDER = ["approval-request", "question-single", "question-multi", "question-free", "question-secret", "todo", "goal"]
kinds = set()
answered = []

API_TIMEOUT = int(__import__("os").environ.get("PHAROS_LIVE_API_TIMEOUT", "120"))

def api(method, path, body=None, to=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(base + path, data=data, method=method,
                                 headers={"content-type": "application/json"})
    with urllib.request.urlopen(req, timeout=to or API_TIMEOUT) as resp:
        raw = resp.read().decode()
    return json.loads(raw) if raw.strip() else {}

def question_kinds(question):
    out = set()
    if question.get("secret"):
        out.add("question-secret")
    options = question.get("options") or []
    if options:
        out.add("question-multi" if question.get("multiSelect") else "question-single")
    if question.get("allowFreeText") or not options:
        out.add("question-free")
    return out

def resolve_question(session_id, view):
    answers = []
    for question in view.get("questions", []):
        kinds.update(question_kinds(question))
        options = question.get("options") or []
        if question.get("multiSelect") and len(options) >= 2:
            selected = [options[0]["label"], options[1]["label"]]
        elif options:
            selected = [options[0]["label"]]
        else:
            selected = []
        text = None if options else "PHAROS_LIVE_TEST"
        entry = {"questionId": question["id"], "selected": selected}
        if text is not None:
            entry["text"] = text
        answers.append(entry)
    api("POST", "/api/v1/sessions/%s/questions/%s/resolve" % (session_id, view["requestId"]),
        {"outcome": "answered", "answers": answers, "clientRequestId": str(uuid.uuid4())})
    answered.append("question:" + view["requestId"])

def resolve_approval(session_id, view):
    choices = view.get("availableChoices") or []
    decision = "allowedOnce" if "allowedOnce" in choices else "rejected"
    api("POST", "/api/v1/sessions/%s/approval" % session_id,
        {"approvalId": view["approvalId"], "decision": decision})
    kinds.add("approval-request")
    answered.append("approval:" + view["approvalId"])

result = {"provider": provider, "date": date, "sessionId": None,
          "prompt": prompt, "kinds": [], "answered": [], "final": None,
          "error": None, "sawInteraction": False}
session_id = None
saw_interaction = False
history = []
try:
    session = api("POST", "/api/v1/sessions",
                  {"workspacePath": outdir + "/workspace", "mode": "safe"})
    session_id = session["sessionId"]
    result["sessionId"] = session_id
    # POST /messages waits for the full turn (up to the server's 180s wait).
    # A provider question arrives mid-turn, so we must poll and answer in
    # another thread; otherwise the driver deadlocks until the turn times out
    # and the Host withdraws the card (live E2E, 2026-11-12).
    send_state = {"done": False, "error": None, "turn": None}
    def do_send():
        try:
            send_state["turn"] = api(
                "POST",
                "/api/v1/sessions/%s/messages" % session_id,
                {"text": prompt, "requestId": str(uuid.uuid4())},
            )
        except Exception as error:
            send_state["error"] = "%s: %s" % (type(error).__name__, error)
        finally:
            send_state["done"] = True
    sender = threading.Thread(target=do_send, name="pharos-live-send", daemon=True)
    sender.start()

    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            interactions = api("GET", "/api/v1/sessions/%s/interactions" % session_id)
        except (urllib.error.HTTPError, TimeoutError, urllib.error.URLError) as error:
            print("interactions read failed: %s" % error, file=sys.stderr)
            time.sleep(2)
            continue
        progressed = False
        for view in interactions.get("questions") or []:
            if view.get("answerable", True):
                saw_interaction = True
                try:
                    resolve_question(session_id, view)
                    progressed = True
                except (urllib.error.HTTPError, TimeoutError, urllib.error.URLError) as error:
                    print("question resolve failed: %s" % error, file=sys.stderr)
        for view in interactions.get("approvals") or []:
            saw_interaction = True
            try:
                resolve_approval(session_id, view)
                progressed = True
            except (urllib.error.HTTPError, TimeoutError, urllib.error.URLError) as error:
                print("approval resolve failed: %s" % error, file=sys.stderr)
        try:
            history = api("GET", "/api/v1/sessions/%s/history" % session_id)
        except (urllib.error.HTTPError, TimeoutError, urllib.error.URLError):
            history = []
        try:
            progress = api("GET", "/api/v1/sessions/%s/progress" % session_id)
        except (urllib.error.HTTPError, TimeoutError, urllib.error.URLError):
            progress = {}
        if progress.get("todos"):
            kinds.add("todo")
        if progress.get("goal"):
            kinds.add("goal")
        if "PHAROS_LIVE_OK" in json.dumps(history):
            result["final"] = "answered-and-completed"
            break
        # Give the provider a moment to ask the next dialog or finish the answer.
        time.sleep(1 if progressed else 2)
    else:
        result["final"] = "timeout"
    sender.join(timeout=5)
    if send_state.get("error") and result["final"] != "answered-and-completed":
        result["error"] = send_state["error"]
        if result["final"] == "timeout":
            result["final"] = "error"
except Exception as error:
    result["final"] = "error"
    result["error"] = "%s: %s" % (type(error).__name__, error)
    print("driver error: %s" % result["error"], file=sys.stderr)

if not result["final"]:
    result["final"] = "timeout"
result["kinds"] = [kind for kind in KIND_ORDER if kind in kinds]
result["answered"] = answered
result["sawInteraction"] = saw_interaction
with open(outdir + "/evidence.json", "w", encoding="utf-8") as fh:
    json.dump(result, fh, indent=2)
    fh.write("\n")
print(json.dumps(result))
if result["final"] != "answered-and-completed":
    sys.exit(1)
PY

  cleanup_server "$pid"
  return "$status"
}

record_evidence() {
  local provider="$1" outdir="$2" cli_version="$3" kinds="$4"
  local evidence_path="$outdir/evidence.json"
  (
    cd "$RUST_DIR"
    PHAROS_LIVE_REGRESSION=1 \
    PHAROS_LIVE_UPDATE=1 \
    PHAROS_LIVE_PROVIDER="$provider" \
    PHAROS_LIVE_DATE="$DATE" \
    PHAROS_LIVE_CLI_VERSION="$cli_version" \
    PHAROS_LIVE_EVIDENCE="$evidence_path" \
    PHAROS_LIVE_KINDS="$kinds" \
      cargo test -p pharos-hitl --test provider_live_regression \
      live_regression_records_evidence_via_bless_path -- --exact --nocapture
  )
}

bless_capability_doc() {
  (
    cd "$RUST_DIR"
    PHAROS_BLESS_CAPABILITIES=1 cargo test -p pharos-hitl --test capabilities_doc
    cargo test -p pharos-hitl --test capabilities_doc
  )
}

for provider in $REQUESTED; do
  echo "--- $provider"
  cli="$(provider_cli "$provider")"
  installed_version=""
  if [[ -n "$cli" ]] && command -v "$cli" >/dev/null 2>&1; then
    installed_version="$(provider_version "$cli")"
  fi
  if [[ -z "$installed_version" ]]; then
    echo "    not installed (${cli:-n/a}) — skipped"
    continue
  fi
  echo "    CLI: $cli $installed_version"

  drift_note=""
  set +e
  drift_note="$(drift_status "$provider" "$installed_version" 2>/dev/null)"
  drift_rc=$?
  set -e
  if ((drift_rc == 2)); then
    echo "    !! CLI VERSION BUMP: $drift_note"
    if [[ "${PHAROS_LIVE_ALLOW_VERSION_BUMP:-0}" == "1" ]]; then
      echo "    accepted for this run (PHAROS_LIVE_ALLOW_VERSION_BUMP=1); evidence is NOT rewritten"
      bumped "$provider: $drift_note"
    else
      echo "    refusing to continue: capture/refresh the golden fixtures + rerun the E2E, then" >&2
      echo "    update docs/providers/live-evidence.json and re-bless CAPABILITIES.md (or set" >&2
      echo "    PHAROS_LIVE_ALLOW_VERSION_BUMP=1 for a known bump)." >&2
      fail "$provider: CLI version bump $drift_note"
      continue
    fi
  fi

  outdir="$SCRATCH_BASE/$DATE/$provider"
  rm -rf "$outdir"
  mkdir -p "$outdir"
  remember_evidence "$outdir"

  if [[ "$provider" == "cursor" ]]; then
    echo "    cursor argv has no request/reply channel — no dialog to induce (documented)"
    continue
  fi
  if [[ "$provider" == "agy" && "${PHAROS_LIVE_FORCE_AGY:-0}" != "1" ]]; then
    echo "    skipped: Individual quota exhausted (noted 2026-11-12; not a code bug). Re-run with PHAROS_LIVE_FORCE_AGY=1 when the quota resets."
    continue
  fi
  if [[ "$provider" == "codex" ]]; then
    if run_codex_approval_roundtrip "$outdir/codex-hitl-live.log"; then
      echo "    codex approval round-trip: OK"
    else
      # The human-proxy live test is a separate gate (needs codex-code-mode-host).
      # Do not skip the product path: induce dialogs through pharos serve anyway.
      echo "    codex_hitl_live: FAILED (see $outdir/codex-hitl-live.log); continuing with pharos serve" >&2
    fi
  fi

  prompt='Do ALL of the following with your native tools, then wait for my answers before finishing:
1) Ask a batch of user questions in one turn: (a) a single-choice question with options "alpha" and "beta"; (b) a multi-select question with options "red", "green", and "blue"; (c) a free-text question asking for a short dummy word, no options.
2) Request permission approval for the harmless command `printf PHAROS_LIVE_OK`.
3) Set a session goal whose objective is "live-e2e" and write a two-item todo list (for example "ask the questions" and "finish the reply").
4) After I answer and approve, reply with the exact text PHAROS_LIVE_OK and nothing else.
Do not ask for any real secrets.'
  if [[ "$provider" == "codex" ]]; then
    prompt='You must use the experimental request_user_input / item/tool/requestUserInput tool (do not just write a question in plain text) to ask me: (a) a single-choice question with options "alpha" and "beta"; (b) if the tool allows it, also a multi-select with "red","green","blue" and a free-text question. Wait for my answers. Also run the harmless command `printf PHAROS_LIVE_OK` so the on-request / read-only sandbox policy has to ask me for approval first. If you have a todo or goal tool, set a goal "live-e2e" and a two-item todo list. After I approve and answer, reply with the exact text PHAROS_LIVE_OK and nothing else. Do not ask for secrets.'
  fi
  if [[ "$provider" == "agy" ]]; then
    prompt='Request permission to run the harmless command `printf PHAROS_LIVE_OK` and, once allowed, reply with the exact text PHAROS_LIVE_OK. Do not ask a question (Antigravity question elicitation is gated off in Pharos).'
  fi
  if [[ "$provider" == "claude" ]]; then
    prompt='Use the AskUserQuestion tool to ask me a batch: a single-choice question with options "alpha" and "beta", a multi-select with "red","green","blue", and a free-text question. Wait for my answers, then reply with the exact text PHAROS_LIVE_OK and nothing else.'
  fi
  if [[ "$provider" == "cursor-acp" ]]; then
    prompt='Use your native request-permission / question tools if you have them: ask a single-choice question with options "alpha" and "beta", and request approval for a harmless command. After I answer, reply with the exact text PHAROS_LIVE_OK and nothing else.'
  fi

  echo "    inducing dialogs through pharos serve (port $PORT) ..."
  set +e
  drive_provider_via_pharos "$provider" "$PORT" "$outdir" "$prompt"
  drove=$?
  set -e
  if ((drove != 0)); then
    echo "    E2E FAILED (see $outdir/server.log / evidence.json)" >&2
    fail "$provider: live E2E failed"
    continue
  fi

  kinds="$(python3 - "$outdir/evidence.json" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as fh:
    evidence = json.load(fh)
print(",".join(evidence.get("kinds", [])))
PY
)"
  if [[ -z "$kinds" ]]; then
    echo "    no dialog kind was actually induced — not recording live evidence" >&2
    fail "$provider: no dialog answered"
    continue
  fi
  echo "    answered kinds: $kinds"
  if [[ "$UPDATE" == "1" ]]; then
    if record_evidence "$provider" "$outdir" "$installed_version" "$kinds"; then
      recorded "$provider ($kinds)"
    else
      fail "$provider: failed to record live evidence"
    fi
  else
    echo "    --no-update: evidence left in $outdir/evidence.json"
  fi
done

if [[ "$UPDATE" == "1" && -n "$RECORDED_TEXT" ]]; then
  echo
  echo "--- re-blessing generated CAPABILITIES.md"
  if ! bless_capability_doc; then
    fail "bless: capabilities doc regeneration failed"
  fi
fi

if [[ -n "$EVIDENCE_TEXT" && "$KEEP" != "1" ]]; then
  # Keep logs/evidence, drop the bulky per-provider server data dirs.
  while IFS= read -r dir; do
    [[ -n "$dir" ]] && rm -rf "$dir/data" "$dir/workspace"
  done <<EOF
$EVIDENCE_TEXT
EOF
fi

echo
echo "== summary =="
if [[ -n "$RECORDED_TEXT" ]]; then
  while IFS= read -r entry; do echo "recorded: $entry"; done <<EOF
$RECORDED_TEXT
EOF
fi
if [[ -n "$BUMPED_TEXT" ]]; then
  while IFS= read -r entry; do echo "version bump accepted: $entry"; done <<EOF
$BUMPED_TEXT
EOF
fi
if [[ -n "$EVIDENCE_TEXT" ]]; then
  echo "evidence kept under:"
  while IFS= read -r dir; do echo "  $dir"; done <<EOF
$EVIDENCE_TEXT
EOF
fi
if [[ -n "$FAILED_TEXT" ]]; then
  while IFS= read -r entry; do echo "FAILED: $entry"; done <<EOF
$FAILED_TEXT
EOF
  exit 1
fi
if [[ -n "$BUMPED_TEXT" ]]; then
  exit 3
fi
echo "all requested providers passed"
