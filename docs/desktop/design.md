# Desktop client design

Status: **proposal** (see [ADR-0023](../adr/0023-desktop-client-and-local-first-data-routing.md)). Not implemented.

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
- **CLI-only** install remains supported for servers / headless Linux / CI (`pharos node install-service` with the same unit templates).
- **Tray / menu bar**: Node status, start/stop/restart, open desktop, open logs.
- **Updates**: desktop updater also updates bundled CLI/Node; refuse mismatched major protocol versions between desktop and Node until both are updated.

## Non-goals (this design)

- Replacing the macOS Swift app overnight (phased).
- Embedding a second copy of Node inside the WebView process.
- Letting the web UI talk to arbitrary remote Nodes without Server mediation.
