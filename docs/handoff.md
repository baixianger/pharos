---
summary: 2026-11-14：Batch G1（fdf2063）、G2（d973050）与 Batch G3（Sessions 跨机路由、P13/P14 会话生命周期归档/恢复/删除与 SQLite v2 存储、P8 主机与 Agent 清单、P9 目录/Worktree 新建流程、WebUI 与 Swift ClientKit 支持）全部完成并通过全量门禁；下一步推进 Batch G4（Threads 一对一与群聊 + 人类默认入群）。
---
# 活跃任务交接

**STATUS: G3-DONE-READY-FOR-G4**

## 当前状态

| 项 | 值 |
|---|---|
| `main` | Batch G1 提交 `fdf2063`，Batch G2 提交 `d973050`，Batch G3 完成全量门禁待本地提交（**未推送 `origin`**） |
| 权威总目标 | **[docs/2026-11-14_pure-agent-workbench-goal.md](2026-11-14_pure-agent-workbench-goal.md)**（`G1` [DONE] → `G2` [DONE] → `G3` [DONE] → `G4` → `G5`） |
| worktree | 仅主仓库 `~/personal/pharos` |
| 参考与证据 | `~/personal/pharos-evidence/2026-11-13_dsh-right-panel/REPORT.md`（§11/§12/§17）、`~/personal/adlibitum`（Widget / Snapshot schema 参考） |

## 目标队列（按顺序连续推进 `G1 → G2 → G3 → G4 → G5`）

1. **G1 — 死代码与项目管理清理（`DONE`，提交 `fdf2063`）**：已删掉 35 个遗留/Projects/MenuBarExtra Swift 文件及 2 个废弃 Swift 测试，顶层导航统一为 `Sessions` / `Threads` / `Machines`。
2. **G2 — `blob-avatar@2.2.0` (MIT) 头像与表情系统 + Thread 堆叠动效 + App Icon（`DONE`，提交 `d973050`）**：移除 Grok Bot 头像资源，捆绑 MIT `blob-avatar@2.2.0`，完成 Threads 全员堆叠/悬停展开与窄栏微信 2×2 四宫格、6-blob App Icon 及第三方声明。
3. **G3 — `Sessions` 跨机直连、新建流与生命周期（`DONE`）**：
   - **协议与持久化（P13/P14/P8/P9）**：新增 `pharos-protocol::{session_lifecycle, session_intent}`，`pharos-store-schema` 升至 `SCHEMA_VERSION = 2`（`session_lifecycle` 表），`pharos-session/src/lifecycle_store.rs` 实现归档/恢复/墓碑（tombstone）与幂等键持久化，跨 `pharos-session`、`host_bridge`、`remote`、`adapter-codex`、`pharos-adapter-dsh`、`pharos-replica` 与 `agent-runtime/mesh_bridge.rs` 统一支持。
   - **HTTP 路由与主机发现（P8/P9/P13/P14）**：新增 `pharos-http/src/hosts.rs`（`HostRegistry`、`/api/v1/hosts`、`/api/v1/hosts/{id}/agents` 60 秒 TTL 仅 stat 凭证存在性、`/fs`、`/fs/mkdir`、`/worktrees`）；`router.rs` / `web_routes.rs` 支持 `GET /api/v1/sessions?archived=false|true|all`、`POST /api/v1/sessions/{id}/archive`（运行中未传 `stopIfActive` 返回 `409 sessionActive`）、`POST /api/v1/sessions/{id}/restore`、`DELETE /api/v1/sessions/{id}`（彻底移除并写墓碑）及 `NewSessionIntent` 创建与 OpenAPI 契约一致性测试。
   - **WebUI & Swift ClientKit**：`webui/{transport.js, workspace.html, workspace.js, workspace.css}`（及同步的 `Sources/Pharos/Resources/WebCanvas/`）新增会话三态过滤（`Active`/`Archived`/`All`）、行内快捷归档/恢复与 `⋯` 溢出菜单（分割线后放破坏性 `Delete session…`）、`Archived` 徽章、6 秒可撤销底部 toast、`409 sessionActive` 与删除二次确认弹窗、`#new-session-modal`（主机 → Agent → 目录/Worktree）；`ClientSessionSummary` 与 `APISessionSummary` 新增可兼容解码字段 `archived` 与 `archivedAt`。
4. **G4 — `Threads` 群聊与一对一聊天（人类默认入群，下一步）**：
   - `rust/crates/pharos-thread` 与 `pharos-http` 在新建与加载 Thread 时自动将人类成员（`human`）作为默认参与者写入/补齐（若缺失则幂等补齐且去重）。
   - 验证 1-on-1（人 + 1 Agent）与群聊（人 + 多机/多 Agent `@mention` 协作）端到端发送、回执与流式更新。
   - 完善 WebUI Threads 列表、成员增删/展示、`human` 身份显示与“1 session = 1 blob”成员组视觉交互，补齐对应 Rust / WebCanvas / Swift 测试。
5. **G5 — `Machines` 标签页 + Magpie 式发现 + 原生用量 + 内置 Widget**：按 Magpie 只读增量发现每台机器的全部 Agent 会话，Rust 原生采集各机各平台用量，并吸收 `AdLibitum` 嵌入 `PharosWidget.appex`（无菜单栏图标）。

## Batch G3 实测门禁结果

- `./Scripts/sync-webcanvas.sh && diff -r webui Sources/Pharos/Resources/WebCanvas`: byte-identical，diff 为空，exit 0
- `node --test Tests/WebCanvas/*.test.mjs`: **`155 passed, 0 failed`**（较 G2 新增 `transport` 与 `workspace` 对会话三态过滤、生命周期菜单/弹窗/toast 与 New-Session 流程测试）
- `~/.cargo/bin/cargo fmt --manifest-path rust/Cargo.toml --all -- --check`: exit 0
- `~/.cargo/bin/cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings`: exit 0（含同步修复 Rust 1.99 clippy 告警 `large_enum_variant`、`needless_lifetimes`、`redundant_iter_cloned`、`sort_by_key`）
- `~/.cargo/bin/cargo test --manifest-path rust/Cargo.toml --workspace`: **全部 workspace crate、集成测试与 doc-tests 通过（0 failures）**，其中重点套件：
  - `pharos-protocol`: lib `28` + `session_surface_serde` `3` + `surface_capabilities_doc` `1`
  - `pharos-session`: lib `49` + `surface_ingest` `3` + `surface_replay` `9` + `surface_store` `12`
  - `pharos-http`: lib `114` + `approvals_api` `9` + `real_state_http` `4` + `remote_sessions` `11` + `surface_api` `12` + `web_endpoints` `14`
  - `pharos-mesh`: lib `1` + bin `2` + `host_session_smoke` `4` + `peer_rpc_smoke` `1` + `remote_session_bridge` `3`
  - `pharos-web`: lib `31` + `acceptance` `1` + `approvals_persistence` `2` + `asset_sync` `1` + `real_approvals` `2` + `real_sessions` `3` + `web_endpoints_e2e` `6`
- `swift build`: `Build complete! (5,15 secs)`
- `swift test`:
  - `PharosTests.xctest`: **`51 executed, 0 failures`**
  - `PharosClientKitTests.xctest`: **`58 executed, 2 skipped`** (`HttpPharosClientLiveSmokeTests` 因未设置 `PHAROS_SMOKE_BASE_URL` 跳过), `0 failures`
  - Swift Testing: `0 tests` (passed)

## 约束与未决

- **不 push / 不改历史**：仅本地顺序 commit，不推送 `origin/main`。
- **隔离（R0.4）**：严禁碰用户 `:3080`、`:8787`、`:18791`、`DeepSeek Harness.app` 或读取/泄漏凭证原值；`Hosts` 清单仅检查文件是否存在（stat-only）。
- **下个批次启动动作**：提交 G3 后立即切回 Plan Mode，围绕 Batch G4（`pharos-thread` / `pharos-http` 人类默认入群与群聊/1对1流程）先规划再实施。
