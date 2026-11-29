# Pharos iOS — Status

Last updated: 2026-11-29

## Done

- [x] Plan / API requests / attribution docs
- [x] Scaffold `apps/ios/` + PharosAPI OpenAPI package
- [x] **DualDrawerShell** — DSH `SessionListView` math, mirrored right drawer, size-class pin for left on regular iPad; inactive underlay hidden so sides don’t flash through; iPad pinned-left still overlays right
- [x] Left nav: Sessions / Channels / Machines + channel sub-nav; main workspace; right detail panel; approvals banner
- [x] Re-synced OpenAPI after Node P0 typed schemas; **removed `not` sanitize** (specs now clean; sync fails if `not` returns)
- [x] `NodeTypedMapping` bridges generated Node types → UI models (sessions / hosts / approvals / context %)
- [x] **MacBook Pro** local loop: `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer` (do **not** `sudo xcode-select`); XcodeGen under `apps/ios/tools/xcodegen`; `Scripts/build-local.sh` + `Scripts/screenshot-sim.sh`
- [x] `xcodebuild build` + `test` on **iPhone 18 Pro (iOS 27.2)** and **iPad Pro 13-inch (M5) (iOS 27.2)**
- [x] Real simulator screenshots (`xcrun simctl io … screenshot`) → `docs/ios/assets/` (`iphone18pro-*.png`, `ipadpro13-*.png`)

## In progress

- [ ] Wire live Node/Server clients into AppModel (mapping ready; still DemoData until host declared)
- [ ] Keychain-backed auth
- [ ] Kanban / Files right-panel content beyond placeholders
- [ ] Pin right column on wide iPad when useful

## Blocked

| Need | Why | Priority |
| --- | --- | --- |
| Confirm live local Server/Node base URL | Live testing policy; DemoData until then | P1 |
| Super Agent compact in OpenAPI export | UI stub remains | P2 |

## MacBook Pro notes

- Full **Xcode 27.2** + iOS 27.x simulators on this machine; default `xcode-select` may still point at CommandLineTools — always export `DEVELOPER_DIR` (see `apps/ios/Scripts/env.sh`). Never `sudo xcode-select` for this workflow.
- Local XcodeGen: `apps/ios/Scripts/ensure-xcodegen.sh` → `apps/ios/tools/xcodegen` (no sudo).
- Plugin fingerprint skip enabled for non-interactive OpenAPIGenerator.
- **Air is retired for iOS** — do all iOS build/test/screenshot work here.

## Need from other Cursor

P0 OpenAPI items marked done in `api-requests.md`. Remaining: optional Node channel message typing (P1), Super Agent status/compact export (P2), declare a live loopback host when ready.
