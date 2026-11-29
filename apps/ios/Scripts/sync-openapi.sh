#!/usr/bin/env bash
# Copy committed OpenAPI specs into the PharosAPI package inputs.
# Never hand-edit the destination files; re-run this after contracts change.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
PKG="$ROOT/apps/ios/Packages/PharosAPI/Sources"

SERVER_SRC="$ROOT/contracts/openapi/server.json"
NODE_SRC="$ROOT/contracts/openapi/current.json"
SERVER_DST="$PKG/PharosServerAPI/openapi.json"
NODE_DST="$PKG/PharosNodeAPI/openapi.json"

if [[ ! -f "$SERVER_SRC" ]]; then
  echo "error: missing $SERVER_SRC" >&2
  exit 1
fi
if [[ ! -f "$NODE_SRC" ]]; then
  echo "error: missing $NODE_SRC" >&2
  exit 1
fi

mkdir -p "$(dirname "$SERVER_DST")" "$(dirname "$NODE_DST")"

python3 - "$SERVER_SRC" "$SERVER_DST" "$NODE_SRC" "$NODE_DST" <<'PY'
import json
import sys
from pathlib import Path

def count_not(node) -> int:
    if isinstance(node, dict):
        n = 1 if "not" in node else 0
        return n + sum(count_not(v) for v in node.values())
    if isinstance(node, list):
        return sum(count_not(v) for v in node)
    return 0

def sync(src: str, dst: str) -> None:
    data = json.loads(Path(src).read_text())
    not_count = count_not(data)
    if not_count:
        raise SystemExit(
            f"error: {src} still contains {not_count} JSON Schema `not` node(s); "
            "swift-openapi-generator cannot consume these. Ask the OpenAPI exporter to remove them."
        )
    # Ensure a server URL exists so Client init examples compile cleanly.
    if not data.get("servers"):
        data["servers"] = [{"url": "/"}]
    Path(dst).write_text(json.dumps(data, indent=2) + "\n")
    print(f"synced: {src} -> {dst}")

sync(sys.argv[1], sys.argv[2])
sync(sys.argv[3], sys.argv[4])
PY
