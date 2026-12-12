---
summary: Tauri desktop and local-first routing remain proposed; standalone Node installation via curl and Homebrew must include onboarding, persistent services and a verified Server connection, per ADR-0023.
---

# Desktop client design

Status: desktop **proposal**; standalone Node installation/service decision **accepted; macOS shell/service implemented** (see [ADR-0023 §7](../adr/0023-desktop-client-and-local-first-data-routing.md#7-独立-node-安装默认交付常驻服务2026-12-03-已接受)). A local Rust TUI client is shipped separately (ADR-0025, 2.0.28); the Tauri desktop shell remains unimplemented.

## Product shape

- **Desktop = Tauri (Rust)**, never Electron. Package lives at `apps/desktop` and wraps the same UI as `apps/web`.
- Targets: **macOS, Windows, Linux**.
- Rust side may reuse `pharos-protocol` / generated OpenAPI clients; the window is a WebView hosting the web UI.

## One UI, pluggable data sources

The UI never hard-codes “talk only to Server” or “talk only to Node”. It talks to a **data source router**:

| Client | Spec | When |
| --- | --- | --- |
| Local Node | `contracts/openapi/current.json` (Node) | localhost Node is up |
| Server | `contracts/openapi/server.json` | always available when signed in |

Both clients are **generated** from OpenAPI (same approach as iOS Swift / web TS) — no hand-written wire types.

### Routing rules

| Entity / concern | Preferred source |
| --- | --- |
| Local sessions, this machine’s status, terminals, local files, context usage | **Local Node** (fast, offline-capable, private data stays local) |
| Channels, Threads, Super Agent, members, other machines’ sessions | **Server** |

- **Web** has no local Node → everything via Server.
- **Desktop** auto-detects a local Node and prefers it for local entities.
- **Mobile** (`apps/ios`, later `apps/android`) stays **Server-only**.

### Dedup and staleness

Local sessions also sync status to Server. Desktop shows **one entity**, preferring the local copy, keyed by `(node_id, pharos_session_id)`.

- If both copies exist: show local; annotate Server lag if Server `updatedAt` is newer by a small skew tolerance.
- If local Node is down: fall back to **Server view, read-only** for those entities (no local terminal / local file writes).
- Conflict rule: local write-path wins while Node is reachable; after reconnect, reconcile by id + monotonic status clocks (ADR-0016 display status overlays do not authorize writes).

### Auth

- Desktop ↔ local Node: **local token** stored in the **OS keychain** (never logged, never copied into crash reports).
- Desktop ↔ Server: normal hosted session (cookies / device auth as Server defines).
- When Node is down: keep Server session; hide or disable Node-only actions.

## CLI / Node packaging

Default desktop installer **bundles** the `pharos` CLI and Node (one Rust binary family, Docker Desktop style).

- Installs Node as a **system background service**:
  - macOS: `launchd` LaunchAgent
  - Windows: Service / scheduled task
  - Linux: `systemd --user` unit
- Auto-start at login, auto-restart on crash, **survives closing the desktop window**.
- Desktop window and terminal `pharos` both talk to the **same single Node**. Never run two Nodes. If a standalone Node is already installed and running, desktop **attaches** to it instead of starting its own.
- Standalone macOS Node installation uses `pharos-node setup`; see [Node installation](../node-installation.md). Linux service installation remains planned.
- **Tray / menu bar**: Node status, start/stop/restart, open desktop, open logs.
- **Updates**: desktop updater also updates bundled CLI/Node; refuse mismatched major protocol versions between desktop and Node until both are updated.

### First-run CLI (never silent)

Ordinary CLI commands never silently register services. An explicitly invoked Node installation/setup flow includes service startup and login auto-start by default; it does not ask a redundant second question about starting the Node. Authentication, machine enrollment and capability grants still require the user's participation.

### Node service owns cloud-to-local work

The **Node service** (not the interactive CLI) owns the long-lived Server connection and all cloud-to-local operations over it:

- Send to / start / stop local agent sessions (ACP, headless, or hooks)
- Relay Channel and cross-machine session messages
- Discover all local sessions and report status + context %
- Collect machine metrics (CPU, memory, disk, battery, network) for machine status and Super Agent placement

### Permission tiers

Each remote capability is **explicitly enabled locally** by the user (examples: “allow cloud to start sessions”, “allow resource metrics”). Unticked = disabled.

- Local **audit log** for sensitive operations
- One-click **kill switch** that disables all remote operations immediately

## Install and first-run flow

### Distribution channels

Deliver the simple curl and Homebrew Node paths first, without waiting for the desktop shell or native installers. All three remain supported target channels. Do **not** target `homebrew-core` now; Winget / Scoop may come later. Current macOS commands are in [Node installation](../node-installation.md); native desktop installers remain planned.

| Channel | Notes |
| --- | --- |
| curl one-liner | `Scripts/install.sh` — **verify checksum + signature**, install, then onboard and start/register the persistent Node service by default. Interactive prompts use the terminal, not piped script stdin. |
| Own Homebrew tap | Repo `homebrew-pharos`; `brew install baixianger/pharos/pharos`, then one explicit setup entry point for onboarding and service startup through `brew services`. No login or service-start side effects in Formula `post_install`. |
| Native desktop installers | `.pkg`/`.dmg`, `.msi`, `.deb`/`.rpm` register the service on install. |

The setup flow reuses one existing Node identity/service, starts the local runtime and outbound connection, and enables login auto-start, crash recovery and reconnect. It succeeds only when the local service is alive **and** the Server sees an authenticated connection with fresh heartbeats. Closing the terminal must not stop it. Incomplete authentication is reported as pending; capabilities remain opt-in. User services do not promise operation after logout. Status, stop and uninstall must be available; uninstalling the service preserves identity, journals and user data. See ADR-0023 §7 for the accepted boundary.

### Release requirements (signing — all shipped artifacts)

Nothing is published unsigned. Release CI must produce and verify:

| Platform | Requirement |
| --- | --- |
| macOS | Apple Developer ID signing **and** notarization for binaries, `.pkg`/`.dmg`, and Homebrew tap bottles |
| Windows | Authenticode code signing (`.msi` / binaries) |
| Linux | Packages (`.deb`/`.rpm` and tarball artifacts) **GPG-signed** |
| install.sh | Verifies **checksum + signature** before install / `pharos-node setup` |

#### macOS signing and notarization (design)

Owner already holds a paid **Apple Developer Program** membership. The macOS Core signing/notarization path is implemented by `Scripts/sign_core_release.py`; desktop/native installer packaging remains planned:

- **Certificates:** **Developer ID Application** (sign Mach-O binaries / app bundles / bottles that Gatekeeper checks as code) and **Developer ID Installer** (sign `.pkg`). Never use App Store distribution certs for these channels.
- **Notarization:** `notarytool` submit with an **App Store Connect API key** (Issuer ID + Key ID + `.p8`), then staple tickets on `.dmg`/`.pkg`/app where applicable.
- **Secrets:** certs, private keys, and the ASC API `.p8` live only in the **central credential registry**, with scoped private working copies or **CI encrypted secrets**; Keychain import is optional. Never commit them, never print them in logs or CI output, never embed them in install scripts.
- **Local builds:** ad-hoc or unsigned is fine for dev; release artifacts must go through the signed+notarized path above before any of the three channels publishes them.

### After the service starts

1. Onboarding: sign in / enroll with the Server.
2. **Capability checklist** (permission tiers): user explicitly ticks each capability; unticked stays disabled.
3. OS-level permissions (macOS Full Disk Access, Accessibility, Screen Recording, etc.) **cannot** be granted programmatically. The app cannot write itself into the TCC list or turn the toggle on. Prompt at first use of that capability, not from Super Agent `operate_desktop`.

   **macOS Screen Recording and Accessibility for the deployed Node** (direction from 2026-12-01; not implemented):

   - Today the debug Node inherits the launching Terminal’s Screen Recording grant. That is acceptable only as a temporary test. See [cli-daemon, Desktop control](../cli-daemon.md#desktop-control).
   - Deployed Node is a Developer ID signed app with a stable bundle ID. It is the responsible parent that starts `agent-desktop`. macOS should then attribute Screen Recording and Accessibility to that Node app, not to Terminal. `agent-desktop` as a child of that app should not need its own row.
   - If some other app or a terminal still launches the Node, the grant may land on that launcher instead. LaunchAgent / the signed app must be the responsible process.
   - Node itself requests the permission the first time desktop control needs it (`CGRequestScreenCaptureAccess` / the Accessibility prompt option, or the equivalent agent-desktop request from the Node process — not through `operate_desktop`, which rejects `--request` and `--guide`).
   - On **macOS 27.2**, an app that calls `CGRequestScreenCaptureAccess()` is expected to get a system prompt and to appear in System Settings → Privacy & Security → Screen & System Audio Recording, toggle **off**. The user only turns the toggle on. Do not send them to the + button as the primary path.
   - On **macOS 27.3 beta 2**, reports say that call shows no prompt and does not add the app to the list. The user has to click **+** under Screen & System Audio Recording (not “System Audio Recording Only”) and choose the Node app. Dragging into the pane may not work. Detect the OS version and, on that behavior, show a guide that names the exact + and the app to choose.
   - Accessibility on macOS 27 may be listed as Device Control and Data Access. Same rule: request, then the user enables; do not assume a row always appears.
   - Ad-hoc or unsigned local builds must not be the thing the user adds to the list.
4. **Headless** machines: same flow as interactive terminal prompts, plus **non-interactive flags** for automation (explicit opt-in per capability).
5. **Uninstall** cleanly removes the service units and leaves no orphan LaunchAgent/systemd/Windows service.

## Non-goals (this design)

- Requiring the desktop UI before standalone Node installation can ship.
- Embedding a second copy of Node inside the WebView process.
- Letting the web UI talk to arbitrary remote Nodes without Server mediation.
