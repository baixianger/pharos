#!/usr/bin/env bash
# Regenerate committed OpenAPI snapshots from Rust builders (source of truth).
# Usage:
#   Scripts/export_openapi.sh           # write contracts/openapi/*.json
#   Scripts/export_openapi.sh --check   # exit 1 if committed files differ
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT/rust"

OUT="$ROOT/contracts/openapi"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

write_doc() {
  local profile="$1"
  local dest="$2"
  cargo run --locked -p pharos-api --example export_openapi -q -- "$profile" \
    | python3 -c 'import json,sys; print(json.dumps(json.load(sys.stdin), indent=2, sort_keys=True, ensure_ascii=False)+"\n", end="")' \
    >"$dest"
}

write_doc bare "$TMP/current.json"
write_doc protected "$TMP/protected.json"
write_doc server "$TMP/server.json"

# Also publish stable names used by docs / future generators.
cp "$TMP/current.json" "$TMP/node.json"
cp "$TMP/protected.json" "$TMP/node-protected.json"

if [[ "${1:-}" == "--check" ]]; then
  failed=0
  for name in current.json protected.json server.json; do
    if ! diff -u "$OUT/$name" "$TMP/$name" >/dev/null; then
      echo "OpenAPI drift: $OUT/$name differs from rust/crates/pharos-api exporters." >&2
      failed=1
    fi
  done
  if [[ "$failed" -ne 0 ]]; then
    echo "Run: Scripts/export_openapi.sh && git add contracts/openapi && commit." >&2
    exit 1
  fi
  echo "OpenAPI snapshots match exporters."
  exit 0
fi

mkdir -p "$OUT"
cp "$TMP/current.json" "$OUT/current.json"
cp "$TMP/protected.json" "$OUT/protected.json"
cp "$TMP/server.json" "$OUT/server.json"
# Convenience aliases (not required by CI equality yet; keep in sync when present).
cp "$TMP/node.json" "$OUT/node.json"
cp "$TMP/node-protected.json" "$OUT/node-protected.json"
echo "Wrote $OUT/{current,protected,server,node,node-protected}.json"
