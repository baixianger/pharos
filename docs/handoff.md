---
summary: 2026-11-14：Batch G1 完成并验证通过（清理 35 个遗留 Swift 文件与 MenuBarExtra/Projects UI，顶层导航切换为 Sessions / Threads / Machines；WebCanvas 151/151、Swift PharosTests 54/54、PharosClientKitTests 56 passed/2 live skipped、Rust asset_sync 通过）；下一步推进 Batch G2（blob-avatar@2.2.0、Thread 堆叠动效与窄栏四宫格、挤在一起的 blob App Icon）。
---
# 活跃任务交接

**STATUS: G1-DONE-READY-FOR-G2**

## 当前状态

| 项 | 值 |
|---|---|
| `main` | 完成 **Batch G1** 提交前在 `b148864` 之上（准备创建 G1 提交，**未推送**） |
| 权威总目标 | **[docs/2026-11-14_pure-agent-workbench-goal.md](2026-11-14_pure-agent-workbench-goal.md)**（`G1` [DONE] → `G2` → `G3` → `G4` → `G5`） |
| worktree | 仅主仓库 `~/personal/pharos` |
| 参考与证据 | `~/personal/pharos-evidence/2026-11-13_dsh-right-panel/REPORT.md`（§11/§12/§17）、`~/personal/adlibitum`（Widget / Snapshot schema 参考） |

## 目标队列（按顺序连续推进 `G1 → G2 → G3 → G4 → G5`）

1. **G1 — 死代码与项目管理清理（`DONE`）**：已删掉 35 个遗留/Projects/MenuBarExtra Swift 文件及 2 个废弃 Swift 测试，清理 `PharosApp`/`ContentView`/`SettingsView`/`DataLocation`/`NavigationRosterView`/`PharosMainShellView` 与 `webui/`，顶层导航统一为 `Sessions` / `Threads` / `Machines`（注：`PharosClientKit` 与 Rust HTTP `/api/v1/projects` 兼容模型仍保留至后端清理批次）。
2. **G2 — `blob-avatar@2.2.0` (MIT) 头像与表情系统 + Thread 堆叠动效 + App Icon（下一步）**：移除提取自 Grok Bot 的头像文件，直接采用 MIT 开源 `blob-avatar`（弃用 Rainbow Friends / random friends 命名，按会话/成员赋予彩色随机/确定性 blob 表情与状态动画）；在 Threads 中实现“一 session 一 blob 表情”、全员挤在一起悬停左右滑开展示隐藏成员，以及窄边栏微信式四宫格方块（`<=4` 显示至多 4 个，`>4` 显示 3 个加 `…`）；重绘挤在一起的多 blob App Icon。
3. **G3 — `Sessions` 跨机直连、新建流与生命周期**：直连多机各平台 Agent 会话，补齐归档/恢复/删除生命周期（P13/P14）与“机器 → Agent → 目录/Worktree”新建流程（P8/P9）。
4. **G4 — `Threads` 群聊与一对一聊天（人类默认入群）**：`rust/crates/pharos-thread` 与 `pharos-http` 新建/加载 Thread 自动默认包含 `human` 成员，打通多机 Agent `@mention` 群聊与一对一会话，同步完善 1 session = 1 blob 成员群组体验。
5. **G5 — `Machines` 标签页 + Magpie 式发现 + 原生用量 + 内置 Widget**：按 Magpie 架构参考做每台机器只读增量 session 发现、Rust 原生采集各机器已登录平台额度/用量（不依赖 `codexbar` 二进制），并吸收 `AdLibitum` 桌面 Widget 打包进 `Pharos.app/Contents/PlugIns/PharosWidget.appex`（无菜单栏常驻）。

## Batch G1 实测门禁结果

- `./Scripts/sync-webcanvas.sh && diff -r webui Sources/Pharos/Resources/WebCanvas`: byte-identical，diff 为空
- `node --test Tests/WebCanvas/*.test.mjs`: `151 pass, 0 fail`
- `swift build`: `Build complete!`
- `swift test`:
  - `PharosTests.xctest`: `54 executed, 0 failures`（含 `WorkspaceWebViewPortTests` 4 tests，验证 `visibleTabs == ["sessions", "threads", "machines"]` 与 `addProjectCount == 0`）
  - `PharosClientKitTests.xctest`: `58 executed, 2 skipped` (`HttpPharosClientLiveSmokeTests` 因未连接在线 daemon 跳过), `0 failures`
- `~/.cargo/bin/cargo fmt --manifest-path rust/Cargo.toml --all -- --check`: exited 0
- `~/.cargo/bin/cargo test --manifest-path rust/Cargo.toml -p pharos-web --test asset_sync`: `1 passed, 0 failed` (`app_and_web_assets_are_identical`)

## 约束与未决

- **不 push / 不改历史**：仅本地顺序 commit，不推送 `origin/main`。
- **隔离（R0.4）**：严禁碰用户 `:3080`、`:8787`、`:18791`、`DeepSeek Harness.app` 或读取/泄漏凭证原值。
