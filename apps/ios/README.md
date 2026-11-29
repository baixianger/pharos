# Pharos iOS

New SwiftUI client for Pharos Server + Node. Generated OpenAPI client lives in `Packages/PharosAPI`. UI patterns follow the DSH iOS reference (see `docs/ios/ATTRIBUTION.md`).

## Scope

- Write here and under `docs/ios/` only.
- Legacy mesh app `ios/PharosMobile` was removed 2026-11-29; do not reintroduce it.
- Do not hand-edit generated OpenAPI types; sync specs then rebuild.

## Sync OpenAPI

```bash
./Scripts/sync-openapi.sh
```

Copies `contracts/openapi/server.json` and `current.json` into the package targets.

## Build (this Mac — no Xcode)

```bash
./Scripts/sync-openapi.sh
cd Packages/PharosAPI
swift build
swift run PharosAPISmoke
# swift test  # needs full Xcode (MacBook Air)
```

## Build (MacBook Air — Xcode)

```bash
rsync -a --delete --exclude .build --exclude DerivedData \
  ./ mac-air:personal/pharos-ios-build/ios/
ssh mac-air 'cd personal/pharos-ios-build/ios && xcodegen generate && \
  xcodebuild -scheme PharosIOS \
    -destination "platform=iOS Simulator,name=iPhone 16" build test'
```

Never use `~/personal/pharos` on the Air.

## Docs

- `docs/ios/plan.md` — architecture and screen map
- `docs/ios/status.md` — progress / blockers
- `docs/ios/api-requests.md` — typed-schema asks for the other Cursor
