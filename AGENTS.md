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
- Rust: `cargo build --locked --manifest-path rust/Cargo.toml -p pharos-cli`
- Web: `cd apps/web && npm ci && npm test && npm run build`
- OpenAPI: `Scripts/export_openapi.sh` (and `--check`); see `docs/api/openapi-workflow.md`.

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
