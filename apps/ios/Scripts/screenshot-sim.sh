#!/usr/bin/env bash
# Boot a simulator, launch PharosIOS with demo/drawer flags, capture real screenshots
# in both light and dark appearances (shell + three conversation styles).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=/dev/null
source "$ROOT/Scripts/env.sh"

DEVICE_NAME="${1:?device name e.g. iPhone 18 Pro}"
OUT_PREFIX="${2:?output prefix under docs/ios/assets}"
ASSETS="$(cd "$ROOT/../.." && pwd)/docs/ios/assets"
mkdir -p "$ASSETS"

xcrun simctl list devices available -j > /tmp/pharos-sims.json
UDID=$(python3 - "$DEVICE_NAME" <<'PY'
import json,sys
want=sys.argv[1]
data=json.load(open("/tmp/pharos-sims.json"))
for runtime, devices in data.get("devices", {}).items():
    if "iOS-27-2" not in runtime or "iPhone19" in runtime:
        continue
    for d in devices:
        if d.get("name")==want and d.get("isAvailable"):
            print(d["udid"])
            raise SystemExit
for runtime, devices in data.get("devices", {}).items():
    for d in devices:
        if d.get("name")==want and d.get("isAvailable"):
            print(d["udid"])
            raise SystemExit
raise SystemExit(f"no available simulator named {want!r}")
PY
)

echo "Using $DEVICE_NAME ($UDID)"
xcrun simctl boot "$UDID" 2>/dev/null || true
xcrun simctl bootstatus "$UDID" -b

APP="$ROOT/DerivedData/Build/Products/Debug-iphonesimulator/PharosIOS.app"
if [[ ! -d "$APP" ]]; then
  echo "error: missing $APP — build for simulator first" >&2
  exit 1
fi

xcrun simctl uninstall "$UDID" me.pai.pharos.ios 2>/dev/null || true
xcrun simctl install "$UDID" "$APP"

launch_and_shot() {
  local appearance="$1"
  local shot="$2"
  shift 2
  xcrun simctl ui "$UDID" appearance "$appearance"
  xcrun simctl terminate "$UDID" me.pai.pharos.ios 2>/dev/null || true
  xcrun simctl launch "$UDID" me.pai.pharos.ios "$@"
  sleep 6
  xcrun simctl io "$UDID" screenshot "$ASSETS/$shot"
}

for appearance in light dark; do
  # Shell / drawers
  launch_and_shot "$appearance" "${OUT_PREFIX}-main-${appearance}.png" -PharosDemoSignedIn -PharosSectionChannels
  launch_and_shot "$appearance" "${OUT_PREFIX}-left-drawer-${appearance}.png" -PharosDemoSignedIn -PharosOpenLeftDrawer
  launch_and_shot "$appearance" "${OUT_PREFIX}-right-drawer-${appearance}.png" -PharosDemoSignedIn -PharosOpenRightDrawer
  # Three conversation styles
  launch_and_shot "$appearance" "${OUT_PREFIX}-channel-${appearance}.png" -PharosDemoSignedIn -PharosSectionChannels
  launch_and_shot "$appearance" "${OUT_PREFIX}-super-agent-${appearance}.png" -PharosDemoSignedIn -PharosSectionChannels -PharosOpenRightDrawer
  launch_and_shot "$appearance" "${OUT_PREFIX}-session-${appearance}.png" -PharosDemoSignedIn -PharosSectionSessions
done

xcrun simctl ui "$UDID" appearance light

echo "Wrote screenshots under $ASSETS (${OUT_PREFIX}-*-{light,dark}.png)"
ls -la "$ASSETS/${OUT_PREFIX}"*.png
file "$ASSETS/${OUT_PREFIX}"*.png
