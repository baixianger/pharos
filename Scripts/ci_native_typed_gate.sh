#!/usr/bin/env bash
# Candidate only: run from repository root on a dedicated CI runner.
set -euo pipefail
umask 077
: "${RUNNER_TEMP:?}"
root=$PWD
private=$(mktemp -d "$RUNNER_TEMP/native-typed.XXXXXXXX")
chmod 700 "$private"
test -x /usr/bin/sqlite3
mkdir -m 700 "$private/evidence"
cd rust
source_pin() {
  python3 - "$root/rust" <<'PY'
import hashlib, os, pathlib, sys
root = pathlib.Path(sys.argv[1])
paths = []
for base, dirs, files in os.walk(root):
    dirs[:] = sorted(d for d in dirs if d not in ('target', '.git', 'internal'))
    for name in files:
        if name.endswith(('.rs', '.sql')) or name in ('Cargo.toml', 'Cargo.lock'):
            paths.append(pathlib.Path(base) / name)
for path in sorted(paths):
    print(hashlib.sha256(path.read_bytes()).hexdigest(), path.relative_to(root))
PY
}
source_pin > "$private/source-before-build.txt"
cargo build --locked -p pharos-http --example node_structured_bridge_fixture -j 1 --message-format=json > "$private/node-build.jsonl"
cargo build --locked -p pharos-cli --bin pharos --no-default-features -j 1 --message-format=json > "$private/cli-build.jsonl"
cargo test --locked -p pharos-server-http --features server-identity --test native_human -j 1 --no-run --message-format=json > "$private/test-build.jsonl"
source_pin > "$private/source-after-build.txt"
cmp "$private/source-before-build.txt" "$private/source-after-build.txt"
artifact() {
  python3 - "$1" "$2" "$3" <<'PY'
import json, sys
path, name, kind = sys.argv[1:]
matches = []
for line in open(path):
    item = json.loads(line)
    target = item.get('target', {})
    if item.get('reason') == 'compiler-artifact' and target.get('name') == name and kind in target.get('kind', []) and item.get('executable'):
        matches.append(item['executable'])
if len(matches) != 1:
    raise SystemExit(f'expected one executable for {name}, got {len(matches)}')
print(matches[0])
PY
}
export PHAROS_TEST_STRUCTURED_NODE_EXAMPLE="$(artifact "$private/node-build.jsonl" node_structured_bridge_fixture example)"
export PHAROS_TEST_STRUCTURED_CLI="$(artifact "$private/cli-build.jsonl" pharos bin)"
test_bin=$(artifact "$private/test-build.jsonl" native_human test)
export PHAROS_TEST_STRUCTURED_SOURCE_ROOT="$root"
export PHAROS_TEST_STRUCTURED_EVIDENCE_PARENT="$private/evidence"
for f in "$PHAROS_TEST_STRUCTURED_NODE_EXAMPLE" "$PHAROS_TEST_STRUCTURED_CLI" "$test_bin"; do test -x "$f"; done
binary_pin() {
  python3 - "$PHAROS_TEST_STRUCTURED_NODE_EXAMPLE" "$PHAROS_TEST_STRUCTURED_CLI" "$test_bin" <<'PY'
import hashlib, pathlib, sys
for path in map(pathlib.Path, sys.argv[1:]):
    print(hashlib.sha256(path.read_bytes()).hexdigest(), path)
PY
}
binary_pin > "$private/binaries-before.txt"
name=native_structured_durable_typed_node_extended
"$test_bin" --ignored --list --exact "$name" > "$private/discovery.txt"
test "$(grep -Fxc "$name: test" "$private/discovery.txt")" = 1
"$test_bin" --ignored --exact "$name" --nocapture 2>&1 | tee "$private/actual.log"
grep -Fx 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in' "$private/actual.log" >/dev/null 2>&1 || \
  grep -E '^test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; [0-9]+ filtered out; finished in ' "$private/actual.log"
binary_pin > "$private/binaries-after.txt"
cmp "$private/binaries-before.txt" "$private/binaries-after.txt"
source_pin > "$private/source-after-test.txt"
cmp "$private/source-before-build.txt" "$private/source-after-test.txt"
printf 'Private typed-gate evidence: %s\n' "$private"
