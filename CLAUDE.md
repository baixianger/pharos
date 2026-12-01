# CLAUDE.md — Pharos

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

## Layout (current architecture)
- `rust/` — Server, Node, CLI, protocol, adapters.
- `apps/web` — Web UI.
- `apps/ios` — iOS client (`docs/ios/`).
- Future desktop: Tauri — `docs/desktop/design.md`, ADR-0023.
- OpenAPI: `contracts/openapi/` via `Scripts/export_openapi.sh`.

Legacy Swift macOS app / SwiftPM / old `ios/` mesh client removed 2026-11-29
(`docs/cleanup/legacy-removal-2026-11-29.md`).

## Build / run

Install the `pharos` CLI once for `pharos serve`, `pharos serve --role node`, `pharos node connect`, and `pharos node-worker`. The daemon serves API/WS. Server serves the product Web UI. The former S4 UI is archived at [archive/pharos-web-s4](archive/pharos-web-s4/).
- `cargo build --locked --manifest-path rust/Cargo.toml -p pharos-cli`
- `cd apps/web && npm ci && npm test && npm run build`
