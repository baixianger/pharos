---
summary: 2026-11-14：P7（4eae375）、P12（8a87c85）与默认端口 18790（09e8d8e）已合入 main；完成静态 review 与两项 P0 修复（4bff6e4、9d611ef）、移除 8 个未挂载旧 SwiftUI 视图（5492cc4），并清理全部次级 worktree 与编译产物；下一步按 docs/2026-11-13_next-phases-handoff.md 推进 P13→P14→P8→P9→P10→P11。
---
# 活跃任务交接

**STATUS: MAIN-CONSOLIDATED + REVIEW-FIXES-DONE**

## 当前状态

| 项 | 值 |
|---|---|
| `main` | 基于 `5492cc4`（含本交接提交共领先 `origin/main` `dece319` 63 个提交），**未推送** |
| worktree | 仅主仓库 `~/personal/pharos`（`~/personal/pharos-wt` 及 14 个次级 worktree 已清理） |
| 证据 | `~/personal/pharos-evidence/2026-11-13_dsh-right-panel/`（166 MB） |
| 下一步计划 | **[docs/2026-11-13_next-phases-handoff.md](2026-11-13_next-phases-handoff.md)**（给接手 agent 的完整说明） |

## 本次变更（2026-11-14）

1. **分支收拢到 `main`**：`rust/sidebar-p7-p12`（P7 `4eae375` + P12 `8a87c85`）与 `rust/default-port-18790`（`09e8d8e`）已 cherry-pick 合入 `main`；未推送。
2. **修复 P0-1（无 `node_modules` 测试断裂）**（`4bff6e4`）：将 `webui-build/src/pharos-host/pharos-right-panel.js` 中纯右栏计划与能力判定函数拆到零依赖模块 `right-panel-plan.js`，`Tests/WebCanvas/right-panel.test.mjs` 改为直接导入后者，清理 `webui-build/node_modules` 后 `node --test` 仍可 151/151 全绿。
3. **修复 P0-2（Phase-2 建会话 ingest 竞态）**（`9d611ef`）：`RealSessionService::drain_surface_ingest` 在 `hub.ingest` 前对已注册会话调用幂等 `open_surface_session`，并在 `start_session`/`create_session` 返回前立即排空首帧 ingest；新增单元测试 `drain_surface_ingest_opens_known_session_before_ingesting` 覆盖。
4. **清理废弃 SwiftUI 视图**（`5492cc4`）：移除 `Sources/Pharos/UI/Canvas` 与 `Details` 下 8 个已不再挂载的旧原生视图文件（保留 `NavigationRosterView.swift` 及 `NavigationTab`），同步更新 `ArchitectureBoundaryClientKitTests`。
5. **环境与产物清理**：终止残留孤儿进程（泄露的 `ssh -L .../codex.sock` 隧道、旧 worktree 测试进程），移除全部 14 个次级 worktree 与 `~/personal/pharos-wt`，清理 `.build/`、`.swiftpm/`、`Package.resolved`、`rust/target/`、`Pharos.app`、`Icon.icns`。

## 门禁（已验证）

- `./Scripts/sync-webcanvas.sh` + `diff -r webui Sources/Pharos/Resources/WebCanvas`：字节级一致；
- `node --test Tests/WebCanvas/*.test.mjs`：151/151 绿（无 `node_modules`）；
- `swift test`：`PharosTests` 60/60 绿（含 4 个 WKWebView 端口测试），`PharosClientKitTests` 58 个中 56 过、2 个 live-smoke 在无服务端时按预期跳过；
- `cargo fmt --all -- --check`、`cargo test -p pharos-web --test asset_sync`（1/1）、`cargo test -p pharos-http --lib real_session::tests::`（11/11）：全绿。

## 未决 / 需要用户拍板

- 是否把 `main` 领先 `origin/main` 的提交推到 GitHub（现在只在本地）。
- 已文档化、暂不修的差异：右栏宽度 480 px vs 真 dsh 648 px（Pharos 自有左侧栏导致）。
