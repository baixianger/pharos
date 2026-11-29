#!/usr/bin/env bash
# Build (and optionally test) PharosIOS on this MacBook Pro using full Xcode.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=/dev/null
source "$ROOT/Scripts/env.sh"
"$ROOT/Scripts/ensure-xcodegen.sh"
"$ROOT/Scripts/sync-openapi.sh"

DESTINATION="${1:-platform=iOS Simulator,name=iPhone 18 Pro,OS=27.2}"
ACTION="${2:-build}"

# Non-interactive SPM build-plugin trust (OpenAPIGenerator).
defaults write com.apple.dt.Xcode IDESkipPackagePluginFingerprintValidatation -bool YES
defaults write com.apple.dt.Xcode IDESkipPackagePluginFingerprintValidation -bool YES

cd "$ROOT"
xcodegen generate
xcodebuild \
  -scheme PharosIOS \
  -destination "$DESTINATION" \
  -derivedDataPath "$ROOT/DerivedData" \
  CODE_SIGNING_ALLOWED=NO \
  "$ACTION"
