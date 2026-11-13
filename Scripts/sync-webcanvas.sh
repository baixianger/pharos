#!/usr/bin/env bash
# Sync the single source of truth `webui/` into the packaged Swift resource copy
# `Sources/Pharos/Resources/WebCanvas/`. The two trees must stay byte-identical
# (rust/crates/pharos-web/tests/asset_sync.rs); WebCanvas is a sync target only —
# never edit it directly.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SRC="$ROOT/webui"
DST="$ROOT/Sources/Pharos/Resources/WebCanvas"

mkdir -p "$DST"
if command -v rsync >/dev/null 2>&1; then
  rsync -a --delete "$SRC/" "$DST/"
else
  # Portable fallback for hosts without rsync: wipe the target then copy.
  find "$DST" -mindepth 1 -maxdepth 1 -exec rm -rf {} +
  cp -R "$SRC/." "$DST/"
fi

if ! diff -r "$SRC" "$DST" >/dev/null; then
  echo "sync-webcanvas: webui/ and WebCanvas/ differ after sync" >&2
  diff -rq "$SRC" "$DST" >&2 || true
  exit 1
fi

echo "sync-webcanvas: webui/ -> Sources/Pharos/Resources/WebCanvas/ (byte-identical)"
