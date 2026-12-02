#!/usr/bin/env bash
# Run critical ignored Node/Server joint tests with binaries from this checkout.
set -euo pipefail
: "${RUNNER_TEMP:?RUNNER_TEMP is required}"
: "${CARGO_TARGET_DIR:?CARGO_TARGET_DIR is required}"
[[ "$RUNNER_TEMP" = /* && "$CARGO_TARGET_DIR" = /* ]] || { echo 'absolute RUNNER_TEMP and CARGO_TARGET_DIR required' >&2; exit 1; }
root=$(git rev-parse --show-toplevel)
cd "$root"
umask 077
evidence=$(mktemp -d "$RUNNER_TEMP/backend-joint.XXXXXXXX")
chmod 700 "$evidence"
echo "Backend joint gate evidence: $evidence"

# Hash the contents and names of tracked and nonignored untracked source inputs.
source_digest() {
  git ls-files -z --cached --others --exclude-standard | python3 -c '
import hashlib, os, sys
h=hashlib.sha256()
for p in sorted(set(sys.stdin.buffer.read().split(b"\0")) - {b""}):
    if not os.path.lexists(p):
        data=b"<deleted>"
    elif os.path.islink(p):
        data=b"<symlink>"+os.readlink(p)
    elif os.path.isfile(p):
        with open(p,"rb") as f: data=f.read()
    else: continue
    h.update(len(p).to_bytes(8,"big")); h.update(p)
    h.update(len(data).to_bytes(8,"big")); h.update(data)
print(h.hexdigest())'
}
source_before=$(source_digest)
git rev-parse HEAD > "$evidence/commit.txt"
printf '%s\n' "$source_before" > "$evidence/source-sha256.txt"
rustc --version > "$evidence/rustc.txt"
cargo --version > "$evidence/cargo.txt"

cd "$root/rust"
cargo build --locked -p pharos-cli --no-default-features --bin pharos -j 1 --message-format=json > "$evidence/cli-build.jsonl" 2> "$evidence/cli-build.log"
cargo test --locked -p pharos-server-host --features worker --test node_worker_loopback --test node_ws_commands --no-run -j 1 --message-format=json > "$evidence/tests-build.jsonl" 2> "$evidence/tests-build.log"
artifact() {
  python3 - "$1" "$2" "$3" <<'PYCODE'
import json, os, sys
path, target, profile = sys.argv[1:]
found=[]
with open(path) as f:
    for line in f:
        v=json.loads(line)
        if (v.get('reason') == 'compiler-artifact' and v.get('target',{}).get('name') == target
            and v.get('profile',{}).get('test') is (profile == 'test') and v.get('executable')):
            found.append(v['executable'])
if len(found) != 1 or not os.path.isabs(found[0]) or not os.path.isfile(found[0]) or not os.access(found[0], os.X_OK):
    sys.exit('missing or ambiguous executable artifact: '+target+' '+profile)
print(found[0])
PYCODE
}
cli=$(artifact "$evidence/cli-build.jsonl" pharos bin)
host=$(artifact "$evidence/tests-build.jsonl" pharos-server-host bin)
worker_test=$(artifact "$evidence/tests-build.jsonl" node_worker_loopback test)
ws_test=$(artifact "$evidence/tests-build.jsonl" node_ws_commands test)
python3 - "$cli" "$host" "$worker_test" "$ws_test" > "$evidence/binaries.json" <<'PYCODE'
import hashlib, json, sys
out={}
for name,path in zip(('cli','serverHost','workerTest','wsTest'),sys.argv[1:]):
    with open(path,'rb') as f: digest=hashlib.sha256(f.read()).hexdigest()
    out[name]={'path':path,'sha256':digest}
print(json.dumps(out,indent=2))
PYCODE
mkdir -m 700 "$evidence/ws-private"
run_case() {
  local target=$1 case_name=$2 harness=$3
  local -a fixture_env=("PHAROS_NODE_WORKER_BINARY=$cli" "PHAROS_WS_COMMAND_CLIENT_BINARY=$cli" "PHAROS_WS_COMMAND_SERVER_BINARY=$host" "PHAROS_WS_COMMAND_EVIDENCE_PARENT=$evidence/ws-private")
  printf '%s %s --ignored --exact\n' "$harness" "$case_name" > "$evidence/$target-command.txt"
  env "${fixture_env[@]}" "$harness" "$case_name" --ignored --exact --list > "$evidence/$target-list.log" 2>&1
  python3 - "$evidence/$target-list.log" "$case_name" <<'PY'
import sys
lines=open(sys.argv[1]).read().splitlines()
expected=sys.argv[2]+': test'
if sum(line == expected for line in lines) != 1 or sum(line.endswith(': test') for line in lines) != 1:
    sys.exit('required ignored case missing or ambiguous in native discovery')
PY
  env "${fixture_env[@]}" "$harness" "$case_name" --ignored --exact > "$evidence/$target-run.log" 2>&1
  python3 - "$evidence/$target-run.log" "$case_name" <<'PY'
import re,sys
text=open(sys.argv[1]).read()
if len(re.findall(r'^test '+re.escape(sys.argv[2])+r' \.\.\. ok$',text,re.M)) != 1 or not re.search(r'^test result: ok\. 1 passed; 0 failed; 0 ignored;',text,re.M):
    sys.exit('required case did not report exactly one passed and zero failed/ignored')
PY
}
run_case node_worker_loopback worker_executes_real_hosted_command_once "$worker_test"
run_case node_ws_commands websocket_commands_on_throwaway_serve_host "$ws_test"
cd "$root"
[[ "$(source_digest)" = "$source_before" ]] || { echo 'source changed during gate' >&2; exit 1; }
python3 - "$evidence/binaries.json" <<'PY'
import hashlib,json,sys
for name,item in json.load(open(sys.argv[1])).items():
    with open(item['path'],'rb') as f: actual=hashlib.sha256(f.read()).hexdigest()
    if actual != item['sha256']: sys.exit(name+' binary changed during gate')
PY
printf 'PASS\n' > "$evidence/result.txt"
