---
summary: Choose Web-independent or Node/Server integration development for the task; local backend deployment is supported, and runtime acceptance uses real processes and data.
---

# AGENTS.md — Pharos

A **personal** workspace for coding agents across machines.
**Personal project — never put company identity anywhere.**

## Identity & conventions
- Bundle ID prefix `me.pai` → app ids under **`me.pai.pharos`**. Never reuse a company/employer bundle prefix.
- Copyright: **`© 2026 Pai`**.
- Git author: **`Pai <baixianger@gmail.com>`** (set in the repo's local git config).

## UI copy (hard rule)
Web UI must stay **label-dense, not prose-dense**.
- Section titles / control labels / status chips / empty-state titles only.
- **No** CardDescription-style subtitles, helper paragraphs, or “what this is / what you should do” coaching copy (e.g. “Hosts that carry this project’s known locations…”, “Reserved for…”, “Add locations or connect…”).
- Empty / error states: one short title (and a control if needed). No explanatory essay.
- Prefer showing the data (or nothing) over narrating the UI.
- **No card abuse**: default to flat sections/lists; cards only when they wrap a real interaction. Borders/shadows that aren’t needed for interaction → remove.

## Shared UI components (hard rule)
- Reusable UI pieces (frames, card grids, metric bars, status dots/badges, table shells, tabs, etc.) live in **one UI directory** (`apps/web/src/components/ui/`), which is the single style reference: its README lists every component, its variants and props.
- Visual tokens (border colour/width, radius, spacing) are defined **once** (Tailwind theme / CSS vars), not per page.
- Pages **compose** these components; no page-local copies or re-styling. A new pattern needed by a page gets extracted there first, then used.
- Component styles (e.g. card styles) are named **variants** of one component, stored centrally; pages pick a variant instead of restyling. New styles are added as new variants there.
- Primitives are **Base UI** (`@base-ui/react`, shadcn `base-*` style). Never add Radix (`radix-ui` / `@radix-ui/*`).
- Third-party blocks (shadcn.io etc.) are references only: rebuild them as our own components here; never commit copied source.

## Layout (current architecture)
- `rust/` — Server, Node, CLI, protocol, adapters (source of truth for Core).
- `apps/web` — Web UI (human client of Server/Node OpenAPI).
- `apps/ios` — iOS client (Server-oriented; see `docs/ios/`). Owned by the iOS Cursor.
- Future: `apps/desktop` (Tauri wrapping apps/web) — see `docs/desktop/design.md` and ADR-0023.
- `contracts/openapi/` — committed OpenAPI snapshots from Rust exporters.

Legacy Swift macOS (`Sources/`), old mesh iOS (`ios/`), and SwiftPM packaging were removed 2026-11-29; inventory in `docs/cleanup/legacy-removal-2026-11-29.md`.

## Build / run

Install the `pharos` CLI once for `pharos serve`, `pharos serve --role node`, `pharos node connect`, and `pharos node-worker`. The daemon serves API/WS. Server serves the product Web UI. The former S4 UI is archived at [archive/pharos-web-s4](archive/pharos-web-s4/).
- Rust: `cargo build --locked --manifest-path rust/Cargo.toml -p pharos-cli`
- Web: `cd apps/web && npm ci && npm test && npm run build`
- OpenAPI: `Scripts/export_openapi.sh` (and `--check`); see `docs/api/openapi-workflow.md`.


## Development modes

Choose the mode for the component being developed and state it at the start of the task. The Web-independent configuration applies to Web-only work; Node/Server work can use a local integration stack.

### Web-independent development

- Run only Web in development mode: `PATH=/opt/homebrew/bin:$PATH npm run dev` in `apps/web`, then open **http://127.0.0.1:5173**. Source edits update the page immediately; frontend-only work requires no publication or deployment to the Server machine.
- Use the existing deployed Server at **https://pharos.constpi.com**, with Nodes using their normal installed background services and enrolled into that same Server/workspace. Vite forwards `/auth` and `/api`, including API WebSockets, to it. Sign in with the real workspace account. API writes affect that workspace. Node installation: [docs/node-installation.md](docs/node-installation.md).
- Keep Server and Node on their existing deployments while changing Web. Replacing them with a local backend changes the task to integration development; it is not the Web-independent setup.

### Node/Server integration development

- **Server and Node may both be deployed on this same Mac** for local compilation, debugging and integration testing. A local deployment of the actual binaries is a valid real runtime. Publishing or deploying to the public Server is not a prerequisite for testing backend changes.
- Build the changed Rust targets (`pharos-cli` for Node; `pharos-server-host` for Server), restart the relevant local services, and reconnect Node to that local Server. Web can be built and served by the local Server for integration checks. Use the active stack's configured ports, data roots and identities; follow [local Server setup](docs/deployment/server-refactor.md). Prior `.tmp` status files are historical evidence, not proof a stack is running. Do not revive retired launchers or reuse retired device credentials.
- Verify the changed binary is the one running, Node is enrolled into the local Server/workspace, and the relevant APIs return fresh data. Public deployment and cross-machine acceptance are separate steps, performed when the task calls for them and with the required deployment authorization.

### Verification in either mode

- **Verify the data chain, not just HTTP200.** Check the intended Server/account/workspace, fresh Node heartbeat, actual Sessions and discovered project locations, and recent available samples for supported CPU/GPU/RAM/disk metrics. A local integration stack and an existing deployed stack are both valid; browser acceptance/screenshots use the actual APIs and data of the selected stack.
- Old machine registrations, empty snapshots, `no_report`, `unavailable`, `unknown` and stale data do not establish a working connection. Missing/unsupported metrics show "—"; report the boundary and any offline/absent Node. Distinguish discovered project locations from registered Projects. Mock/fixture tests establish their own test scope, not runtime acceptance.
- Verify hot updates in the browser after an actual source change when claiming live frontend editing. Preserve Host/Origin checks and TLS verification where applicable; local loopback Server setup uses its documented origin configuration. Never disable checks or change Tailscale configuration to make testing work.

### Agent execution

- Long agent CLI work (headless Codex/Cursor) runs inside **tmux** so the owner can attach (`tmux attach -t <session>`). Instructions, logs and REPORTs live in `.tmp/headless/` (not committed).
- Headless Codex here runs under a managed sandbox: it can edit code and run tests/builds, but Chromium launch and `git commit` (`.git/index.lock`) are denied. The supervising agent takes the screenshots and makes the local commit after verifying. No push without the owner's say-so.

## Standing TUI release authorization
- The owner authorizes proactive TUI releases once the agent is satisfied with the completed work and its verification. Commit, merge, push and run the existing client release pipeline as needed; no separate release confirmation is required each time. This is the TUI-specific exception to the general push-confirmation rule above.
- Preserve the user's installation channel, directory, identity and background-service configuration. Report the published version and verified scope; incomplete or unverified capabilities must stay explicit. This authorization does not cover unrelated cloud deployments or destructive cleanup.

## Cron Routines timezone
- Fire times stay **UTC instants** (`next_run_at_ms`). A cron expression is wall-clock.
- Omit or empty `timezone`, or patch it to `null` / `""`, means `"UTC"` and the original UTC minute walker. Any other value must be a real IANA name; store it trimmed. Unknown names are HTTP 400.
- With an IANA timezone, recompute the next run from now on create, patch, and claim. Do not convert once at create and freeze a UTC cron.
- DST spring gap (local time does not exist): first valid local time **on that date** (02:30 → 03:00), not 03:30.
- DST fall overlap (local time occurs twice): fire only the earliest UTC occurrence.
- Use the relevant location or exchange zone (`America/New_York`, `Europe/Copenhagen`). Do not use fixed abbreviations like `EST` even if the tz database accepts them; they do not follow DST. POSIX offsets (`UTC-5`, `GMT+1`) are rejected.
- Do not put trading calendars, market status, or holidays in the scheduler. Only the `cron` trigger kind is consumed. Do not create a live Routine unless the owner asks.
- Code: `rust/crates/pharos-server/src/webhooks_store.rs` (`normalize_timezone`, `next_fire_ms_in_tz`); HTTP patch deserializer in `rust/crates/pharos-server-http/src/webhooks_manage.rs`.

## Vendor integration
When integrating any agent vendor (Claude Code, Codex, Cursor, Antigravity,
OpenCode, DeepSeek Harness, etc.) and something is unclear or breaks, always
check that vendor's latest source code and official docs first (not memory or
old notes). Start from `docs/research/vendor-integration/README.md` and the
per-vendor file; if the source/docs differ from the research note, trust the
source and update the research note with the date.

## OpenAPI
Rust exporters → committed `contracts/openapi/*.json`. After API changes run
`Scripts/export_openapi.sh` and commit; CI fails on drift. Full workflow:
`docs/api/openapi-workflow.md`. Opt-in hooks: `Scripts/install_openapi_git_hooks.sh`.
