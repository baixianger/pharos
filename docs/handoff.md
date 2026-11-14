---
summary: 2026-11-14：全部目标批次 G1（fdf2063）、G2（d973050）、G3（b5c64d3）、G4（44f3cf1）与 G5（Machines 标签页、Magpie 式只读增量会话发现、Rust 原生按机/按平台用量采集、与 AdLibitum 吸收后的 PharosWidget.appex 桌面组件）已全部实现并通过全量门禁与打包签名验证。
---
# 活跃任务交接

**STATUS: ALL-BATCHES-G1-TO-G5-DONE**

## 当前状态

| 项 | 值 |
|---|---|
| `main` | Batch G1 `fdf2063` → G2 `d973050` → G3 `b5c64d3` → G4 `44f3cf1` → G5（待本批最后本地提交，**均未推送 `origin`**） |
| 权威总目标 | **[docs/2026-11-14_pure-agent-workbench-goal.md](2026-11-14_pure-agent-workbench-goal.md)**（`G1` [DONE] → `G2` [DONE] → `G3` [DONE] → `G4` [DONE] → `G5` [DONE]） |
| worktree | 仅主仓库 `~/personal/pharos`（产物已清理，工作区干净） |
| 参考与证据 | `~/personal/pharos-evidence/2026-11-13_dsh-right-panel/REPORT.md`（§11/§12/§17）、`~/personal/adlibitum`（Widget / Snapshot schema 参考） |

## 目标队列（全部完成：`G1 → G2 → G3 → G4 → G5`）

1. **G1 — 死代码与项目管理清理（`DONE`，提交 `fdf2063`）**：删除 35 个遗留/Projects/MenuBarExtra Swift 文件及 2 个废弃测试，顶层导航统一为 `Sessions` / `Threads` / `Machines`。
2. **G2 — `blob-avatar@2.2.0` (MIT) 头像与表情系统 + Thread 堆叠动效 + App Icon（`DONE`，提交 `d973050`）**：移除 Grok Bot 头像资源，捆绑 MIT `blob-avatar@2.2.0`，完成 Threads 全员堆叠/悬停展开与窄栏微信 2×2 四宫格、6-blob App Icon 及第三方声明。
3. **G3 — `Sessions` 跨机直连、新建流与生命周期（`DONE`，提交 `b5c64d3`）**：跨机路由、P13/P14 会话生命周期（归档/恢复/删除/SQLite v2 `session_lifecycle` 墓碑与 `409 sessionActive` 确认）、P8 主机清单与 P9 目录/Worktree 新建流全量完成。
4. **G4 — `Threads` 群聊与一对一聊天（`DONE`，提交 `44f3cf1`）**：`human` 默认自动入群并去重、1-on-1 无 `@` 直回、群聊 `@mention`/`@all` 路由、WebUI 三态过滤与跨机建群弹窗、以及 Swift/Web 统一全员 `blob-avatar` 家族堆叠/微信四宫格渲染。
5. **G5 — `Machines` 标签页 + Magpie 式发现 + 原生用量 + 内置 Widget（`DONE`）**：
   - **SQLite / Protocol / Store（`pharos-store-schema`, `pharos-session`, `pharos-protocol`, `pharos-api`）**：新增 `discovered_sessions` 表（`source_path`, `size_bytes`, `mtime_secs` 增量缓存）与 `MachineUsageSnapshot` / `MachineProviderUsage` / `MachineUsageWindow` / `MachineSessionsResponse` 契约模型，`SessionSummary` 新增可选 `provenance` / `nativeId` / `resumeCommand` 字段。
   - **Magpie 式只读增量发现 & Rust 原生按机用量采集（`pharos-http/src/{machine_discovery.rs, hosts.rs, router.rs}`）**：仅扫描已知平台存储目录（Codex/Claude/Cursor/dsh/agy/OpenCode），绝不递归扫描 `$HOME` 或修改 vendor DB；尊重 `session_lifecycle` 删除墓碑、不可读目录上报 `staleProviders` / `inventoryStale`；合并 `live` / `discovered` / `both` 并输出 `resumeCommand`；暴露 `GET /api/v1/machines/{hostId}/usage` 与 `GET /api/v1/machines/{hostId}/sessions`，绝不泄漏凭证原值。
   - **WebUI `Machines` 标签页（`webui/{transport.js, workspace.js, workspace.css}` → `Sources/Pharos/Resources/WebCanvas/`）**：展示注册主机、每平台配额进度条（绿/橙/红三色阈值与 `03h`/`11d` 重置倒计时）、账号/Plan 与会话/Token 计数、陈旧警告横幅、`All`/`Live`/`Discovered` 过滤、历史会话一键显示 `resumeCommand`。
   - **Swift 客户端与嵌入式桌面组件（`Sources/PharosClientKit/`, `Sources/Pharos/`, `Sources/PharosWidget/`, `Package.swift`, `Scripts/package_app.sh`）**：新增 `QuotaSnapshot` / `QuotaSnapshotStore`（`getpwuid` 对齐 `~/Library/Application Support/Pharos/quota-snapshot.json`）与 `ClientHostDescriptor` / `ClientMachineUsageSnapshot` / `ClientMachineSessionsSnapshot`；`PharosMainShellView` 拉取主机/用量/会话、落盘 `quota-snapshot.json` 并调用 `WidgetCenter.shared.reloadAllTimelines()`；新建沙盒化 `PharosWidget.appex`（`me.pai.pharos.widget`，支持 Small/Medium/Large/ExtraLarge 四种桌面尺寸，无 MenuBarExtra），并由 `Scripts/package_app.sh` 嵌入 `Pharos.app/Contents/PlugIns/PharosWidget.appex` 并分别签名。

## Batch G5 实测门禁与打包验证结果

- `./Scripts/sync-webcanvas.sh && diff -r webui Sources/Pharos/Resources/WebCanvas`: byte-identical，diff 为空，exit 0
- `node --test Tests/WebCanvas/*.test.mjs`: **`159 passed, 0 failed`**
- `~/.cargo/bin/cargo fmt --manifest-path rust/Cargo.toml --all -- --check`: exit 0
- `~/.cargo/bin/cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings`: exit 0
- `~/.cargo/bin/cargo test --manifest-path rust/Cargo.toml --workspace`: **全部 workspace crate、集成测试与 doc-tests 通过（0 failures）**，其中重点套件：
  - `pharos-session`: lib `49` + 集成 `12`（含 `lifecycle_store` 与 `tombstone` 测试）
  - `pharos-http`: lib `118`（含 `incremental_discovery_caches_and_honors_tombstones_and_stale_dirs` 与 `machine_sessions_and_usage_endpoints`）+ `approvals_api` `9` + `real_state_http` `4` + `remote_sessions` `11` + `surface_api` `12` + `web_endpoints` `14`
  - `pharos-web`: lib `31` + `acceptance` `1` + `approvals_persistence` `2` + `asset_sync` `1` + `real_approvals` `2` + `real_sessions` `3` + `web_endpoints_e2e` `6`
- `swift build && swift test`:
  - `PharosTests.xctest`: **`57 executed, 0 failures`**（含 `MachineAndQuotaTests` 5 项测试）
  - `PharosClientKitTests.xctest`: **`59 executed, 2 skipped`**（`HttpPharosClientLiveSmokeTests` 因未设置 `PHAROS_SMOKE_BASE_URL` 跳过）, `0 failures`（含 `testFetchHostsMachineUsageAndMachineSessions`）
  - Swift Testing: `0 tests` (passed)
- `./Scripts/package_app.sh debug`: 成功生成 `Pharos.app` 与可执行扩展 `Pharos.app/Contents/PlugIns/PharosWidget.appex/Contents/MacOS/PharosWidget`；`plutil -lint .../Info.plist` OK；`codesign --verify --deep --strict --verbose=2 Pharos.app` 验证通过（`valid on disk` / `satisfies its Designated Requirement`），`PharosWidget.appex` entitlements 含 `com.apple.security.app-sandbox=true` 与只读 `/Library/Application Support/Pharos/`。

## 后续可继续事项（按需手动执行）

- **真实多机联调（需连接 `mac-mini` / `mac-air` / `grok-bot` 与桌面通知中心 WidgetKit 运行时）**：当前全量单测、HTTP 端到端测试、`swift test` 及 `.app`/`.appex` 深层签名校验均已完成；实际多机真机数据与系统桌面 Widget 画廊预览可按需运行 `./Scripts/dev.sh` 手动验证。
- **推送分支**：所有 G1–G5 提交仅保留在本地 `main`，未经用户明确授权未执行 `git push`。
