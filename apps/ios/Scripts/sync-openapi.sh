#!/usr/bin/env bash
# Copy committed OpenAPI specs into the PharosAPI package inputs.
# Never hand-edit the destination files; re-run this after contracts change.
#
# Also applies a minimal Swift OpenAPI Generator compatibility sanitize:
# strip `not` keywords that cause the generator to drop path/header params
# (then emit Client code that still references them). See docs/ios/api-requests.md.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
PKG="$ROOT/apps/ios/Packages/PharosAPI/Sources"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"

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

def strip_not(node):
    """Remove OpenAPI `not` keywords that swift-openapi-generator mishandles."""
    if isinstance(node, dict):
        node.pop("not", None)
        for value in list(node.values()):
            strip_not(value)
    elif isinstance(node, list):
        for item in node:
            strip_not(item)

def sync(src: str, dst: str) -> None:
    data = json.loads(Path(src).read_text())
    strip_not(data)
    # Ensure a server URL exists so Client init examples compile cleanly.
    if not data.get("servers"):
        data["servers"] = [{"url": "/"}]
    Path(dst).write_text(json.dumps(data, indent=2) + "\n")
    print(f"synced+sanitized: {src} -> {dst}")

sync(sys.argv[1], sys.argv[2])
sync(sys.argv[3], sys.argv[4])
PY
