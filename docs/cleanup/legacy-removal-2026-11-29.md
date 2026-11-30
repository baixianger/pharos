---
summary: Retired Swift clients and superseded web demo shells are removed; Rust and the current production web shell remain authoritative.
---

# Legacy removal inventory — 2026-11-29

Architecture target: **Rust Server + Node** (`rust/`), **apps/web**, **apps/ios**, future **apps/desktop** (Tauri). Owner approved removing clients and UI superseded by that stack.

Legend: **DELETE** / **DELETED** · **KEEP** · **MOVED**.

---

## 1. Old Swift macOS app + kit

| Path | Replaced by | References | Decision |
| --- | --- | --- | --- |
| `Sources/Pharos/` | Future `apps/desktop` (Tauri + apps/web); interim use apps/web | packaging scripts | **DELETED** |
| `Sources/PharosClientKit/` | Generated OpenAPI clients (`apps/ios` PharosAPI; future desktop) | — | **DELETED** |
| `Sources/PharosWidget/` | Not in current architecture | — | **DELETED** |
| `Package.swift`, `Package.resolved` | N/A | — | **DELETED** |
| `Tests/PharosTests/`, `Tests/PharosClientKitTests/` | apps/web + apps/ios tests | — | **DELETED** |
| `Scripts/package_app.sh`, `Scripts/dev.sh`, `Scripts/make_icns.sh` | Future desktop packaging (docs/desktop) | leftover mac scripts may remain | **DELETED** (package_app) / leftovers audited separately |
| `assets/` (icons, dmg backgrounds) | May reuse for desktop branding | packaging scripts | **KEEP pending owner** |

## 2. Old iOS app (mesh / SSH)

| Path | Replaced by | References | Decision |
| --- | --- | --- | --- |
| `ios/` (PharosMobile, …) | `apps/ios/` + `docs/ios/` (iOS Cursor) | — | **DELETED** |
| `apps/ios/`, `docs/ios/` | Current | — | **KEEP** (do not touch beyond README legacy refs) |

## 3. Old local web UI → apps/web (follow-up pass)

| Path | Replaced by | References | Decision |
| --- | --- | --- | --- |
| `webui/` hand-written (`app.js`, `workspace.js`, …) | `apps/web` | removed | **DELETED** |
| `webui/vendor/dsh/` | `apps/web/vendor/dsh/` | CI, Server Dockerfile, `Scripts/verify_dsh_vendor.mjs` | **MOVED** |
| `webui-build/` | `apps/web/dsh-session-build/` | CI, Server image, synthetic fixture | **MOVED** |
| `Tests/WebCanvas/` | `Tests/dsh-session/dsh-vendor.test.mjs` (+ apps/web vitest) | dead Sources/webui tests removed | **DELETED** (vendor test **MOVED**) |
| `Scripts/sync-webcanvas.sh` | — | Sources gone | **DELETED** |
| `Scripts/verify_dsh_vendor.mjs` | Still needed | default path `apps/web/vendor/dsh` | **KEEP** |
| `Packaging/` (`iroh-linux.pc`, empty debian) | Unused by Docker/CI/Scripts | none live | **DELETED** |
| `integrations/` | Claude MCP channel + DSH Cordis plugin + shared JS | `Scripts/e2e/dsh_e2e.sh`, research docs, adapter notes | **KEEP** (not Packaging-only) |

## 4. Root misc

| Path | Replaced by | References | Decision |
| --- | --- | --- | --- |
| Root `fastlane/`, `Gemfile` | — | — | **DELETED** (earlier) |
| `site/` | — | — | **DELETED** (earlier) |
| `Dockerfile.mesh-linux` | Still builds `pharos-cli` Linux release | CI linux job | **KEEP** |
| `DESIGN.md` | Stub → Server+Node / apps | README | **REWRITE** (earlier) |

## 5. Rust / Node

| Path | Notes | Decision |
| --- | --- | --- |
| `pharos-web` | Static root: `apps/web/dist` or `PHAROS_WEBUI_DIR`; tests use `testdata/static` | **KEEP** |
| `pharos-store-schema::WEBUI_DIR` | Now `"apps/web/dist"` | **UPDATED** |
| Other `pharos-*` crates | Server/Node/protocol | **KEEP** |

## 6. Doc / CI updates this pass

- Relocate dsh-session build + vendor under `apps/web/`.
- Update `.github/workflows/ci.yml`, `server-image.yml`, `Deploy/pharos-server/{Dockerfile,Dockerfile.web-overlay,package_source.py,test_package_source.py}`.
- Delete root `webui/`, `Packaging/`, leftover `Tests/WebCanvas/`.
- Keep `integrations/` (plugin/channel trees).

## 7. Follow-ups for owner

1. Decide fate of leftover mac packaging scripts (`make_dmg.sh`, `sign-and-notarize.sh`, `launch.sh`, `compile_and_run.sh`, `release.sh`, retired `ci_release_artifact.py`).
2. Decide fate of `assets/` and whether `integrations/*` moves under `tools/` or vendor trees later.
3. Desktop Tauri packaging when `apps/desktop` lands (`docs/desktop/`).


## 2026-11-30 web follow-up

Removed the unreferenced `apps/web/src/components/` demo shells: `app-sidebar`, `app-sidebar-07`, `chart-result`, `nav-actions`, `nav-favorites`, `nav-main`, `nav-projects`, `nav-secondary`, `nav-user`, `nav-workspaces`, `settings-dialog`, and `team-switcher` (`.tsx`). Removed unused Machine frame/metric re-export aliases. A TypeScript import graph rooted at `src/main.tsx` confirmed these had no production reachability; no associated tests or CSS existed.

Removed `apps/web/registry-blocks/` upstream source snapshots and unused sidebar/signup demos. The two live adapted flows moved to `src/features/login-form.tsx` and `settings-dialog.tsx`. Shared styling now lives only in `src/components/ui/`; the former `components/frame/` primitives moved there. Fixture and UI reference routes use the current production workspace shell, avoiding the fallback icon rail.

## 2026-11-30 verification fixture removal

Deleted `/dev-sessions-table`, `apps/web/src/dev/machine-sessions-fixture*`, hosted fixture data/middleware and fixture-only tests. Vite no longer mounts a fixture API; production routing no longer imports the fixture page. `/dev-ui-reference` remains the shared-component catalogue with static example props, not a machine-data source. Machine verification uses the real Node/Server stack.
