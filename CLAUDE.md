# CLAUDE.md — Pharos

A **personal** workspace for coding agents across machines.
**Personal project — never put company identity anywhere.**

## Identity & conventions
- Bundle ID prefix `me.pai` → app ids under **`me.pai.pharos`**. Never reuse a company/employer bundle prefix.
- Copyright: **`© 2026 Pai`**.
- Git author: **`Pai <baixianger@gmail.com>`** (set in the repo's local git config).

## Layout (current architecture)
- `rust/` — Server, Node, CLI, protocol, adapters.
- `apps/web` — Web UI.
- `apps/ios` — iOS client (`docs/ios/`).
- Future desktop: Tauri — `docs/desktop/design.md`, ADR-0023.
- OpenAPI: `contracts/openapi/` via `Scripts/export_openapi.sh`.

Legacy Swift macOS app / SwiftPM / old `ios/` mesh client removed 2026-11-29
(`docs/cleanup/legacy-removal-2026-11-29.md`).

## Build / run
- `cargo build --locked --manifest-path rust/Cargo.toml -p pharos-cli`
- `cd apps/web && npm ci && npm test && npm run build`
