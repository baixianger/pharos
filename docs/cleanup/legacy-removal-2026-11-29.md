# Legacy removal inventory — 2026-11-29

Architecture target: **Rust Server + Node** (`rust/`), **apps/web**, **apps/ios**, future **apps/desktop** (Tauri). Owner approved removing clients and UI superseded by that stack.

Legend: **DELETE** this pass · **KEEP pending owner** (still referenced or unclear).

---

## 1. Old Swift macOS app + kit

| Path | Replaced by | References | Decision |
| --- | --- | --- | --- |
| `Sources/Pharos/` | Future `apps/desktop` (Tauri + apps/web); interim use apps/web | `Package.swift`, `Scripts/package_app.sh`, `AGENTS.md`, `CLAUDE.md`, `README.md`, macOS CI `swift build` | **DELETE** |
| `Sources/PharosClientKit/` | Generated OpenAPI clients (`apps/ios` PharosAPI; future desktop) | `Package.swift`, `Tests/PharosClientKitTests` | **DELETE** |
| `Sources/PharosWidget/` | Not in current architecture | `Package.swift`, packaging | **DELETE** |
| `Package.swift`, `Package.resolved` | N/A once Sources gone | SwiftPM / CI | **DELETED** (`Package.resolved` was untracked remnant; removed 2026-11-29 follow-up) |
| `Tests/PharosTests/`, `Tests/PharosClientKitTests/` | apps/web + apps/ios tests | `swift test` CI | **DELETE** |
| `Scripts/package_app.sh`, `Scripts/dev.sh`, `Scripts/make_icns.sh` | Future desktop packaging (docs/desktop) | AGENTS, CLI path tests | **DELETE** |
| `Tests/CLI/InstallerHarness.swift`, `run_installer_acceptance.sh`, `test_package_helper_paths.sh` | CLI-only / future desktop installer | package_app.sh | **DELETE** |
| `assets/` (icons, dmg backgrounds) | May reuse for desktop branding | packaging scripts | **KEEP pending owner** |

## 2. Old iOS app (mesh / SSH)

| Path | Replaced by | References | Decision |
| --- | --- | --- | --- |
| `ios/` (PharosMobile, xcodeproj, tests, Scripts, project.yml) | `apps/ios/` + `docs/ios/` (iOS Cursor) | Root CI `ios` job, `ios/Gemfile` | **DELETE** |
| `ios/fastlane/`, `ios/Gemfile` | N/A with ios/ | Only old mobile | **DELETE** (with `ios/`) |
| `apps/ios/`, `docs/ios/` | Current | — | **KEEP** (do not touch beyond README legacy refs) |

## 3. Old local web UI

| Path | Replaced by | References | Decision |
| --- | --- | --- | --- |
| `webui/` hand-written (`app.js`, `workspace.js`, …) | `apps/web` | Historically synced to Swift WebCanvas; `pharos-web` still resolves `webui/` for static E2E | **KEEP pending owner** |
| `webui/vendor/dsh/` | Still embedded Session vendor for apps/web isolated build | `apps/web` CI, `Scripts/verify_dsh_vendor.mjs`, `webui-build` | **KEEP pending owner** |
| `webui-build/` | Partial: host gateway / isolated-session still used by apps/web CI | `.github/workflows/ci.yml` web job, `server-image.yml` paths | **KEEP pending owner** |
| `Tests/WebCanvas/` | apps/web tests (partial overlap) | CI `dsh-vendor.test.mjs` | **KEEP pending owner** |
| `Scripts/sync-webcanvas.sh` | Was Swift WebCanvas mirror | Sources WebCanvas | **DELETE** (Sources gone) |
| `Scripts/verify_dsh_vendor.mjs` | Still needed while vendor lives under webui | apps/web CI | **KEEP** |

## 4. Root misc

| Path | Replaced by | References | Decision |
| --- | --- | --- | --- |
| Root `fastlane/`, `Gemfile`, `Gemfile.lock` | Only Fastlane for old Apple apps | macOS/iOS packaging | **DELETE** |
| `site/` | Old macOS/iOS landing (`me.pai.pharos` / `.mobile` mesh) | Deploy notes for impai.me | **DELETE** |
| `dsh-plugin-pharos.MOVED.md` | Pointer only | None | **DELETE** |
| `.agy-tasks/` | Old agent task plan | None in CI | **DELETE** |
| `Dockerfile.mesh-linux` | Still builds `pharos-cli` Linux release | CI linux job, `Scripts/build_linux_artifacts.sh` | **KEEP** |
| `Packaging/` (debian plugins, `iroh-linux.pc`) | Unclear vs current Server image / plugins | Smoke mesh scripts may use iroh pc | **KEEP pending owner** |
| `integrations/` | Plugin packaging shared trees | Packaging/debian | **KEEP pending owner** |
| `DESIGN.md` | Stub pointing at Server+Node / apps/web / apps/ios / desktop Tauri | README | **REWRITE** (abandoned SwiftUI+WKWebView body removed 2026-11-29 follow-up) |

## 5. Rust / Node “legacy-only” crates

| Path | Notes | Decision |
| --- | --- | --- |
| `pharos-mesh`, `pharos-iroh` | Still used by Node / pairing / outbound paths | **KEEP** |
| `pharos-web` | Daemon/static host; still expects `webui/` for some tests | **KEEP pending owner** (migrate static root to apps/web dist later) |
| Other `pharos-*` crates | Server/Node/protocol | **KEEP** |

No Rust crate deleted in this pass.

## 6. Doc / CI updates this pass

- Rewrite `AGENTS.md` / `CLAUDE.md` for Server+Node + apps layout (drop SwiftPM packaging).
- `README.md`: drop SwiftPM as current human client; point at apps/web, apps/ios, docs/desktop.
- `IMPLEMENTATION_NOTES.md`: short note that Swift desktop/client kit removed.
- `.github/workflows/ci.yml`: drop `swift build` / `swift test` and the legacy `ios` (PharosMobile) job; leave apps/web + webui-build steps until webui migration.
- `apps/ios/README.md`: note legacy `ios/` removed.
- `pharos-web` `tests/asset_sync.rs`: no longer compares Swift WebCanvas; asserts `webui/` still present.

## 7. Follow-ups for owner

1. Relocate `webui/vendor/dsh` (+ isolated build) under `apps/web` (or `third_party/dsh`), then delete remaining `webui/` / trim `webui-build`.
2. Point `pharos-web` static root at `apps/web/dist` (or Server host static) and drop webui E2E dependency.
3. Decide fate of `assets/`, `Packaging/`, `integrations/`, root `DESIGN.md`.
