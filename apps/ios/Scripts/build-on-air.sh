#!/usr/bin/env bash
# Rsync this tree to mac-air and run xcodegen + xcodebuild.
# Never touches ~/personal/pharos on the Air.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REMOTE_BASE="personal/pharos-ios-build"
REMOTE_DIR="${REMOTE_BASE}/ios"
DEST="${1:-generic}"

rsync -a --delete \
  --exclude .build \
  --exclude DerivedData \
  --exclude '*.xcodeproj' \
  --exclude .swiftpm \
  "$ROOT/" "mac-air:${REMOTE_DIR}/"

# Ensure a local xcodegen exists on the Air (system brew may be absent).
ssh mac-air "test -x ${REMOTE_BASE}/tools/xcodegen/bin/xcodegen || echo 'missing xcodegen; install under ${REMOTE_BASE}/tools/xcodegen'"

# SPM build plugins need fingerprint skip for non-interactive CI-like builds.
ssh mac-air 'defaults write com.apple.dt.Xcode IDESkipPackagePluginFingerprintValidatation -bool YES; defaults write com.apple.dt.Xcode IDESkipPackagePluginFingerprintValidation -bool YES'

if [[ "$DEST" == "generic" ]]; then
  # Prefer generic iOS when CoreSimulator on Air is out of date / unauthorized.
  ssh mac-air "cd ${REMOTE_DIR} && ../tools/xcodegen/bin/xcodegen generate && xcodebuild -scheme PharosIOS -destination 'generic/platform=iOS' -derivedDataPath ../DerivedData CODE_SIGNING_ALLOWED=NO build"
else
  ssh mac-air "cd ${REMOTE_DIR} && ../tools/xcodegen/bin/xcodegen generate && xcrun simctl list devices available | sed -n '1,80p' && xcodebuild -scheme PharosIOS -destination 'platform=iOS Simulator,name=${DEST}' -derivedDataPath ../DerivedData build test"
fi
