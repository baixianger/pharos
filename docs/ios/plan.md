# Pharos iOS Client — Plan

**Owner:** second Cursor on this repo (write scope: `apps/ios/`, `docs/ios/` only).  
**Reference UI:** Pocket Dolphin · DSH iOS at `.tmp/reference/dsh-ios/` (branch `codex/recovered-ios-design` @ `60d2360`, MIT © 2026 ImPai). Re-implement look/structure; do not import DSH wire code. Include MIT attribution for borrowed design patterns.  
**Do not edit:** `rust/`, `apps/web`, `contracts/`, `Sources/`, `ios/` (legacy mesh app), `AGENTS.md`.

## Goals (v1)

Ship a new SwiftUI iOS client that talks to Pharos **Server** and **Node** through a **generated** OpenAPI client (no hand-written DTOs for endpoints that exist in the specs). v1 screens: sign-in, Channels, Channel chat + Threads, Sessions (status + context ring), member/agent detail sheet, Approvals, Super Agent chat (context ring; Compact stub until API exists). English + zh-Hans. iPhone first, iPad sidebar second.

## Architecture

```
┌─────────────────────────────────────────────────────────────┐
│ App (SwiftUI)                                               │
│  Views / ViewModels / Keychain / Localization               │
├─────────────────────────────────────────────────────────────┤
│ App Services (thin)                                         │
│  AuthService, ChannelService, SessionService, …             │
│  → call generated clients OR DemoDataRepository             │
├──────────────────────┬──────────────────────────────────────┤
│ PharosAPI (SwiftPM)  │ StreamingTransport (isolated)        │
│  PharosServerClient  │  SSE (streamNodeOperation)           │
│  PharosNodeClient    │  WS (eventsWebSocket, surface)       │
│  (generated types)   │  Documented; not generator-expressible│
├──────────────────────┴──────────────────────────────────────┤
│ DemoDataRepository (protocol + fixtures)                    │
│  Used when Node/Server schema is untyped or no live host    │
└─────────────────────────────────────────────────────────────┘
```

### Rules

1. **Generated client only** for HTTP ops present in synced OpenAPI. Never hand-edit generated sources. Never invent Codable DTOs that duplicate spec schemas.
2. Where the committed spec **lacks a typed response schema**, do **not** invent types: record the gap in `docs/ios/api-requests.md` and serve UI via `DemoDataRepository` behind a protocol (`PharosDataProviding`).
3. Streaming (SSE/WS) that the generator cannot express lives in `PharosStreaming` only; JSON event payloads still use generated types when schemas exist.
4. Credentials (Server URL, tokens) in Keychain. Never log/print tokens.
5. Live testing only against a local Pharos node/server when the other Cursor says one is available; otherwise DemoData. **Do not** touch ports 8787 / 18791, DSH Host `:3080`, `~/.gemini`, or other tmux sessions.

### Spec completeness (as of plan date)

| Spec | Ops | Typed response schemas (approx.) |
| --- | ---: | ---: |
| `contracts/openapi/server.json` | ~165 | ~145–163 (good enough for Server-first screens) |
| `contracts/openapi/current.json` (Node) | ~151 | ~16 (most list/get ops untyped) |

v1 therefore: **Server-backed collaboration screens** use the generated Server client; **Node Sessions / Approvals / agent status** use DemoData until the other Cursor completes Node OpenAPI export. `getAgentStatus` is one of the few typed Node ops — prefer it when wiring real status.

## Module layout

```
apps/ios/
  README.md
  project.yml                 # XcodeGen → PharosIOS.xcodeproj
  App/
    PharosIOSApp.swift
    Info.plist
    Assets.xcassets
    Resources/
      en.lproj/Localizable.strings
      zh-Hans.lproj/Localizable.strings
    Theme/                    # semantic colors (DSH-inspired, Pharos-named)
    Views/                    # Root, Sidebar, lists, chat, composer, cards…
    ViewModels/
    Services/                 # thin wrappers + Keychain
  Packages/PharosAPI/
    Package.swift
    Sources/
      PharosServerAPI/        # openapi.json + openapi-generator-config.yaml
      PharosNodeAPI/          # same for Node
      PharosStreaming/        # SSE/WS transport
      PharosDemoData/         # fixtures + protocol
      PharosAPI/              # re-exports + ClientFactory
    Tests/
      PharosAPITests/
      PharosDemoDataTests/
  Scripts/
    sync-openapi.sh           # copies contracts → package OpenAPI inputs
    build-on-air.sh           # rsync + xcodegen + xcodebuild helpers
docs/ios/
  plan.md                     # this file
  status.md                   # progress / blockers
  api-requests.md             # typed-schema / endpoint asks for other Cursor
  ATTRIBUTION.md              # DSH reference license notice
```

### Swift OpenAPI Generator (checked 2026-11-28)

- Generator: **apple/swift-openapi-generator 1.14.4** (build plugin)
- Runtime: **apple/swift-openapi-runtime** ≥ 1.13
- Transport: **apple/swift-openapi-urlsession** ≥ 1.4
- Config per target:

```yaml
generate:
  - types
  - client
namingStrategy: idiomatic
accessModifier: public
```

`Scripts/sync-openapi.sh` copies (never hand-edits upstream contracts) `contracts/openapi/server.json` → `PharosServerAPI/openapi.json` and `contracts/openapi/current.json` → `PharosNodeAPI/openapi.json` before generate/build. It also strips JSON Schema `not` keywords that break swift-openapi-generator 1.14.x (see `api-requests.md` §10) and injects a default `servers: [{url: "/"}]` when missing.

## Screens ↔ API mapping (v1)

| Screen | Primary operationIds (Server unless noted) | Notes |
| --- | --- | --- |
| Sign-in | `hostedAuthSignInEmail`, `hostedAuthDeviceCode`, `hostedAuthDeviceToken`, `hostedAuthGetSession`, `serverAccessibleTenants` | Server URL + email/device pairing; Keychain |
| Channels list | `listHostedChannels` | Tenant-scoped |
| Channel chat | `listServerChannelMainMessages`, `sendServerChannelMainMessage` | Bubbles / streaming via poll or future SSE |
| Threads | `listHostedThreads`, `createHostedThread`, `listHostedMessages`, `createHostedMessage` | Push/split from Channel |
| Sessions list | Node: `listSessions`, `getAgentStatus` | **DemoData** until Node schemas typed; context ring from status % |
| Member / agent detail | `listHostedMembers`, Node session/member getters | Sheet; DemoData for Node detail |
| Approvals | Server: `listServerHumanRequests`, `decideServerHumanRequest`; Node: `listPendingApprovals`, `resolveApproval` | Server HITL first; Node approvals DemoData |
| Super Agent chat | `getServerSuperAgent`, `sendServerSuperAgentMessage`, `getServerSuperAgentRun` | Context ring from Super Agent status when available; **Compact button stub** (ADR-0021 APIs not shipped) |

### Streaming (generator gaps)

| Endpoint | Spec | Approach |
| --- | --- | --- |
| `GET …/operations/{opId}/stream` (`streamNodeOperation`) | Server SSE `text/event-stream` | `PharosStreaming.SSEClient` |
| `GET /api/v1/events` (`eventsWebSocket`) | Node WS | `PharosStreaming.WebSocketClient` |
| `sessionSurfaceStream` / `sessionTerminalStream` | Node | Same WS/SSE helpers; DemoData until schemas typed |
| `connectNodeStream` | Server node control | Document only for v1; not UI-critical |

## UI direction (from DSH reference)

Re-implement (do not copy DSH networking):

- Semantic light/dark tokens (`backgroundPrimary`, `surfaceElevated`, `accentBlue`, …) as in `UI_DESIGN_SPEC.md` / `Theme.swift`.
- Sidebar reveal (iPhone drawer → iPad split), chat bubbles, composer capsule, ApprovalCard / QuestionCard patterns, status dots, context ring.
- System fonts, SF Symbols, content-first, no neon/glow.
- Bundle ID: `me.pai.pharos.ios` (prefix `me.pai` per repo identity). Copyright © 2026 Pai.

## Build / verify

### This Mac (no Xcode — CLT only)

```bash
apps/ios/Scripts/sync-openapi.sh
cd apps/ios/Packages/PharosAPI
swift build
swift run PharosAPISmoke   # CLT-friendly checks (no XCTest on this Mac)
# swift test               # requires full Xcode (use MacBook Air)
```

Pure Swift packages and smoke checks run here. Do **not** expect `xcodebuild` / XCTest on this CLT-only machine.

### MacBook Air (Xcode 27.2)

```bash
# helper (rsync + xcodegen under ~/personal/pharos-ios-build/tools)
apps/ios/Scripts/build-on-air.sh            # generic/platform=iOS compile
apps/ios/Scripts/build-on-air.sh "iPhone 16"  # simulator (needs healthy CoreSimulator)
```

Never use `~/personal/pharos` on the Air. Screenshots only from the real simulator.

**Air caveat (2026-11-28):** CoreSimulator is out of date vs Xcode 27.2 (`1174.9.2` < `1174.21.0`), so simulator destinations fail until macOS/Xcode components are authorized. Generic iOS device build works with OpenAPIGenerator after enabling package-plugin fingerprint skip.

## Implementation steps (one commit each)

1. **Plan docs** — `docs/ios/plan.md` (+ status / api-requests / attribution). ← this commit set
2. **Scaffold** — `apps/ios` XcodeGen + PharosAPI OpenAPI package + sync script + empty App shell
3. **DemoData + protocols** — fixtures for Channels / Sessions / Approvals / Super Agent
4. **Theme + Root / Sign-in** — tokens, localization, Keychain stub
5. **Channels + Chat + Threads** — list/detail UI on DemoData (then Server client where typed)
6. **Sessions + context ring + member sheet**
7. **Approvals**
8. **Super Agent chat + Compact stub**
9. **iPad sidebar polish + Air simulator build/test evidence**

## Open questions

1. Preferred default Server base URL for hosted vs local loopback (macOS ClientKit historically used `http://127.0.0.1:18790` for Node — Server may differ)? Confirm with other Cursor.
2. Device-code vs email sign-in as primary mobile path?
3. When will Node `current.json` gain typed schemas for `listSessions`, `listPendingApprovals`, channel message lists? (tracked in `api-requests.md`)
4. Super Agent Compact: wait for ADR-0021 routes (`…/superagent/status`, `…/superagent/compact`) before any real wire — UI stub only.

## Demo-data policy

Until a live local Server/Node is declared available by the other Cursor, the app runs on **DemoData** and generated clients are compiled/exercised with unit tests against recorded fixtures only. This is intentional so UI can land without inventing OpenAPI types.
