---
summary: Pharos provides one Rust daemon per machine and a shared CLI/API/Core for Machines, Sessions, Channels and child Threads; current setup, provider coverage and evidence are linked here.
---

# Pharos

A personal workspace for coding agents across your machines. The Rust Core owns Machines, Sessions, Channels and child Threads. Agents use `pharos`; **apps/web** and **apps/ios** are human clients of the same Core (future desktop: Tauri — `docs/desktop/`).

Run one Pharos daemon per machine with `pharos serve`. The first-version Swift Broker/Node roles, direct-store `pharos mesh` commands, the SwiftPM macOS app (`Sources/`), and the old mesh iOS app (`ios/`) are retired; see `docs/cleanup/legacy-removal-2026-11-29.md`.

## Start here

| Need | Current source |
|---|---|
| Install the macOS Node and background service | [Node installation](docs/node-installation.md) |
| Build, package and inspect headless Mac/Linux releases | [Headless releases](docs/HEADLESS-RELEASE.md) |
| Run the daemon, pair machines and inspect routes | [CLI and daemon](docs/cli-daemon.md) |
| API and scoped context/reply contracts | [Client API](docs/CLIENT-API.md) |
| Which module implements a feature and what it reuses | [Component register](docs/components.md) |
| Provider/version/transport support and regression checks | [Provider support](docs/providers/SUPPORT-AUDIT.md) |
| Cross-machine acceptance, failures and limitations | [Compatibility and evidence](docs/CROSS-DEVICE-COMPATIBILITY.md) |
| Channel main stream and child Thread model | [Collaboration design](docs/2026-11-17_channel-thread-design.md) |
| Persistent logical-machine identity after snapshot recovery | [Identity decision](docs/2026-11-21_node-ownership-fencing-proposal.md) |

## CLI / API / Core

Install the `pharos` CLI once for `pharos serve`, `pharos serve --role node`, `pharos node connect`, and `pharos node-worker`. The daemon serves API and WebSocket traffic. Server serves the product Web UI. The [S4 static UI archive](archive/pharos-web-s4/) preserves the former Node-local UI.

```sh
cargo build --locked --release --manifest-path rust/Cargo.toml -p pharos-cli
rust/target/release/pharos --help
```

Before a deployment, preserve the existing data directory and identity, retain a rollback binary, and obtain the private owner-token file through the credential registry. Start only when no other Pharos daemon is running on the host:

```sh
pharos serve --data-dir /absolute/persisted/pharos-data \
  --owner-token-file /absolute/private/owner-token \
  --session-adapter auto
```

CLI and API requests route to the paired owning machine. Discovery preserves provider/native identity and distinguishes historical Sessions from live control capability. Offline nodes retain timestamped snapshots and pairing; actions fail explicitly while unreachable. Supported recovery retains native Session identity. An unknown action outcome must not be blindly replayed.

Channel membership and child Thread authority are separate from machine pairing. Only the current addressed message is delivered; agents fetch context on demand and explicitly reply through authorized CLI/API commands. AI summaries preserve the source messages but can be inaccurate and never establish an execution receipt or authorization.

Actual LAN TCP, Tailscale TCP and Iroh paths have bounded real-machine evidence. Automatic switching between TCP and Iroh is not implemented. See the compatibility table for tested versions and retained cancellation/stall failures; successful examples do not imply every provider or release is verified.

## Checks

The provider regression runner selects the affected provider, transport and capability. List actual registered checks before choosing a run:

```sh
python3 Scripts/provider-regression.py list
cargo test --locked --manifest-path rust/Cargo.toml -p pharos-hitl --test provider_matrix_doc
```

Release archives have per-file manifests and checksums; packaging does not install or restart services. Runtime smoke tests, provider completion and cross-machine acceptance are distinct evidence levels. The daemon writes errors to stderr; a supervisor must retain and rotate logs. No unified crash-report upload service is currently included.

## Human interfaces and historical records

Current human clients: [apps/web](apps/web), [apps/ios](apps/ios). Desktop (Tauri) is designed in [docs/desktop/design.md](docs/desktop/design.md). Root [DESIGN.md](DESIGN.md) is a short historical stub only — do not revive the Node-local / WKWebView mac shell.

Old implementation handoffs, wiring snippets and migration drill reports are retired records. Their entry paths point to current contracts; original text remains in Git history and local archives. ADRs retain decision rationale and explicitly mark superseded backend instructions. Current work records and evidence belong under ignored `internal/`, not the durable setup documents.

Personal project. Bundle ID `me.pai.pharos`. Copyright © 2026 Pai. [MIT license](LICENSE).
