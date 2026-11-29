#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$ROOT/tools/xcodegen/bin/xcodegen"
if [[ -x "$BIN" ]]; then
  "$BIN" version
  exit 0
fi
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
curl -sL -o "$TMP/xcodegen.zip" https://github.com/yonaskolb/XcodeGen/releases/download/2.49.0/xcodegen.zip
unzip -q "$TMP/xcodegen.zip" -d "$TMP"
rm -rf "$ROOT/tools/xcodegen"
mkdir -p "$ROOT/tools"
mv "$TMP/xcodegen" "$ROOT/tools/xcodegen"
"$BIN" version
