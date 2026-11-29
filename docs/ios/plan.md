# Pharos iOS Client — Plan

**Owner:** second Cursor on this repo (write scope: `apps/ios/`, `docs/ios/` only).  
**Reference UI:** Pocket Dolphin · DSH iOS at `.tmp/reference/dsh-ios/` (branch `codex/recovered-ios-design` @ `60d2360`, MIT © 2026 ImPai). Re-implement look/structure; do not import DSH wire code. Include MIT attribution for borrowed design patterns.  
**Do not edit:** `rust/`, `apps/web`, `contracts/`, `Sources/`, `ios/` (legacy mesh app), `AGENTS.md`.

## Goals (v1)

Ship a new SwiftUI iOS client that talks to Pharos **Server** and **Node** through a **generated** OpenAPI client (no hand-written DTOs for endpoints that exist in the specs). v1: sign-in; web-mirrored shell with **two symmetric rounded drawers** (left nav / right detail) around a main column; Sessions / Channels / Machines; Channel chat + right-panel Threads / Super Agent / Kanban / Files / member detail; Approvals top banner. English + zh-Hans. DSH semantic light/dark.

## Navigation (owner decision — 2026-11-28, revised)

Mirror the **web workspace** ([`docs/architecture/web-workspace.md`](../architecture/web-workspace.md)) with a **three-slot shell**: left navigator · main · right detail. Do **not** use a root `TabView`. **Supersedes** earlier “bottom sheets for Thread/member” — those surfaces live in the **right drawer**.

**Drawer mechanism: reuse dsh-ios exactly** (re-implement in Pharos; do not import DSH wire). Spec: `.tmp/reference/dsh-ios/UI_DESIGN_SPEC.md` **§5.1**. Code reference: `.tmp/reference/dsh-ios/App/Views/SessionListView.swift` (root container that owns the reveal; `RootView` only hosts it) + sidebar content in `SidebarView.swift`. Port `Theme.swift` semantic colors (light/dark). Follow the DSH spec: no large gradients / neon / heavy glow.

### Shared drawer container (one component, both sides)

Implement **one** shared shell (e.g. `DualDrawerShell` / `PharosDrawerContainer`) parameterized by side. Mechanics from DSH left drawer, mirrored for right:

| Rule | DSH left (port exactly) | Right (mirror) |
| --- | --- | --- |
| Layering | **Fixed underlying** sidebar + **movable top** main body | Fixed underlying detail panel + same movable main |
| Main clip | Background **and** content clipped by **one continuous** `RoundedRectangle`; radius = `expandedCornerRadius * progress` (0 → max) | Same continuous clip; radius grows on the **right** edge as the right drawer opens |
| Max radius | `horizontalSizeClass == .regular && verticalSizeClass == .regular` → **~28pt** (iPad); else **~44pt** (iPhone) — matches display corner | Same |
| Motion | Main `offset(x: drawerWidth * progress)` to the **right** when left opens | Main slides **left** (`offset(x: -drawerWidth * progress)`) when right opens |
| Shadow | Soft edge shadow onto the sidebar (`x` negative, opacity × progress) | Soft shadow onto the right panel (`x` positive, opacity × progress) |
| Width | **~320pt** base | **~320pt** base (same) |
| Edge open | Left-edge strip ~**24pt** + toolbar toggle | Right-edge strip ~**24pt** + open-via-tap |
| Dismiss | Swipe / toggle; spring ~`response: 0.42, dampingFraction: 0.9` | Same |
| Interaction | **No dimming overlay**; main stays **interactive**; sidebar hit-testing only when open (or pinned) | Same |
| Edges | Surfaces extend to **physical screen** edges; chrome/content still respect **safe area** | Same |

When **both** drawers can open, progress is independent (`leftProgress` / `rightProgress`); main offset = `leftWidth * leftProgress - rightWidth * rightProgress`; corner radius uses `max(leftProgress, rightProgress)` (or side-aware uneven radii if needed so the open side’s inner edge rounds). Prefer **UnevenRoundedRectangle** on underlying panels (DSH: outer edge flush, inner corners rounded).

**iPhone vs iPad: one codebase** — branch on `horizontalSizeClass` / `userInterfaceIdiom` (and vertical size class for radius), **not** separate targets — same as dsh-ios. Wide width may **pin** left and/or right as persistent columns (progress locked to 1, gestures disabled for that side); narrow uses overlay drawers.

### Shell (overlay mode)

```
┌ LEFT (fixed under) ┐  ┌ MAIN (movable card) ┐  ┌ RIGHT (fixed under) ┐
│ Sessions|Channels  │  │ Approvals banner?   │  │ Thread / member /   │
│ |Machines + list   │  │ last-opened item    │  │ Super Agent/Kanban/ │
│ (+ channel links)  │  │ (chat / session…)   │  │ Files / detail      │
└────────────────────┘  └─────────────────────┘  └─────────────────────┘
```

### Left drawer — navigation

- Open: **left-edge swipe** + **toolbar button** (DSH pattern).
- Top: segmented **Sessions | Channels | Machines**.
- Body: list for the selected section. Under a **selected Channel**: **Threads**, **Super Agent**, **Kanban**, **Files** (web left-bottom nav analogue).
- Tapping a **section list item** closes the left drawer and shows that item in **main**.
- Tapping a **channel nav link** / avatar / Thread opens/updates the **right** drawer (main stays Channel chat).

### Right drawer — detail panel

- Open: **right-edge swipe**, or tap **Thread** / **member/agent avatar** / **Super Agent** / **Kanban** / **Files**, or Session/Machine detail affordance.
- Hosts: Thread; member/agent session detail (context ring, status, current task, tool calls); Super Agent; Kanban; Files; Session/Machine detail.
- Dismiss: swipe toward the right edge or close control.

### Main area

- Restores **last opened item per section** (web parity).
- Channel: **chat full screen** in main; secondary surfaces → **right drawer** (not bottom sheets).
- Pending approvals: **top banner**, tappable → decide UI.

### Navigation state (app model)

| State | Purpose |
| --- | --- |
| `section: sessions \| channels \| machines` | Left segmented switch |
| `lastSessionId` / `lastChannelId` / `lastMachineId` | Per-section restore in main |
| `leftOpen` / `rightOpen` + drag offsets → `leftProgress` / `rightProgress` | Overlay reveal (DSH `showSidebar` + `drawerDragOffset` pattern, dualized) |
| `leftPinned` / `rightPinned` | Wide-layout columns |
| `rightContent: thread \| member \| superAgent \| kanban \| files \| sessionDetail \| machineDetail \| none` | Right panel payload |
| `pendingApprovalCount` / banner payload | Approvals banner |

### Scaffold debt

Replace temporary root `TabView` with `DualDrawerShell` ported from DSH `SessionListView` drawer math; keep DemoData screens as left / main / right destinations.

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
    Theme/                    # port DSH Theme.swift semantic colors (ph* tokens)
    Views/
      Shell/                  # DualDrawerShell (DSH SessionListView mechanics)
      Navigation/             # left lists, channel sub-nav
      Detail/                 # right panel hosts
      Chat/                   # bubbles, composer, approvals banner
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

`Scripts/sync-openapi.sh` copies (never hand-edits upstream contracts) `contracts/openapi/server.json` → `PharosServerAPI/openapi.json` and `contracts/openapi/current.json` → `PharosNodeAPI/openapi.json` before generate/build. Injects `servers: [{url: "/"}]` when missing. **Fails** if any JSON Schema `not` remains (exporter must keep specs generator-clean; the old strip workaround was removed after Node/Server P0 cleanup).

## Screens ↔ API mapping (v1)

| Screen | Primary operationIds (Server unless noted) | Notes |
| --- | --- | --- |
| Sign-in | `hostedAuthSignInEmail`, `hostedAuthDeviceCode`, `hostedAuthDeviceToken`, `hostedAuthGetSession`, `serverAccessibleTenants` | Server URL + email/device pairing; Keychain |
| Sessions list (**left**) | Node: `listSessions`, `getAgentStatus` | **DemoData** until typed; status dot + context ring in list |
| Session detail (**main** / **right**) | Node: `getSession`, status/stream ops | Main = work surface; richer detail in **right** drawer when opened |
| Channels list (**left**) | `listHostedChannels` | Tenant-scoped |
| Channel chat (**main**) | `listServerChannelMainMessages`, `sendServerChannelMainMessage` | Full-screen chat in main |
| Thread (**right**) | `listHostedThreads`, `createHostedThread`, `listHostedMessages`, `createHostedMessage` | Opened from left channel nav or thread chip → **right** drawer |
| Super Agent (**right**) | `getServerSuperAgent`, `sendServerSuperAgentMessage`, `getServerSuperAgentRun` (+ status/compact when exported) | **Right** panel; Compact stub until OpenAPI export |
| Kanban (**right**) | Server/Node kanban ops (e.g. Node typed kanban when ready) | **Right** panel; DemoData if untyped |
| Files (**right**) | `listServerChannelFiles`, download/upload ops | **Right** panel |
| Machines list (**left**) / detail (**main**/**right**) | Node: `listHosts`, `getHost`, machine sessions/usage | DemoData until typed |
| Member / agent detail (**right**) | `listHostedMembers`, Node session/member getters | Context ring, status, task, tool calls in **right** drawer — **not** bottom sheets |
| Approvals banner (**main**) | Server: `listServerHumanRequests`, `decideServerHumanRequest`; Node: `listPendingApprovals`, `resolveApproval` | Top banner → decide UI; not a root tab |

### Streaming (generator gaps)

| Endpoint | Spec | Approach |
| --- | --- | --- |
| `GET …/operations/{opId}/stream` (`streamNodeOperation`) | Server SSE `text/event-stream` | `PharosStreaming.SSEClient` |
| `GET /api/v1/events` (`eventsWebSocket`) | Node WS | `PharosStreaming.WebSocketClient` |
| `sessionSurfaceStream` / `sessionTerminalStream` | Node | Same WS/SSE helpers; DemoData until schemas typed |
| `connectNodeStream` | Server node control | Document only for v1; not UI-critical |

## UI direction (from DSH reference)

Re-implement (do not copy DSH networking); **drawer chrome = port of DSH**, not a reinterpretation:

- **Tokens:** port `.tmp/reference/dsh-ios/App/Views/Theme.swift` (`ds*` → `ph*`): adaptive light/dark surfaces, `accentBlue` / green / warning / destructive. Spec palette in `UI_DESIGN_SPEC.md` §2.
- **Drawer:** §5.1 + `SessionListView` math above — fixed underlay + movable main, continuous clip radius 0→44/28, ~320pt width, soft directional shadow, no dim overlay, safe-area content.
- Chat bubbles, composer capsule, ApprovalCard / QuestionCard, status dots, context ring; approvals **banner** on main.
- System fonts, SF Symbols, content-first; **no** large gradients / neon / heavy glow (DSH §1).
- Bundle ID: `me.pai.pharos.ios`. Copyright © 2026 Pai. MIT attribution for DSH design port: `docs/ios/ATTRIBUTION.md`.

## Build / verify

### MacBook Pro (owner machine — all iOS work here)

Full **Xcode 27.2** + iOS 27.x simulators. Default `xcode-select` may still point at CommandLineTools — **do not** `sudo xcode-select`; export `DEVELOPER_DIR` instead (`apps/ios/Scripts/env.sh`).

```bash
# DEVELOPER_DIR set by Scripts/env.sh
apps/ios/Scripts/build-local.sh \
  "platform=iOS Simulator,name=iPhone 18 Pro,OS=27.2" test
apps/ios/Scripts/build-local.sh \
  "platform=iOS Simulator,name=iPad Pro 13-inch (M5),OS=27.2" test
apps/ios/Scripts/screenshot-sim.sh "iPhone 18 Pro" iphone18pro
apps/ios/Scripts/screenshot-sim.sh "iPad Pro 13-inch (M5)" ipadpro13
```

Local XcodeGen: `apps/ios/Scripts/ensure-xcodegen.sh` (no sudo). Screenshots only via `xcrun simctl io … screenshot` into `docs/ios/assets/`.

### Package-only (optional CLT)

```bash
apps/ios/Scripts/sync-openapi.sh
cd apps/ios/Packages/PharosAPI
swift build
swift run PharosAPISmoke
```

**Air retired (2026-11-29):** do not use the Air for iOS; `build-on-air.sh` is legacy.

## Implementation steps (one commit each)

1. **Plan docs** — `docs/ios/plan.md` (+ status / api-requests / attribution). ✓
2. **Scaffold** — `apps/ios` XcodeGen + PharosAPI OpenAPI package + sync script + empty App shell. ✓
3. **DualDrawerShell** — port DSH `SessionListView` drawer exactly; mirror for right; size-class branching; replace TabView; segment + last-opened + approvals banner. ✓
4. **OpenAPI re-sync + typed mapping** — drop `not` sanitize; `NodeTypedMapping` for P0 Node schemas. ✓
5. **Pro simulator build/test + real screenshots** — iPhone 18 Pro + iPad Pro 13; `docs/ios/assets/`. ✓
6. **Theme + Sign-in polish** — finish `ph*` token port; Keychain stub ← next
7. **Live Node/Server repository** — AppModel uses generated clients when host available; DemoData fallback
8. **Kanban / Files right panels** + richer session tool stream
9. **Super Agent + Compact** (wire when OpenAPI exports status/compact)
10. **Wide right-pin polish**

## Open questions

1. Preferred default Server base URL for hosted vs local loopback (macOS ClientKit historically used `http://127.0.0.1:18790` for Node — Server may differ)? Confirm with other Cursor.
2. Device-code vs email sign-in as primary mobile path?
3. When will Node `current.json` gain typed schemas for `listSessions`, `listHosts`, `listPendingApprovals`? (tracked in `api-requests.md`)
4. Super Agent Compact: wait for OpenAPI export of ADR-0021 routes before real wire — UI stub until then.
5. **Closed:** root IA — dual DSH-style drawers + main; no TabView; no bottom sheets for Thread/member.
6. **Closed:** drawer chrome — port DSH §5.1 / `SessionListView` (320pt, 44/28 radius, shadow, no dim); one shared container; iPhone/iPad via size class.
7. Pin breakpoints (when to lock `leftPinned`/`rightPinned`) — start from regular size class / width ≥ main + 2×320 unless owner tunes later.

## Demo-data policy

Until a live local Server/Node is declared available by the other Cursor, the app runs on **DemoData** and generated clients are compiled/exercised with unit tests against recorded fixtures only. This is intentional so UI can land without inventing OpenAPI types.
