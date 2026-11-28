#!/usr/bin/env bash
# Rsync this tree to mac-air and run xcodegen + xcodebuild.
# Never touches ~/personal/pharos on the Air.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REMOTE_DIR="personal/pharos-ios-build/ios"
DEST="${1:-iPhone 16}"

rsync -a --delete \
  --exclude .build \
  --exclude DerivedData \
  --exclude '*.xcodeproj' \
  --exclude .swiftpm \
  "$ROOT/" "mac-air:${REMOTE_DIR}/"

ssh mac-air "cd ${REMOTE_DIR} && xcodegen generate && xcrun simctl list devices available | sed -n '1,80p' && xcodebuild -scheme PharosIOS -destination 'platform=iOS Simulator,name=${DEST}' build test"
