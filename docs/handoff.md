---
summary: 2026-11-14：Batch G1（fdf2063）与 Batch G2（blob-avatar@2.2.0 MIT、Threads 全员堆叠/悬停展开+窄栏微信四宫格、多 blob App Icon 与第三方声明）已全部完成并通过全量门禁（WebCanvas 152/152、Swift PharosTests 51/51、PharosClientKitTests 58 executed / 2 skipped、Rust asset_sync 通过）；下一步推进 Batch G3（Sessions 跨机路由、P13/P14 生命周期与 P8/P9 新建流程）。
---
# 活跃任务交接

**STATUS: G2-DONE-READY-FOR-G3**

## 当前状态

| 项 | 值 |
|---|---|
| `main` | Batch G1 提交 `fdf2063`，Batch G2 本地提交前待记录（**未推送 `origin`**） |
| 权威总目标 | **[docs/2026-11-14_pure-agent-workbench-goal.md](2026-11-14_pure-agent-workbench-goal.md)**（`G1` [DONE] → `G2` [DONE] → `G3` → `G4` → `G5`） |
| worktree | 仅主仓库 `~/personal/pharos` |
| 参考与证据 | `~/personal/pharos-evidence/2026-11-13_dsh-right-panel/REPORT.md`（§11/§12/§17）、`~/personal/adlibitum`（Widget / Snapshot schema 参考） |

## 目标队列（按顺序连续推进 `G1 → G2 → G3 → G4 → G5`）

1. **G1 — 死代码与项目管理清理（`DONE`，提交 `fdf2063`）**：已删掉 35 个遗留/Projects/MenuBarExtra Swift 文件及 2 个废弃 Swift 测试，清理 `PharosApp`/`ContentView`/`SettingsView`/`DataLocation`/`NavigationRosterView`/`PharosMainShellView` 与 `webui/`，顶层导航统一为 `Sessions` / `Threads` / `Machines`。
2. **G2 — `blob-avatar@2.2.0` (MIT) 头像与表情系统 + Thread 堆叠动效 + App Icon（`DONE`）**：移除提取自 Grok Bot 的头像文件（`grok-avatar.js`、`grok-avatar-mount.js`、`grok-mockup.css` 改名为 `pharos-layout.css`、删除 `Sources/Pharos/UI/Avatar/` 与 40 张 `Resources/Avatars/*.png`）；捆绑 MIT `blob-avatar@2.2.0` 与 `webui/blob-avatar-mount.js`；在 Threads 中实现“一 session 一 blob 表情”、`.thread-member-stack` 全员堆叠与指针左右移动平铺展开、`.thread-member-grid` 窄栏微信式 2×2 方格（`<=4` 显示至多 4 个，`>4` 显示 3 个加 `…`）；重绘 6-blob 挤在一起的 `assets/icon-source.svg` & `assets/icon-source.png`（验证 `make_icns.sh` 后清理临时产物）；更新 `THIRD_PARTY_NOTICES.md` 与 `webui/THIRD_PARTY_NOTICES.md` 为 `blob-avatar@2.2.0` MIT 声明。
3. **G3 — `Sessions` 跨机直连、新建流与生命周期（下一步）**：直连多机各平台 Agent 会话，补齐归档/恢复/删除生命周期（P13/P14）与“机器 → Agent → 目录/Worktree”新建流程（P8/P9）。
4. **G4 — `Threads` 群聊与一对一聊天（人类默认入群）**：`rust/crates/pharos-thread` 与 `pharos-http` 新建/加载 Thread 自动默认包含 `human` 成员，打通多机 Agent `@mention` 群聊与一对一会话，同步完善 1 session = 1 blob 成员群组体验。
5. **G5 — `Machines` 标签页 + Magpie 式发现 + 原生用量 + 内置 Widget**：按 Magpie 架构参考做每台机器只读增量 session 发现、Rust 原生采集各机器已登录平台额度/用量（不依赖 `codexbar` 二进制），并吸收 `AdLibitum` 桌面 Widget 打包进 `Pharos.app/Contents/PlugIns/PharosWidget.appex`（无菜单栏常驻）。

## Batch G2 实测门禁结果

- `./Scripts/sync-webcanvas.sh && diff -r webui Sources/Pharos/Resources/WebCanvas`: byte-identical，diff 为空
- `grep -rnE "grok-avatar|grokAvatar|grok-mockup|grok_avatar" Sources Tests webui THIRD_PARTY_NOTICES.md`: 0 处匹配
- `node --test Tests/WebCanvas/*.test.mjs`: `152 pass, 0 fail`
- `swift build`: `Build complete! (2,98 secs)`
- `swift test`:
  - `PharosTests.xctest`: `51 executed, 0 failures`（含 `AvatarTests` 3 tests、`WorkspaceWebViewPortTests` 4 tests 验证 `hasBlobAvatar == true`、`avatarSvgs > 0`、`visibleTabs == ["sessions", "threads", "machines"]`）
  - `PharosClientKitTests.xctest`: `58 executed, 2 skipped` (`HttpPharosClientLiveSmokeTests` 因未连接在线 daemon 跳过), `0 failures`
- `~/.cargo/bin/cargo fmt --manifest-path rust/Cargo.toml --all -- --check`: exited 0
- `~/.cargo/bin/cargo test --manifest-path rust/Cargo.toml -p pharos-web --test asset_sync`: `1 passed, 0 failed` (`app_and_web_assets_are_identical`)
- `./Scripts/make_icns.sh assets/icon-source.png`: 成功生成 355K `Icon.icns`（已验证并清理临时产物）

## Batch G1 实测门禁结果（commit `fdf2063`）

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
