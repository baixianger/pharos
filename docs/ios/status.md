# Pharos iOS — Status

Last updated: 2026-11-29

## Done

- [x] Plan / API requests / attribution docs
- [x] Scaffold `apps/ios/` + PharosAPI OpenAPI package
- [x] `swift build` + `PharosAPISmoke` on this Mac (CLT)
- [x] **DualDrawerShell** — DSH `SessionListView` math, mirrored right drawer, size-class pin for left on regular iPad; replaced root TabView
- [x] Left nav: Sessions / Channels / Machines + channel sub-nav; main workspace; right detail panel; approvals banner
- [x] Re-synced OpenAPI after Node P0 typed schemas; **removed `not` sanitize** (specs now clean; sync fails if `not` returns)
- [x] `NodeTypedMapping` bridges generated Node types → UI models (sessions / hosts / approvals / context %)
- [x] Air **generic/platform=iOS** build (prior + re-verify this round)

## In progress

- [ ] Wire live Node/Server clients into AppModel (mapping ready; still DemoData until host declared)
- [ ] Keychain-backed auth
- [ ] Kanban / Files right-panel content beyond placeholders
- [ ] Pin right column on wide iPad when useful

## Blocked

| Need | Why | Priority |
| --- | --- | --- |
| **Human: Air CoreSimulator update** | Simulator still blocked (`1174.9.2` < Xcode `1174.21.0`); no `simctl` / screenshots — do not work around | P0 human |
| Confirm live local Server/Node base URL | Live testing policy; DemoData until then | P1 |
| Super Agent compact in OpenAPI export | UI stub remains | P2 |

## MacBook Air notes

- XcodeGen under `~/personal/pharos-ios-build/tools/xcodegen`
- Plugin fingerprint skip enabled for non-interactive OpenAPIGenerator
- **Do not** chase simulator workarounds; wait for human CoreSimulator fix
- Build path: `apps/ios/Scripts/build-on-air.sh` (generic iOS)

## Need from other Cursor

P0 OpenAPI items marked done in `api-requests.md`. Remaining: optional Node channel message typing (P1), Super Agent status/compact export (P2), declare a live loopback host when ready.
