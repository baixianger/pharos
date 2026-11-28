# Pharos iOS — Status

Last updated: 2026-11-28

## Done

- [x] Read AGENTS.md vendor/source-first rule, GLOSSARY, ADRs 0017/0019/0021, CLIENT-API, OpenAPI summaries, legacy `ios/PharosMobile`, `Sources/PharosClientKit`, DSH reference at `.tmp/reference/dsh-ios/`
- [x] Checked apple/swift-openapi-generator **1.14.4** docs (`namingStrategy: idiomatic`, types+client)
- [x] Wrote `docs/ios/plan.md`
- [x] Wrote `docs/ios/api-requests.md` (typed-schema gaps for other Cursor)
- [x] Wrote `docs/ios/ATTRIBUTION.md` (DSH MIT notice)
- [x] Scaffolded `apps/ios/` — XcodeGen `project.yml`, App shell (sign-in, channels, threads, sessions+context ring, approvals, super agent stub), en + zh-Hans strings
- [x] `Packages/PharosAPI` with generated Server+Node clients, Streaming stub, DemoData + tests
- [x] `Scripts/sync-openapi.sh` (+ `not`-schema sanitize workaround)
- [x] `swift build` on PharosAPI (this Mac, CLT only) — **pass**
- [x] `swift run PharosAPISmoke` — CLT substitute for XCTest (XCTest needs full Xcode / Air)

## In progress

- [ ] **Dual-drawer shell** per owner revision (replace TabView + drop bottom sheets): left nav drawer + right detail drawer (symmetric rounded cards); main chat/work; adaptive pin on iPad; approvals banner — see `plan.md` § Navigation
- [ ] Keychain-backed live auth wiring (still DemoData sign-in)
- [ ] Simulator run + real screenshots (blocked on Air CoreSimulator)

## Blocked / waiting on other Cursor

| Need | Why | Priority |
| --- | --- | --- |
| Remove / avoid JSON Schema `not` on path/header params in Server OpenAPI | Breaks swift-openapi-generator without sanitize | **P0** |
| Typed response schemas for Node ops used by v1 (sessions list, approvals, …) | Spec has ~16/151 typed; cannot invent DTOs | **P0** |
| Confirm live local Server/Node base URL + that it is OK to hit from this client | Live testing policy; until then DemoData only | P1 |
| Super Agent `status` + `compact` routes (ADR-0021 sketch) | Compact button is UI stub until these exist | P2 |

## MacBook Air notes (2026-11-28)

- Installed XcodeGen **2.49.0** under `~/personal/pharos-ios-build/tools/xcodegen` (no Homebrew on Air).
- Set `IDESkipPackagePluginFingerprintValidation` so OpenAPIGenerator plugin validates non-interactively.
- **`xcodebuild … generic/platform=iOS CODE_SIGNING_ALLOWED=NO build` → SUCCEEDED** (App + generated clients compile).
- Simulator blocked: CoreSimulator **1174.9.2** older than Xcode build **1174.21.0**; install requires interactive authorization. No screenshots until that is fixed on the Air.

## Need from other Cursor

See `docs/ios/api-requests.md` for concrete endpoint/schema requests.

## Need from human (Air)

Update CoreSimulator / accept Xcode additional components so `simctl` works (for tests + screenshots).
