#!/usr/bin/env bash
# Deprecated: all iOS work runs on this MacBook Pro now.
# Use Scripts/build-local.sh instead.
set -euo pipefail
echo "Air builds are retired. Use: apps/ios/Scripts/build-local.sh" >&2
exec "$(cd "$(dirname "$0")" && pwd)/build-local.sh" "$@"
