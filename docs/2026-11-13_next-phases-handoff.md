---
summary: 右栏(dsh 视觉对齐)、P7 隐藏 Projects、P12 侧栏图标网格及默认端口 18790 已全部合入 main，并修复了 right-panel 测试依赖与建会话 ingest 竞态、清理了旧 worktree 与 8 个未挂载旧视图；下一步按 P13→P14→P8→P9→P10→P11 推进，UI-5 像素验收可并行。本文是给接手 agent 的完整工作说明。
---

# Pharos 下一步工作计划（交接给执行 agent）

写给一个**完全不了解上下文**的 agent：读完这一篇就能开工，不需要再问人。
日期 2026-11-13，机器 mac-mini。

---

## 0. 60 秒速览

| 事项 | 值 |
|---|---|
| 项目 | Pharos：个人 macOS 应用（SwiftUI + WKWebView），一个"项目管理 + 编码 agent 启动器" |
| 仓库 | `~/personal/pharos`（主 checkout），worktree 在 `~/personal/pharos-wt/<名字>/` |
| `main` | 基于 `5492cc4`（含本交接文档刷新共领先 `origin/main` `dece319` 63 个提交），**没有推送** |
| 待合并分支 | 无（`rust/sidebar-p7-p12` 与 `rust/default-port-18790` 已于 2026-11-14 合入 `main`，`~/personal/pharos-wt` 已清理） |
| 证据目录 | `~/personal/pharos-evidence/2026-11-13_dsh-right-panel/`（166 MB，报告/需求/截图/日志全在这） |
| 磁盘 | 已清理 `.build`、`rust/target`、旧 worktree 与孤儿进程 |
| 已完成 | 右栏后端 P0–P2、前端 3a/3b/3c（消息渲染 + 右栏）、P7、P12、默认端口 18790、review P0 修复与死代码清理 |
| 下一步 | P13 生命周期 API → P14 行操作 UI → P8 主机清单 → P9 新会话 → P10 会话发现 → P11 Hosts 页签；UI-5 可并行 |

---

## 1. 环境与目录

- **这台机器就是 mini**（`Xiangs-Mac-mini`），日常开发机。仓库和证据都在本机，不需要 ssh。
- 主 checkout：`~/personal/pharos`，当前在 `main`。
- worktree 约定：`git worktree add -b rust/<phase> ~/personal/pharos-wt/<phase> main`，一个 phase 一个 worktree，互不干扰。
- `origin` = `git@github.com:baixianger/pharos.git`，个人仓库。
- git 作者已配置为 `Pai <baixianger@gmail.com>`；提交信息用 conventional commits（看 `git log -5`）。

**关键的证据文件**（都在证据目录下，按需读，不要整篇读 REPORT.md——它 380 KB）：

| 文件 | 内容 |
|---|---|
| `REPORT.md` | 总调研报告。§9.1/§9.2 = 完整排期表；§11 = 新会话流程；§12 = magpie 跨 agent 发现；§15 = 消息渲染；§16 = 复用 dsh 前端；§17 = 侧栏打磨与 archive/delete |
| `REQUIREMENTS.md` | 用户需求清单（R0 工作规则、R1 HITL、R2 会话页、R3 新会话/发现、R4 侧栏） |
| `REQUIREMENTS-STATUS.md` | 需求逐条状态 + 证据（每一阶段完成后追加一节） |
| `PHASE-3C-DONE.md` | 最近一个完成阶段（右栏）的详细报告，格式可当模板 |
| `drafts/session-archive-delete.md` | P13/P14 的直接依据：provider 能力表、dsh 行为、可落地的 Rust API 草案 |
| `drafts/sidebar-study.md` | 侧栏测量稿（§A.8 已实现为 P12） |
| `steers/` | 每个阶段的原始任务书（SCOPE-VISUAL-PARITY、SCOPE-SIDEBAR-POLISH 等） |
| `screenshots/` | 真 dsh 与 Pharos 的明/暗截图、对照图 |
| `logs/` | 历次门禁、E2E 日志 |

---

## 2. 开工前先验证现状（约 1 分钟）

```bash
cd ~/personal/pharos && git log --oneline -3 && git status -s      # 应位于 main 最新提交，工作区干净
git worktree list                                                  # 仅主仓库 ~/personal/pharos
du -sh ~/personal/pharos-evidence/2026-11-13_dsh-right-panel       # 应为 166M
```

如果和上面对不上，先停下来查清楚，不要在不一致的状态上开工。

---

## 3. 铁律（来自 REQUIREMENTS.md §0，违例会毁掉整个交付）

- **R0.3 不许猜。** 每个结论都要有证据：文档 URL、协议 schema、`path:line`、或真实帧/截图。没验证的写 "unverified"，不许编。
- **R0.4 隔离。** 绝不启动用户的 DeepSeek Harness.app 或桌面 cli.js；绝不碰用户的 dsh 登录、`:3080`、`8787`、mini keychain。要跑 dsh 就用隔离的 `DSH_HOME` + loopback 端口（历史上用过 3093/3094/3198）。Pharos 服务用 `18790`。
- **R0.5 门禁必须绿。** fmt / clippy -D warnings / cargo test / swift build / ArchitectureBoundary / ClientKit / node-web / asset_sync / 干净工作区。**一个 phase 一个提交。不 merge、不 push、不 amend、不改写历史**，除非用户明确说可以。
- **R0.6 分层。** 领域类型进 `pharos-protocol`，provider 摄入进 adapter，HTTP 只在 `pharos-http`，core 里不许有 UI 逻辑，ArchitectureBoundary 测试会抓。
- **R0.7 卫生。** 阶段结束清掉自己的构建产物（`webui-build/node_modules`、临时截图、target 可选）；**绝不删用户数据**。
- **诚实。** 不支持的功能就隐藏或明确报错，不许伪造；测试要在真浏览器/真进程里跑，退出码不算证据。

---

## 4. 已完成（别重做）

| 阶段 | 提交 | 内容 |
|---|---|---|
| 右栏后端 P0/P1 | 在 `main` 历史里 | `pharos-protocol/src/session_surface.rs` + `session_surface_capabilities.rs`（119 格能力表，生成 `docs/providers/SURFACE-CAPABILITIES.md` 带 drift test）、`pharos-session` 投影 + `SurfaceStore` |
| 右栏后端 P2 | 同上 | HTTP/WS surface 路由（`pharos-http/src/surface.rs`）+ 各 adapter 摄入 |
| 前端 3a/3b | `31aea3c`、`f5e8d3f` | React 18 + Vite 流水线（`webui-build/` → `webui/` → `WebCanvas`）、真实 Host 传输、dsh 同款消息渲染（工具卡片、审批/提问卡片、答案回传） |
| 前端 3c | `f0aaea1`、`2aaa0c0` | 能力门控的右栏（终端/文件/git/产物/计划/用量/成本/模型/MCP/子 agent），真实 Codex 回合的 live E2E |
| P7 隐藏 Projects | `4eae375` | 默认关的 `PharosFeatureFlags.projectsUI`；web + Swift 都隐藏页签与入口，后端/路由/数据不动 |
| P12 侧栏图标网格 | `8a87c85` | 16×16 图标库、1.25 描边、28/24/36 点击区、40 px 行高、24 px 头像、2 px 间距；WKWebView 里实测 DOM 的几何测试 |
| 18790 默认端口与 P0 修复 | `09e8d8e`、`4bff6e4`、`9d611ef`、`5492cc4` | 默认端口改为 18790；拆出零依赖 `right-panel-plan.js`；修复建会话 `drain_surface_ingest` 竞态；清理 8 个未挂载旧 SwiftUI 视图 |

`main` 已包含以上全部提交（`~/personal/pharos-wt` 次级 worktree 已清理）。

---

## 5. 待办总览与依赖

```
P13 生命周期后端 ──► P14 行操作 UI        （侧栏"档案/删除"，用户最在意）
P8 主机清单 ──► P9 新会话 ──► P10 会话发现 ──► P11 Hosts 页签   （最大的一条链）
UI-5 像素验收脚本化  ←── 可随时并行，不阻塞
小债：Phase-2 ingest 竞态日志、480 vs 648 px 面板宽度
```

推荐顺序：**先 P13→P14**（用户明确要的"档案/删除"），再做 P8 起的链；UI-5 有空就做。

---

## 6. 任务卡

每张卡都写清：目标 / 依据 / 改哪里 / 验收 / 坑。**开工前把依据读完再动手**。

### 任务卡 A — P13 会话生命周期后端（archive / restore / delete）

**目标**：给会话加"归档 / 恢复 / 删除"能力，additive，不破坏现有字段。

**依据**：
- `REPORT.md` §17.10（`3617` 行起）与 §9.2 的 P13 行；
- `drafts/session-archive-delete.md` §2（provider × capability 表）、§4.1（Pharos 现状逐层判定）、§5.1–5.3（语义 + Rust 类型草案 + 路由）；
- 语义基准来自 dsh 的三档过滤器与 Codex 的 `thread/archive|unarchive|delete`。

**拆成 4 个提交**（顺序照 §9.2 P13 行）：

1. **P13a 领域 + 存储**：新建 `rust/crates/pharos-protocol/src/session_lifecycle.rs`（`SessionLifecycleState`、能力位、事件）；`pharos-api` 给 `SessionSummary` 加 `archived`（additive）、加 `ClientEvent`；`pharos-store-schema` 加 v2 迁移 `session_lifecycle` 表（照 `pharos-goals` 的 `PHASE0_DDL + MIGRATIONS` 写法）。
2. **P13b 适配器**：`SessionAdapter` 加 `archive/restore/delete/list_archived`，默认实现一律诚实 `Unsupported`；Codex 接 `thread/archive|unarchive|delete|list{archived}`；dsh 接 `workspace/archiveSession|unarchiveSession`，**delete 按设计拒绝**；Cursor/Claude/agy 明确拒绝 + 能力位 false。
3. **P13c HTTP + 事件**：`POST /api/v1/sessions/{id}/archive|restore`、`DELETE /api/v1/sessions/{id}`（要求 confirm-id 回显、幂等重放、活动会话返回 `409 sessionActive`）、`GET /sessions?archived=true|false`；WS 事件；`docs/2026-11-xx_web-endpoints-api.md` 补契约。
4. **P13d 与 P14 一起做 UI**。

**验收**：404/400/409/502 全部诚实；重放幂等；tombstone 从列表/发现里过滤；`cargo fmt/clippy/test` 绿；`docs/providers/CAPABILITIES.md` 的 drift test 仍绿（如果新增能力位就一起生成）。

**坑**：
- dsh 的删除是**产品层面拒绝**，不是"没实现"——别为了对称硬造。
- `SessionPersistence::Archived` 在 `pharos-protocol/src/lib.rs:73-77` 是个**死枚举**，别直接复用当新 API，先看清它的语义。
- 存储层现在没有 `sessions` 表（RAM only），归档状态需要自己落一张表。

---

### 任务卡 B — P14 会话行操作 UI（web 优先，然后 Swift）

**目标**：侧栏会话行出现悬停操作条 + 菜单（归档/置顶/删除）+ 三档归档过滤器 + 撤销 toast + 停止并归档对话框 + 删除确认。

**依据**：`REPORT.md` §9.2 P14 行、§17.2/§17.3；`drafts/session-archive-delete.md` §3（dsh 的行为与文案逐条）；截图基线 `screenshots/sidebar-study/row-actions/**`。

**硬性要求**：
- 布局用 Pharos 自己的（不用搬 dsh 的侧栏），但**行为、图标、文案、状态**照 dsh；24×24 点击区、14 px 图标、菜单最后一项才是破坏性操作。
- 不支持删除的 provider（dsh/Cursor/Claude/agy）**隐藏**删除项，不许显示再报错。
- `409 sessionActive` 时弹"停止并归档"对话框，走真实的 stop。
- web 改完 `./Scripts/sync-webcanvas.sh`，Swift 侧 `NavigationRosterView` 同步。

**验收**：node-web 测试 + `asset_sync` + Swift build/ClientKit 绿；明暗两套截图对照 dsh 的行操作捕获；能力关闭时的截图（删除项消失）。

**坑**：P13 的 API 没落地前不要先做 UI（会拿假数据）；`#permission-confirm` 模态已有，复用别新造。

---

### 任务卡 C — P8 主机清单 + agent 在线探测（后端）

**目标**：`GET /api/v1/hosts`、`/hosts/{id}`、`/hosts/{id}/agents` + `hosts/events` WS；每台机器上装了什么 agent、是否登录、是否在线。

**依据**：`REPORT.md` §9.1 P8 行（`1352`）；§11 的新会话流程里"机器"这一步用到的字段。

**要点**：
- 探测必须**在拥有该 agent 的那台机器上执行**：codex `doctor --json`、cursor `status --format json`、claude `auth status`、agy ACP `session/list`、dsh 凭证库 stat；OpenCode 未验证，标 unverified。
- 缓存 `hosts.json`，stat-only，30–60 s TTL，过期保留旧值并标 stale。
- **绝不读取/序列化凭证值**，只 stat 存在性。离线 = `hostUnreachable`，不能返回空列表冒充"没有"。
- 领域类型进 `pharos-protocol`，探测在 runtime/adapter，HTTP 只在 `pharos-http`。

**验收**：离线/未登录/未安装三种状态都有测试；凭证不出现在任何响应或日志里。

---

### 任务卡 D — P9 新会话流程（机器 → agent → 目录/工作树）

**目标**：新建会话时先选机器、再选该机上已登录的 agent、再选目录（浏览/最近/工作树带 git 分支）。

**依据**：`REPORT.md` §11（dsh 的流程逐步截图与 DOM）、§9.1 P9 行（`1353`）。

**要点**：
- 路由：`GET/POST /hosts/{id}/fs`、`/fs/mkdir`、`/hosts/{id}/worktrees`，扩展 `POST /sessions` 接受 `NewSessionIntent`。
- 文件系统限制照抄 dsh：只接受绝对路径、只列一层、`maxEntries 1000`、mkdir 不递归、**不读文件内容**、隐藏项带 flag。
- 错误码要区分：`directoryUnreadable` / `directoryExists` / `hostUnreachable` / `agentNotInstalled` / `agentNotLoggedIn`。
- 修一下 claude adapter 不认 `cwd` 的问题（§11.3 有证据）。

**验收**：相对路径、不存在路径、已存在目录、离线主机、未登录 agent 五种情况各一个测试。

---

### 任务卡 E — P10 跨 agent 会话发现（最大的活）

**目标**：把机器上所有 agent（Codex/Claude/dsh/agy/OpenCode/Cursor）已有的历史会话列出来，能和实时会话合并，能按 id 恢复。

**依据**：`REPORT.md` §12（magpie 逐 agent 的 `path:line` 研究）和 **§12.11 的 D0–D8 分阶段**（`2369–2377` 行）。**这是权威拆解，照着做**：

| 子阶段 | 内容 |
|---|---|
| D0 | 先有 host 维度（依赖 P8）：行按 `(agent, machine_id, native_id)` 标识 |
| D1 | 只读发现模块 + 默认关的 flag：home 解析、按 agent 的 lister、按 `path+size+mtime` 的解析缓存；**读不了 ≠ 空** |
| D2 | 各 agent 读取器：Codex（rollouts + `state_<n>.sqlite`）、Claude（`projects/<slug>/<id>.jsonl`）、dsh（每会话一目录）、agy、OpenCode、Cursor（只读 SQLite，WAL 快照） |
| D3 | `discovered_sessions` 表（additive 迁移），带 `source_path/size/mtime` 用于失效 |
| D4 | 与实时会话合并，标 provenance（`discovered|live|both`），扫描被拒时 `inventoryStale=true` |
| D5 | 按 id 恢复（Codex `thread/resume`；dsh 无此命令，只能回到 dsh 自己的界面；只读 agent 只给展示命令，不执行） |
| D6 | 生命周期先于发现 UI（= P13） |
| D7 | 隐私：逐 agent 选择加入、显式 home 白名单、只读打开、默认只出元数据 |
| D8 | 搜索（按需、有预算，不做常驻 FTS）+ Hosts 页签消费 |

**坑**：magpie 是 MIT，但只做参考，**不要拷代码**；不递归扫整个 home；不写 vendor 数据库；发现失败必须显示 stale 而不是空。

---

### 任务卡 F — P11 Hosts 页签

**目标**：侧栏第三个页签（占住 Projects 隐藏后的位置）：每台机器的在线状态、平台、已装/已登录 agent、会话数、新会话快捷入口。

**依据**：`REPORT.md` §9.1 P11 行（`1355`）、§13/§14。
**依赖**：P8 + P9 + P10。
**要点**：只消费已有接口，不新造状态；离线/过期状态必须诚实；web + Swift 双端。

---

### 任务卡 G — UI-5 像素验收脚本化（可并行，不阻塞）

**目标**：现在 3b/3c 的"和真 dsh 逐帧对比"是手工截图，要变成可重复跑的脚本 + 阈值 + 状态矩阵。

**依据**：`REPORT.md` §9.2 UI-5 行、§15.7 的状态矩阵、§16.7 的构建链。
**做法**：固定视口、固定 replay fixture、明/暗两套、逐状态截图、算像素差并输出报告；状态覆盖：纯文本回合、推理折叠/展开、工具折叠/展开、运行中、失败/停止、审批卡、提问卡、右栏各页签。
**注意**：dsh 参考截图只能在隔离实例上取（`:3198` + 独立 home），不许碰用户 `:3080`。

---

### 顺手要修的小债（谁做谁提交，别拖）

1. ~~**Phase-2 ingest 竞态**~~：已于 `9d611ef` 修复（`drain_surface_ingest` 在 `hub.ingest` 前为已注册会话调用幂等 `open_surface_session`，并附 `drain_surface_ingest_opens_known_session_before_ingesting` 单测）。
2. **右栏宽度差**：Pharos 480 px vs dsh 648 px，原因是 Pharos 自己的左侧栏；已文档化，别当 bug 修，除非用户改主意。

---

## 7. 每个阶段的完成定义（DoD）

1. 门禁全绿（见 §8 命令）；
2. 一个提交，信息说明改了什么、门禁结果；
3. `REQUIREMENTS-STATUS.md` 追加该阶段的 R 项状态 + 证据路径（格式照 §13）；
4. 证据放到 `~/personal/pharos-evidence/<日期>_<主题>/`，截图明暗两套；
5. 工作区干净（`git status --porcelain` 为空），临时文件与 `node_modules` 清掉；
6. 交接时写清：当前 HEAD、哪些是验证过的、哪些是假设、下一步卡在哪。

---

## 8. 门禁命令（照抄即可）

```bash
# --- Web ---
cd ~/personal/pharos
./Scripts/sync-webcanvas.sh                     # webui/ → Sources/.../WebCanvas，必须 byte-identical
diff -r webui Sources/Pharos/Resources/WebCanvas   # 必须为空
node --test Tests/WebCanvas/*.test.mjs            # 期望 151+ 全绿（零外部依赖，无需 node_modules）

# --- Swift ---
swift build
swift test --filter "WorkspaceWebViewPortTests|WorkspaceStateMappingTests|FeatureFlagTests|ArchitectureBoundary"
swift test                                      # 全量（目前全绿）

# --- Rust ---（注意：非交互 shell 的 PATH 里没有 cargo）
cd rust
~/.cargo/bin/cargo fmt --all -- --check
~/.cargo/bin/cargo clippy --workspace --all-targets -- -D warnings
~/.cargo/bin/cargo test --workspace
~/.cargo/bin/cargo test -p pharos-web --test asset_sync
```

`swift test` 里的 WKWebView 测试会真的加载打包页面（`WorkspaceWebView.pageURL`），能测真实 DOM 几何——这是最可信的验收方式，别用"看代码像对的"代替。

---

## 9. 已知的坑（省你一天）

- **`webui/` 是唯一真源**，`Sources/Pharos/Resources/WebCanvas/` 是同步出来的，**永远不要直接改 WebCanvas**；测试读的是 WebCanvas 副本，所以改完先 `sync-webcanvas.sh` 再跑测试。
- `right-panel.test.mjs` 从 `right-panel-plan.js`（零依赖）导入纯函数，**无需** `webui-build/node_modules` 即可跑通 `node --test`。
- 非交互 shell 里 `cargo` 不在 PATH，用 `~/.cargo/bin/cargo`。
- `swift test` 的 WK 测试曾经因为 `pageURL` 拿不到资源全红（`XCTUnwrap` nil）；`4eae375` 已合入 `main`（`Bundle.module` 要带 `WebCanvas` 子目录）。别退回旧写法。
- 侧栏几何有测试钉住（28/24/36、40 px 行、2 px 间距）。改 CSS 前先看 `Tests/PharosTests/WorkspaceWebViewPortTests.swift` 的 `testSidebarIconGridGeometry`。
- 不要碰端口 `3080`（用户的 dsh Host）、`8787`、`18791`；Pharos 用 `18790`，隔离 dsh 用 3093/3094/3198 这类。
- 千万别 `git push` / `merge` / `rebase` / `amend`；`main` 已经领先远端 54 个提交，推不推是用户的决定。
- 磁盘只剩 47 GB：Rust 全量编译的 `target` 会吃 20–25 GB，**阶段结束后删掉自己的 target**，但别删别人的 worktree 和证据目录。

---

## 10. 需要人拍板的事（agent 不要自己决定）

1. **要不要把 `main`（基于 `5492cc4`，含本交接提交共领先 `origin/main` 63 个提交）推到 GitHub？** 目前只在本地（`rust/sidebar-p7-p12` 与 `rust/default-port-18790` 已合入 `main`）。

---

## 11. 术语表

- **worktree**：同一个仓库的另一个工作目录，各自检出不同分支，互不干扰。
- **门禁**：一组必须全部通过的检查（格式、静态检查、测试、构建、资源同步），任何一项红就不算完成。
- **右栏（right panel）**：会话界面右侧显示终端、文件树、git、产物等信息的抽屉。
- **能力位（capability flag）**：某个 provider 是否支持某功能；不支持就隐藏或明确报错，绝不假装支持。
- **像素验收**：把 Pharos 与真 dsh 的截图逐状态叠起来算差异，低于阈值才算"一致"。
- **tombstone**：删除后留下的墓碑记录，用来把会话从列表/发现结果里过滤掉。
- **replay fixture**：把真实捕获的数据录下来回放，测试时不需要真模型。
