# Pharos iOS — Status

Last updated: 2026-11-29

## Done

- [x] Plan / API requests / attribution docs
- [x] Scaffold `apps/ios/` + PharosAPI OpenAPI package
- [x] **DualDrawerShell** — DSH math, mirrored right drawer, pinned left on regular iPad; inactive underlay hidden
- [x] Left nav / main workspace / right detail / approvals banner
- [x] OpenAPI re-sync + `NodeTypedMapping` (no `not` sanitize)
- [x] MacBook Pro loop via `DEVELOPER_DIR` (`Scripts/env.sh`); Air retired
- [x] Build + test on iPhone 18 Pro & iPad Pro 13 (iOS 27.2)
- [x] **Native toolbar** — leading sidebar only; trailing actions in iOS 27 `ToolbarOverflowMenu` (see `hig-audit-ios27.md`)
- [x] HIG audit → `docs/ios/hig-audit-ios27.md`; high/medium fixes (a11y labels, 44pt targets, Dynamic Type send, UITest `performAccessibilityAudit`)
- [x] Real simctl screenshots light + dark → `docs/ios/assets/`
- [x] **ChatGPT-clean left drawer** — icon+text; selected row = subtle `quaternarySystemFill` only (no shadow/card); non-selected clear; bold headers; thin dividers; plain right/approvals lists
- [x] **Three conversation styles** — Super Agent ChatGPT-style (grey user bubble; agent full-width markdown, floating composer); Channel **and Session** Slack iOS (square avatar, `#title ▾`, Message #name composer); Session renders dsh stream parts as Slack attachment cards (`session-stream-protocol.md`); refs in `.tmp/reference/ui/`

## In progress

- [ ] Wire live Node/Server clients into AppModel
- [ ] Keychain-backed auth
- [ ] Kanban / Files right-panel content beyond placeholders
- [ ] String Catalog migration (`.xcstrings`)
- [ ] Pin right column on wide iPad when useful

## Blocked

| Need | Why | Priority |
| --- | --- | --- |
| Confirm live local Server/Node base URL | DemoData until then | P1 |
| Super Agent compact in OpenAPI export | UI stub remains | P2 |

## MacBook Pro notes

- Export `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer` (never `sudo xcode-select`).
- Local XcodeGen: `apps/ios/Scripts/ensure-xcodegen.sh`.
- Screenshots: `Scripts/screenshot-sim.sh` (light + dark).
