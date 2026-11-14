---
summary: 2026-11-14：已确立新总目标 docs/2026-11-14_pure-agent-workbench-goal.md（G1-G5），Pharos 聚焦纯远端 Agent 工作台（Sessions / Threads / Machines）+ 开源 MIT blob-avatar 彩虹朋友头像与图标 + 原生跨机用量与内置 Widget；当前 main 在 d9c2843 基础上待从 G1 开始顺序推进。
---
# 活跃任务交接

**STATUS: GOAL-DEFINED-READY-FOR-G1**

## 当前状态

| 项 | 值 |
|---|---|
| `main` | 基于 `d9c2843`（加本交接提交共领先 `origin/main` `dece319` 64 个提交），**未推送** |
| 权威总目标 | **[docs/2026-11-14_pure-agent-workbench-goal.md](2026-11-14_pure-agent-workbench-goal.md)**（`G1` → `G2` → `G3` → `G4` → `G5`） |
| worktree | 仅主仓库 `~/personal/pharos`（`~/personal/pharos-wt` 已清理） |
| 参考与证据 | `~/personal/pharos-evidence/2026-11-13_dsh-right-panel/REPORT.md`（§11/§12/§17）、`~/personal/adlibitum`（Widget / Snapshot schema 参考） |

## 目标队列（按顺序连续推进 `G1 → G2 → G3 → G4 → G5`）

1. **G1 — 死代码与项目管理清理**：删掉 `Projects`、Swift `MenuBarExtra` 菜单栏工具及未使用的旧 Swift 视图/模块；顶层导航统一为 `Sessions` / `Threads` / `Machines`。
2. **G2 — `blob-avatar@2.2.0` (MIT) 头像体系 + 彩虹朋友图标**：移除提取自 Grok Bot 的头像文件，切换为 MIT 开源 `blob-avatar` + 随机 Rainbow Friends 配色与状态表情动画，重绘挤在一起的彩虹朋友 App Icon。
3. **G3 — `Sessions` 跨机直连、新建流与生命周期**：直连多机各平台 Agent 会话，补齐归档/恢复/删除生命周期（P13/P14）与“机器 → Agent → 目录/Worktree”新建流程（P8/P9）。
4. **G4 — `Threads` 群聊与一对一聊天（人类默认入群）**：`rust/crates/pharos-thread` 与 `pharos-http` 新建/加载 Thread 自动默认包含 `human` 成员，打通多机 Agent `@mention` 群聊与一对一会话。
5. **G5 — `Machines` 标签页 + Magpie 式发现 + 原生用量 + 内置 Widget**：按 Magpie 架构参考做每台机器只读增量 session 发现、Rust 原生采集各机器已登录平台额度/用量（不依赖 `codexbar` 二进制），并吸收 `AdLibitum` 桌面 Widget 打包进 `Pharos.app/Contents/PlugIns/PharosWidget.appex`（无菜单栏常驻）。

## 已完成基线（上一阶段收口，不要重做）

- P7（`4eae375`）、P12（`8a87c85`）、默认端口 `18790`（`09e8d8e`）、right-panel 零依赖测试拆分（`4bff6e4`）、建会话 ingest 竞态修复（`9d611ef`）、移除 8 个未挂载 SwiftUI 视图（`5492cc4`）、清理全部次级 worktree 与编译产物（`d9c2843`）。
- 相关门禁（`sync-webcanvas`、`node --test` 151/151、`swift test`、`cargo fmt` / `asset_sync` / `real_session::tests::`）在 `5492cc4` 均已通过。

## 约束与未决

- **不 push / 不改历史**：`main` 领先 `origin/main` 64 个本地提交，何时推 GitHub 由用户决定。
- **隔离（R0.4）**：严禁碰用户 `:3080`、`:8787`、`:18791`、`DeepSeek Harness.app` 或读取/泄漏凭证原值。
