---
summary: 2026-11-14：Batch G1（fdf2063）、G2（d973050）、G3（b5c64d3）与 Batch G4（Threads 一对一与群聊、`human` 默认自动入群与去重、`@mention`/`@all` 与 1-on-1 无定向回复路由、WebUI 三态过滤与跨机建群弹窗、Swift/Web 统一成员组 blob 渲染）全部完成并通过全量门禁；下一步推进 Batch G5（Machines + Magpie 发现 + 原生用量 + PharosWidget）。
---
# 活跃任务交接

**STATUS: G4-DONE-READY-FOR-G5**

## 当前状态

| 项 | 值 |
|---|---|
| `main` | Batch G1 提交 `fdf2063`，Batch G2 提交 `d973050`，Batch G3 提交 `b5c64d3`，Batch G4 完成全量门禁待本地提交（**未推送 `origin`**） |
| 权威总目标 | **[docs/2026-11-14_pure-agent-workbench-goal.md](2026-11-14_pure-agent-workbench-goal.md)**（`G1` [DONE] → `G2` [DONE] → `G3` [DONE] → `G4` [DONE] → `G5`） |
| worktree | 仅主仓库 `~/personal/pharos` |
| 参考与证据 | `~/personal/pharos-evidence/2026-11-13_dsh-right-panel/REPORT.md`（§11/§12/§17）、`~/personal/adlibitum`（Widget / Snapshot schema 参考） |

## 目标队列（按顺序连续推进 `G1 → G2 → G3 → G4 → G5`）

1. **G1 — 死代码与项目管理清理（`DONE`，提交 `fdf2063`）**：已删掉 35 个遗留/Projects/MenuBarExtra Swift 文件及 2 个废弃 Swift 测试，顶层导航统一为 `Sessions` / `Threads` / `Machines`。
2. **G2 — `blob-avatar@2.2.0` (MIT) 头像与表情系统 + Thread 堆叠动效 + App Icon（`DONE`，提交 `d973050`）**：移除 Grok Bot 头像资源，捆绑 MIT `blob-avatar@2.2.0`，完成 Threads 全员堆叠/悬停展开与窄栏微信 2×2 四宫格、6-blob App Icon 及第三方声明。
3. **G3 — `Sessions` 跨机直连、新建流与生命周期（`DONE`，提交 `b5c64d3`）**：跨机路由、P13/P14 会话生命周期（归档/恢复/删除/SQLite v2 `session_lifecycle` 墓碑与 `409 sessionActive` 确认）、P8 主机清单与 P9 目录/Worktree 新建流全量完成。
4. **G4 — `Threads` 群聊与一对一聊天（`DONE`）**：
   - **`pharos-thread`（`store.rs`, `lib.rs`）**：导出 `DEFAULT_HUMAN_MEMBER_ID`（`"human"`）与 `DEFAULT_HUMAN_NICK`（`"Human"`）；在 `ensure_room` 与 `list_threads` 中自动/幂等写入 `"human"` 成员关系并去重；`send_message` 自动补齐发送者身份并从正文提取 `@<nick|memberId>`、`@all` / `@everyone` 目标；`can_member_reply_to_targets` 支持 1-on-1 会话（仅 1 名非人类成员）中唯一 Agent 对未显式 `@mention` 的人类消息直接回复；`cli_reply` 支持任意活跃非人类 Thread 成员（不限于 `grokbot`）。
   - **`pharos-http`（`real_thread.rs`, `fake.rs`, `router.rs`, `web_routes.rs`）**：新增 `normalize_thread_member_ids` 强制将 `"human"` 置于首位并去重；`list_threads`/`get_thread`/`create_thread` 通过 `enrich_thread_summary` 合并 `state.bindings` 绑定成员；`validate_member_name` 放行 `[A-Za-z0-9_@.-]`（支持 `codex@mini` 跨机成员名）；`GET /api/v1/threads/{id}/members` 始终以 `"human"` 为首补齐去重。
   - **WebUI & Swift**：`webui/transport.js`、`webui/workspace.html`、`webui/workspace.js`、`webui/workspace.css`（及同步后的 `Sources/Pharos/Resources/WebCanvas/`）新增 Thread 三态过滤（`All` / `1-on-1` / `Group`）、`#new-thread-modal`（锁定 `Human (You)` 默认成员并多选跨机 Agent 会话并自动 `PUT /bindings`）、`@mention`/`@all` 客户端目标解析、以及每条 Thread 侧栏行全员 `blob-avatar` 家族堆叠/微信 2×2 四宫格渲染；Swift `ThreadConversationViewModel.allParticipantIDs` 与 `PharosMainShellView` 同步保证原生模式在 Thread 行渲染含 `human` 在内的完整参与者 blob 列表并保持 `rosterMembers` 既有语义不变。
5. **G5 — `Machines` 标签页 + Magpie 式发现 + 原生用量 + 内置 Widget（下一步）**：按 Magpie 只读增量发现每台机器的全部 Agent 会话，Rust 原生采集各机各平台用量，并吸收 `AdLibitum` 嵌入 `PharosWidget.appex`（无菜单栏图标）。

## Batch G4 实测门禁结果

- `./Scripts/sync-webcanvas.sh && diff -r webui Sources/Pharos/Resources/WebCanvas`: byte-identical，diff 为空，exit 0
- `node --test Tests/WebCanvas/*.test.mjs`: **`157 passed, 0 failed`**（新增 Thread `human` 自动入群、1-on-1/Group 过滤、`@mention`/`@all` 解析、建群绑定及 `#thread-sidebar-controls` / `#new-thread-modal` 测试）
- `~/.cargo/bin/cargo fmt --manifest-path rust/Cargo.toml --all -- --check`: exit 0
- `~/.cargo/bin/cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings`: exit 0
- `~/.cargo/bin/cargo test --manifest-path rust/Cargo.toml --workspace`: **全部 workspace crate、集成测试与 doc-tests 通过（0 failures）**，其中重点套件：
  - `pharos-thread`: lib `8`（含 `human` 自动写入/去重、1-on-1 无 `@` 回复与 `@mention`/`@all` 路由测试）
  - `pharos-http`: lib `116`（含 `router::tests::threads_create_direct_and_group_seed_human_and_merge_bound_members` 与 `real_thread` 单测）+ `approvals_api` `9` + `real_state_http` `4` + `remote_sessions` `11` + `surface_api` `12` + `web_endpoints` `14`
  - `pharos-web`: lib `31` + `acceptance` `1` + `approvals_persistence` `2` + `asset_sync` `1` + `real_approvals` `2` + `real_sessions` `3` + `web_endpoints_e2e` `6`
- `swift build && swift test`:
  - `PharosTests.xctest`: **`52 executed, 0 failures`**（含 `ThreadChatAndReceiptTests.testAllParticipantIDsSeedsAndDeduplicatesHumanForOneOnOneAndGroupThreads`）
  - `PharosClientKitTests.xctest`: **`58 executed, 2 skipped`** (`HttpPharosClientLiveSmokeTests` 因未设置 `PHAROS_SMOKE_BASE_URL` 跳过), `0 failures`
  - Swift Testing: `0 tests` (passed)

## 约束与未决

- **不 push / 不改历史**：仅本地顺序 commit，不推送 `origin/main`。
- **隔离（R0.4）**：严禁碰用户 `:3080`、`:8787`、`:18791`、`DeepSeek Harness.app` 或读取/泄漏凭证原值。
- **下个批次启动动作**：提交 G4 后立即切回 Plan Mode，围绕 Batch G5（`Machines` 标签页 + Magpie 会话发现 + Rust 原生用量 + `PharosWidget.appex`）先研究相关参考文档与 `~/personal/adlibitum` 再制定详细计划并实施。
