---
summary: Pharos Pure Remote Agent Workbench Goal (G1-G7): G1-G6 DONE (legacy cleanup, MIT blob-avatar, Sessions multi-machine + lifecycle, Threads 1-on-1/group + human, Machines Magpie discovery + usage + PharosWidget, T3 Code adapters + cold-wake + Follow-up Queue + Worktree Git/PR/Cleanup loop); next G7 (Built-in Threads SuperAgent + Human Kanban Board absorbing dsh SuperAgent).
---

# Pharos Pure Remote Agent Workbench Goal (`G1`–`G7`)

Established: 2026-11-14 (Europe/Copenhagen)
Repository: `/Users/baixianger/personal/pharos` (`main`)
Identity (`AGENTS.md`): Bundle ID `me.pai.pharos` / `me.pai.pharos.widget`, Copyright `© 2026 Pai`, Git author `Pai <baixianger@gmail.com>`.

## 1. Product Positioning & Core Decisions

Pharos is a **pure remote agent workbench**: it connects directly to agent sessions across machines, hosts 1-on-1 and group agent threads, monitors machines (sessions + per-machine platform quotas), and ships a macOS desktop WidgetKit extension.

Agreed structural decisions:
1. **Top-level Navigation (`Sessions` | `Threads` | `Machines`)**: Permanently remove `Projects` project management and remove the `MenuBarExtra` menu bar utility.
2. **Avatar & App Icon (`blob-avatar@2.2.0` MIT)**:
   - Remove extracted Grok Bot 0.78.5 avatar assets (`webui/grok-avatar.js`, `webui/grok-avatar-mount.js`, `webui/grok-mockup.css`, `Sources/Pharos/UI/Avatar/*`).
   - Retire "Rainbow Friends / random friends" branding and adopt the MIT open-source **`blob-avatar@2.2.0`** (`https://github.com/c0le0ni/blob-avatar`, Copyright (c) 2026 Michel Coleoni) directly with randomized/deterministic blob colors and status-driven expressions/animations.
   - In `Threads`, each session/member maps to one `blob-avatar`: expanded sidebar rows stack all member blobs and smoothly spread horizontally on pointer sweep (`pointermove`) so hidden/overlapped members reveal dynamically; narrow/compact sidebar rails render a WeChat-style 2×2 square (`1..4` blobs, or first 3 blobs + `…` when >4).
   - Replace `assets/icon-source.png` / `Icon.icns` with a crowded multi-blob squeezed-together app icon.
3. **Sessions**: Direct connection to live and discovered sessions across different agents and different machines, plus archive/restore/delete lifecycle and machine → agent → directory/worktree creation flow.
4. **Threads**: Support both 1-on-1 and multi-agent group chats; the human user (`human`) is automatically included as a default member of every thread.
5. **Machines + Usage + Desktop Widget**:
   - View **all sessions on any machine** via Magpie-inspired read-only incremental discovery (`REPORT.md` §12, reference `yetone/magpie` MIT architecture without copying code).
   - View **per-machine, per-platform agent usage/quotas** collected natively by the Pharos Rust daemon on each host (no dependency on external `codexbar` binary), because different machines can be logged into different platform accounts.
   - Absorb `/Users/baixianger/personal/adlibitum` (`AdLibitumWidget` + `Shared/{Snapshot,SnapshotStore,QuotaLevel}.swift`) into `Pharos.app` as an embedded `WidgetKit` extension (`me.pai.pharos.widget`) reading `~/Library/Application Support/Pharos/quota-snapshot.json` — with **no** menu bar app.

---

## 2. Execution Mode & Continuous Progress

Execute batches sequentially **`G1` → `G2` → `G3` → `G4` → `G5` → `G6` → `G7`**:
- Keep `docs/handoff.md` updated at every batch boundary with current `HEAD`, verified test counts, honest unverified/unsupported marks, and next steps.
- One focused local commit per completed batch/sub-phase after all gates pass. Do **not** `git push`, amend, or rewrite history without explicit user approval.
- Proceed automatically to the next batch once a batch passes all gates; stop only on real security/auth/credential blockers or irreversible outward actions.

---

## 3. Execution Batches & Acceptance Gates

### Batch G1 — Remove Project Management (`Projects`), Menu Bar Utility, and Legacy Swift Dead Code (`DONE`)

**Objective**: Strip all unmounted/legacy SwiftUI views, project management (`Projects`), and `MenuBarExtra` code across Swift, Web UI, and Rust APIs so top-level navigation becomes `Sessions` | `Threads` | `Machines`.

**Scope & Paths**:
- Delete legacy/project/menubar Swift files in `Sources/Pharos/`:
  - `ProjectStore.swift`, `AddProjectSheet.swift`, `GitHubImportSheet.swift`, `IssueComposer.swift`, `IssueDetailSheet.swift`, `TrashView.swift`, `SpacesService.swift`, `SessionsService.swift`, `PasteboardImport.swift`, `HostLocalProjectPaths.swift`, `RemoteLaunch.swift`, `Services.swift`, `Models.swift`, `CommandPalette.swift`, `ChatComposerTextView.swift`, `MarkdownText.swift`, `NewSessionLauncherSheet.swift`, `OnboardingView.swift`, `SkillInstall.swift`, `Sparkline.swift`, `StarPromptBanner.swift`, `WindowTabBar.swift`, `MenuBarView.swift`, `LighthouseIcon.swift`, `MenuNavTarget.swift`
  - `UI/Canvas/ApprovalDialogCardView.swift`, `UI/Canvas/PharosComposerView.swift`, `UI/Canvas/ThreadRosterBar.swift`
  - Evaluate and remove obsolete tests in `Tests/PharosTests/` (e.g., `ContentRouteStateTests.swift`, `FeatureFlagTests.swift`, `SessionStreamingAndSteeringTests.swift`, `ThreadChatAndReceiptTests.swift`, or update them if testing active `ClientKit` / shell state).
- Update active Swift shell & settings:
  - `Sources/Pharos/PharosApp.swift`: remove `ProjectStore`, `MenuBarExtra`, `"Add Project…"` command, and menu bar icon usage.
  - `Sources/Pharos/ContentView.swift`: remove `ProjectStore`, `AddProjectSheet`, and legacy `WorkspaceSurface`.
  - `Sources/Pharos/SettingsView.swift`: remove the `"Projects"` destination tab and any project-store bindings.
  - `Sources/Pharos/UI/Navigation/NavigationRosterView.swift` and `Sources/Pharos/UI/Shell/PharosMainShellView.swift`: replace `.projects` (`"Projects"`) with `.machines` (`"Machines"`), remove `FeatureFlags.swift` (`projectsUI`), and remove project polling/rows/actions.
- Remove `projects` UI/routes/models from:
  - `webui/workspace.html`, `webui/workspace.js` (replace Projects tab slot with `Machines` tab using existing 16-grid geometry)
  - `Sources/PharosClientKit/` (`ClientProjectSummary`, `fetchProjects`, project API wire models)
  - `rust/crates/pharos-api` & `rust/crates/pharos-http` (deprecate/remove unused project routes & models while keeping host/session/thread/surface cleanly intact).

**Acceptance Gate**:
- `swift build --build-tests` and `swift test` pass (`WorkspaceWebViewPortTests` verifies `Sessions` / `Threads` / `Machines` tabs and sidebar 16-grid geometry).
- `./Scripts/sync-webcanvas.sh && diff -r webui Sources/Pharos/Resources/WebCanvas` is empty.
- `node --test Tests/WebCanvas/*.test.mjs` passes with zero `node_modules`.
- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` pass.

---

### Batch G2 — `blob-avatar@2.2.0` (MIT) Avatar & Expression System + Thread Blob Stack + App Icon (`DONE`)

**Objective**: Replace all Grok Bot extracted avatar code with MIT `blob-avatar@2.2.0` directly (retiring "Rainbow Friends / random friends" naming in favor of direct blob avatars with deterministic/random colors and live expressions), upgrade Thread member blob stacking & narrow-rail WeChat-style square grouping, and replace the app icon with the crowded multi-blob design.

**Scope & Paths**:
- **Web Avatar Engine**:
  - Add `"blob-avatar": "2.2.0"` (`MIT`, `https://github.com/c0le0ni/blob-avatar`) to `webui-build/package.json`.
  - Build a Pharos avatar adapter module in `webui-build/src/` exposed to `webui/workspace.js` (`window.pharosAvatars` / `<blob-avatar>` custom element or bundled helper) supporting:
    - Direct `blob-avatar` rendering with deterministic/random blob color assignment per session/agent/human seed across a bright multi-color palette (`#8B5CF6`, `#10C971`, `#FFAF38`, `#FF5EB1`, `#2A92FE`, `#1CC3B0`, `#FF671C`, `#FF3E51`, contrast-safe in light & dark themes).
    - Deterministic/selectable shapes across `blob-avatar`'s shapes (`circle`, `capsule`, `triangle`, `pebble`, `squircle`, `ghost`, `cat`, `bear`, `bunny`, `cloud`, `heart`, etc.).
    - Live expression & animation mapping from Pharos status (`idle` → `neutral`/`attentive` + `idle`, `working` → `focused`/`curious` + `thinking`/`loading`, `needs_human` → `surprised`/`pleading` + `alert`/`question`, `stopped` → `sleepy`/`tired` + `paused`) with pointer `gaze` and click `reaction` (honoring `prefers-reduced-motion`).
- **Threads Member Blob Stacking & Narrow-Rail WeChat Grid**:
  - In `Threads`, each session/member corresponds to one `blob-avatar`.
  - **Expanded sidebar row**: Render **all** thread members' blob avatars squeezed/stacked together in `.thread-member-stack` ("相亲相爱一家人" overlap) so the user immediately sees the whole family in the sidebar row; moving the pointer across `.thread-member-stack` horizontally (`pointermove`) smoothly spreads/pans the stacked blobs to reveal and inspect every hidden or overlapped member (plus keep hover overflow fallback).
  - **Narrow / compact sidebar rail (`.gb-compact` / narrow breakpoint)**: Enclose the thread's blobs inside a WeChat-style rounded square tile (`.thread-member-grid`): up to 4 members display inside the 2×2 square (`1..4`), and when there are more than 4 members, display the first 3 blobs plus `…` (three dots) in the 4th slot.
- **Delete Extracted Grok Bot Assets & Old Native Avatar Views**:
  - Remove `webui/grok-avatar.js`, `webui/grok-avatar-mount.js`, `webui/grok-mockup.css` (after migrating any generic layout rules into `webui/workspace.css` without Grok Bot attribution/naming).
  - Remove `Sources/Pharos/UI/Avatar/AvatarParameters.swift`, `PharosAvatarShape.swift`, `PharosAvatarView.swift`, and update/replace `Tests/PharosTests/AvatarTests.swift` and `Sources/Pharos/Resources/Avatars/` if superseded.
  - Update `THIRD_PARTY_NOTICES.md` and `webui/THIRD_PARTY_NOTICES.md`: remove Grok Bot avatar entries and add MIT attribution for `blob-avatar@2.2.0` (`Copyright (c) 2026 Michel Coleoni`).
- **App Icon**:
  - Author the crowded multi-blob squeezed-together vector/raster artwork at `assets/icon-source.svg` & `assets/icon-source.png` (matching the squircle group composition from the user's reference), run `./Scripts/make_icns.sh` to verify `Icon.icns` generation across macOS icon sizes, then delete build output `Icon.icns` before commit.

**Acceptance Gate**:
- `webui-build` bundles cleanly via Vite into `webui/`, `./Scripts/sync-webcanvas.sh && diff -r webui Sources/Pharos/Resources/WebCanvas` is empty.
- `node --test Tests/WebCanvas/*.test.mjs` and `swift test` pass (including WKWebView DOM verification of `<blob-avatar>` SVG rendering, random/deterministic blob colors, Thread member stack horizontal hover spread, and narrow-rail 2×2 square `<=4` vs `>4` `…` tiling).
- Zero remaining references to `grok-avatar`, `grokAvatar`, or `Grok Bot avatar` in active code or `THIRD_PARTY_NOTICES.md`.
- `./Scripts/make_icns.sh assets/icon-source.png` succeeds cleanly and visually matches the crowded multi-blob squircle icon.

---

### Batch G3 — `Sessions`: Multi-Machine Direct Agent Connection, New-Session Flow & Lifecycle (`DONE`)

**Objective**: Make `Sessions` a unified control surface for connecting directly to any agent session on any host, plus full session lifecycle and creation flow.

**Basis**: `docs/2026-11-13_next-phases-handoff.md` (`P13`, `P14`, `P8`, `P9`) and `~/personal/pharos-evidence/2026-11-13_dsh-right-panel/REPORT.md` (§11, §17).

**Scope**:
1. **Direct Cross-Machine / Cross-Agent Session Routing**:
   - Ensure `RealSessionService`, `remote_session.rs`, `host_bridge.rs`, and `pharos-iroh` connect seamlessly to sessions across `mac-mini`, `mac-air`, and `grok-bot` box and across all supported agents (`codex`, `dsh`, `cursor`, `claude`, `agy`, `opencode`).
   - Display machine badge + platform + rainbow blob avatar cleanly in session rows and detail headers.
2. **Session Lifecycle (`P13` backend + `P14` UI)**:
   - Additive `pharos-protocol/src/session_lifecycle.rs`, `pharos-store-schema` `session_lifecycle` table, adapter implementations (Codex `thread/archive|unarchive|delete`, dsh archive/unarchive with delete honestly unsupported, honest `Unsupported` capability bits for others), and `POST /api/v1/sessions/{id}/archive|restore`, `DELETE /api/v1/sessions/{id}`, `GET /api/v1/sessions?archived=...`.
   - Sidebar hover row actions (pin/archive/delete gated by capability bits), 3-way archive filter, undo toast, and `409 sessionActive` stop-and-archive dialog.
3. **New-Session Flow (`P9`)**:
   - Interactive composer/launcher flow: **Machine** (online/logged-in status) → **Agent** (installed & authenticated on that machine) → **Directory / Worktree** (`GET /api/v1/hosts/{id}/fs`, `/fs/mkdir`, `/worktrees`, bounded & non-recursive, never reading file contents), fixing Claude adapter `cwd` handling.

**Acceptance Gate**:
- Backend lifecycle/routing unit + integration tests (including 404/400/409/502 error paths and remote host routing).
- Web + Swift tests pass; live smoke/E2E evidence saved under `internal/evidence/` or `~/personal/pharos-evidence/`.

---

### Batch G4 — `Threads`: 1-on-1 & Group Chats with Human as Default Member (`DONE`)

**Objective**: Upgrade Threads so users can run both 1-on-1 agent chats and multi-agent group threads across machines, with the human identity (`human`) automatically included as a default member of every thread.

**Scope & Paths**:
- **`rust/crates/pharos-thread` (`service.rs`, `store.rs`, `reply.rs`) & `rust/crates/pharos-http` (`services/real_thread.rs`, `services/thread.rs`)**:
  - Automatically seed the human participant (`human`, backed by `member_settings` human identity) into every newly created or hydrated thread roster (both 1-on-1 and multi-agent group threads) without requiring callers to pass `"human"` explicitly; ensure deduplication if `"human"` is also passed explicitly.
  - Support creating and filtering 1-on-1 threads (`[human, agent@machine]`) and group threads (`[human, agentA@mini, agentB@air, ...]`).
  - Ensure `@mention` targeting, broadcast/multi-agent replies, and delivery receipts (`queued`, `delivered`, `consumed`, `replied`, `unknown`) preserve accurate machine/agent attribution.
- **Web & Swift Thread UI**:
  - Group & 1-on-1 thread creation/composer UI showing all participants (human + agents with their `blob-avatar` identities and host tags).
  - Each session/member inside a Thread maps to one `blob-avatar`; expanded sidebar rows stack all member blobs and spread horizontally on pointer sweep (`pointermove`), while narrow/compact sidebar rails group up to 4 blobs in a WeChat-style 2×2 rounded square (3 blobs + `…` when >4).
  - Update `Sources/PharosClientKit/` and `webui/workspace.js` as needed.

**Acceptance Gate**:
- Unit & HTTP integration tests proving newly created 1-on-1 and group threads always contain `human` in participants by default, prevent duplicate `human` entries, and route replies accurately.
- Web & Swift test suites pass.

---

### Batch G5 — `Machines` Tab: Magpie Session Discovery + Native Per-Machine Usage Collector + Embedded WidgetKit (`DONE`)

**Objective**: Deliver the complete `Machines` experience: full cross-agent session discovery per machine, Rust-native per-machine platform quota/usage aggregation, and the embedded macOS desktop WidgetKit extension absorbed from `AdLibitum` (no menu bar utility).

**Scope**:
1. **Cross-Machine Session Discovery (`P10` / D0–D8, reference `yetone/magpie` MIT)**:
   - Read `~/personal/pharos-evidence/2026-11-13_dsh-right-panel/REPORT.md` §12 (`2369–2377` D0–D8) before coding; reference architecture only, **do not copy code from magpie**, never recursively scan `$HOME`, never mutate vendor SQLite DBs.
   - Implement host-scoped `(agent, machine_id, native_id)` discovery across Codex, Claude Code, Cursor, dsh, agy, and OpenCode with incremental `path + size + mtime` cache and `discovered_sessions` additive SQLite table.
   - Merge with live sessions (`provenance: discovered | live | both`), surface honest `inventoryStale` warnings when unreadable, support resume where provider supports it (honestly show command/read-only where not).
2. **Rust-Native Per-Machine Platform Usage Collector (No `codexbar` Binary)**:
   - Implement a native usage collector in Rust (`pharos-usage` or module in `pharos-session` / `agent-runtime`) running on each Pharos host (`mac-mini`, `mac-air`, `grok-bot` box), exposed via `GET /api/v1/machines/{id}/usage` and aggregated over iroh mesh by the UI host.
   - Schema aligned cleanly with `AdLibitum`'s `Snapshot` / `Provider` / `Window`: per-machine list of platforms (`claude`, `codex`, `cursor`, `agy`, `opencode`, `dsh`, etc.), logged-in account label (non-secret identifier only, e.g. email/account tag/plan), quota windows (`label`: `"5h"` / `"Week"` / `"Month"`, `group`, `usedPercent`, `resetsAt`), and honest error/unauthenticated/offline status.
   - Respect credential security rules (`REPORT.md` / R0.4): never expose or log raw tokens/cookies/keys; degrade gracefully with explicit `not_configured` / `stale` / `hostUnreachable` states when credentials cannot be queried directly from safe local endpoints/stats.
3. **`Machines` Tab UI (`P11` expanded)**:
   - Left sidebar `Machines` tab shows registered hosts (online/offline/stale, OS/arch, installed & logged-in agents).
   - Main canvas for a selected machine shows two cohesive views/sections:
     - **Per-Machine Platform Usage**: quota bars/rings per platform/account on that machine with reset countdowns (`03h`, `11d`).
     - **All Sessions on Machine**: searchable/filterable list of all live + discovered sessions on that machine, with one-click connect/open or resume.
4. **Embedded `WidgetKit` Extension Absorbed from `AdLibitum` (No Menu Bar App)**:
   - Source reference: `/Users/baixianger/personal/adlibitum/Shared/{Snapshot,SnapshotStore,QuotaLevel}.swift` and `/Users/baixianger/personal/adlibitum/AdLibitumWidget/AdLibitumWidget.swift`.
   - Create `Sources/PharosWidget/` (`PharosWidget` target or Xcode/SwiftPM extension bundle integrated in `Scripts/package_app.sh`) + shared model in `Sources/Pharos/` writing multi-machine / active-machine quota snapshots to `~/Library/Application Support/Pharos/quota-snapshot.json` and calling `WidgetCenter.shared.reloadAllTimelines()` on refresh.
   - Configure `PharosWidget.entitlements` (`com.apple.security.app-sandbox: true`, `com.apple.security.temporary-exception.files.home-relative-path.read-only: ["/Library/Application Support/Pharos/"]`) and bundle `Pharos.app/Contents/PlugIns/PharosWidget.appex` (`me.pai.pharos.widget`) inside `Scripts/package_app.sh` (ad-hoc signed cleanly alongside `Pharos.app`).
   - Support Small / Medium / Large desktop widgets showing machine + provider quota gauges, percentages, and monospaced reset countdowns (`compactReset`). Keep `LSUIElement = false` and **no** `MenuBarExtra`.

- **Acceptance Gate**:
- Discovery & usage unit tests (including unreadable/unauthenticated/offline/stale cases and zero secret leakage in responses/logs).
- `Scripts/package_app.sh` produces `Pharos.app` containing valid `Contents/PlugIns/PharosWidget.appex` (`me.pai.pharos.widget`), codesigned without error; verify widget timeline provider reads `quota-snapshot.json` and renders valid snapshot entries.
- Full verification gates: `sync-webcanvas.sh` + `diff -r`, `node --test`, `swift build & swift test`, `cargo fmt / clippy / test`.

---

### Batch G6 — `Sessions`: Follow-up Prompt Queue + Worktree Git/PR/Cleanup Loop (Absorbing T3 Code) (DONE)

**Objective**: Absorb T3 Code's ergonomic coding-session flow into Pharos's `Sessions` tab without losing multi-machine or BYOS guarantees: seamless queued follow-ups during active turns and a complete post-run Git Worktree ship/cleanup loop.

**Scope & Paths**:
1. **Host-Backed Follow-up Queue & Reorder/Steer-Now (`webui/{dsh-stream.js, workspace.js, transport.js}`, `pharos-session`, `pharos-http`, `Sources/PharosClientKit/`)**:
   - Upgrade composer queuing from browser-only memory to a host-persisted ordered queue (plus responsive WebUI/Swift editing, reorder, cancel, and one-click `Steer Now` promotion) while keeping `Steer` separate from `Queue`.
   - Ensure queued prompts survive WebView reload and drain automatically on turn completion across idle, ACP, and Codex app-server backends; never enqueue `/commands` or invalid attachments.
2. **Worktree Post-Run Loop (`rust/crates/pharos-http/src/hosts.rs`, `router.rs`, `pharos-surface-probe`, `webui/workspace.js`)**:
   - Extend the right-panel Git / Worktree surface for worktree sessions with safe structured actions: inspect branch diff vs base commit, stage & commit with message, push branch, open PR via local `gh` CLI (explicit error when `gh` is missing or unauthenticated), and remove finished/orphan worktrees cleanly with confirmation.
   - Enforce local/authorized host bounds, path canonicalization, and zero auto-force-push.
3. **Daemon-Managed Auto-Wake Dispatch by Adapter Protocol**:
   - Ensure `pharos-meshd` persists `{ agentType, hostId, workspacePath, nativeSessionId }` so when an ACP (`session/load` + `session/prompt`), Codex app-server (`thread/resume` + `turn/start`), or CLI (`--resume <id>`) session goes idle or exits, queued follow-ups or Thread dispatches wake it on demand without requiring the user to keep a terminal window open.

**Acceptance Gate**:
- Rust unit & HTTP integration tests covering queue persistence/reorder/promote-to-steer, worktree commit/diff/remove validation, and honest failure modes when `gh` or worktree is dirty.
- WebCanvas (`node --test`) and Swift (`swift build && swift test`) tests pass; all 6 full repo verification gates green.

---

### Batch G7 — `Threads`: Built-in SuperAgent + Human Kanban Board (Absorbing `dsh` SuperAgent)

**Objective**: Elevate `Threads` from a passive chat room into an orchestrated human + multi-agent collaboration room inspired by `dsh`'s SuperAgent architecture, with an always-awake built-in **SuperAgent** hosted by `pharos-meshd` and a live **Human Kanban Board**.

**Scope & Paths**:
1. **Built-in Thread SuperAgent (`rust/crates/pharos-thread`, `rust/crates/pharos-http`, `rust/crates/agent-runtime`)**:
   - Support an optional built-in **SuperAgent** lead per Thread (hosted directly inside `pharos-meshd`, never sleeping permanently and able to wake bound worker sessions across machines via ACP `session/load`, Codex `thread/resume`, or CLI `--resume` / `pharos thread wait`).
   - Absorb `dsh`'s `subagentCatalog` / `subagentTiming` / lineage model: SuperAgent decomposes the human's request into scoped subtasks, dispatches or wakes bound agent sessions (with optional per-member role directives such as implementer / reviewer / researcher), tracks elapsed timing/status, and synthesizes status/blockers back into the Thread for the human.
   - Guardrails: bounded delegation depth/rounds (`maxRounds` / explicit budget), zero silent infinite loops, and explicit HITL handoff when human approval or decision is needed.
2. **Human Kanban Board (`pharos-protocol`, `pharos-store-schema`, `webui/`, `Sources/PharosClientKit/`, `Sources/Pharos/`)**:
   - Add a collapsible/switchable **Kanban Board** drawer or view paired cleanly with each Thread (`Backlog` / `In Progress` / `Blocked · Needs Human` / `Review` / `Done`), absorbing `dsh`'s `Goal` + `Todos` + subagent lineage state without cluttering rows ("subtract before adding": title, owner blob avatar, status column, and blocker flag only — details on click).
   - Every Kanban card binds cleanly to `(threadId, taskId, assigneeMemberId?, linkedSessionId?)`; humans can drag/move/assign/reprioritize/unblock cards, and SuperAgent + worker agents update card progress and surface diffs/decisions straight back onto the board.
3. **Lightweight Role Directives & External Join Prompt (`webui/`, `pharos-thread`, `pharos` CLI)**:
   - Optional role badge & directive per Thread member plus a one-click `Copy Join Prompt` helper (including `pharos thread wait` long-poll instructions so external CLI agents stay wakeable).

**Acceptance Gate**:
- Rust SQLite + Thread + HTTP integration tests for SuperAgent task decomposition/dispatch/wakeup, bounded delegation guardrails, Kanban card CRUD + state transitions + assignee binding, and HITL blocker surrender to `human`.
- WebCanvas & Swift UI state tests covering Kanban board rendering, card-to-Session deep link, SuperAgent status/lineage, and all 6 repo gates pass.

---

## 4. Non-Negotiable Safety & Quality Rules

- **Isolation (R0.4)**: Never touch port `3080`, `8787`, `18791`, `DeepSeek Harness.app`, `~/.gemini` app state, or company MacBook Pro. Pharos runs on `18790`. Real multi-machine tests use only authorized test workspaces (`~/personal/pharos-msg-test`) on `mac-mini`, `mac-air`, and `grok-bot` box.
- **Honesty (R0.3)**: Unsupported features are hidden or return explicit structured errors (`unsupported` / `not_logged_in` / `hostUnreachable`), never fabricated data. Every reported gate must show exact command outputs and artifacts verified after the final edit.
- **No Unapproved Outward Actions**: Never run `git push`, PR creation, or destructive deletes on user data without explicit permission.
- **Artifact Hygiene**: Remove `.build/`, `.swiftpm/`, `Package.resolved`, `rust/target/`, `Pharos.app`, `Icon.icns`, and `webui-build/node_modules/` after batch verification before handoff so disk stays healthy and `git status --short` stays clean.
