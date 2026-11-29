---
summary: Full对接 — local aisdkagents AI-component catalog (213) vs Pharos Web/iOS product surfaces and Super Agent card primitives. Skin from aisdkagents; wire Pharos backend.
date: 2026-11-29
sources:
  - /Users/baixianger/brainstorm/collections/attempts/aisdkagents (index + docs 001–213)
  - docs/research/super-agent-cards/README.md
  - apps/web production shell / HostedWorkspace / identity
---

# aisdkagents ↔ Pharos 对接

**原则：** aisdkagents 提供**皮肤与槽位**（HTML 副本 / 将来 shadcn 源）；**真实数据与权限**走 Pharos Server/Node OpenAPI。不装 Premium CLI 也可按本地 `components/NNN-*.html` + `docs/NNN-*.md` 仿制。

**Catalog：** AI components **213**（不含 Blocks 154）。Blocks 里 Chat UIs / HITL 可作整屏参考，工具类 Blocks 不进本表。

## 总览

| 覆盖 | 数量（需求桶） | 含义 |
| --- | --- | --- |
| **covered** | 多数壳 / 聊天 / Agent / HITL / 账号 | 有明确 #NNN 可当皮肤真源 |
| **partial** | Channel 列表行、Files、Sessions 目录 | 有近似列表/附件皮，缺 Pharos 领域语义 |
| **gap** | Human Kanban 板、部分 SA card 契约 | catalog 无对等物，或仅有后端无消息 `card` part |

Pharos 专有、catalog **不会**变成同名组件的：hosted **Channel**（组织协作空间）、**Thread** 树 + Chat/Kanban/Files/SuperAgent panels、DSH **Session** surface、Node **directory**、identity cookie tenant。这些用近似皮肤 + 自有接线。

---

## 1. App shell

| Pharos 需求 | 状态 | aisdkagents 真源 | 接线 |
| --- | --- | --- | --- |
| 左栏 brand / nav / recent / account | **covered** | **#123** 仅作皮肤参考；结构以 Pharos 为准 | 结构真源 [production-shell-style.md](./production-shell-style.md)；`ProductionAppSidebar` + identity / sections / hosted lists |
| 聊天总框：侧栏 + thread + 可拖侧面板 | **covered** | **#124** `chat-layout` + **#038** `panel-dock` | HostedWorkspace 主区 + channel panels；resize/sheet 行为仿 #124 |
| Thread / 频道顶栏 | **covered** | **#039** `thread-header` | channel/thread 标题、成员、panel 切换 |
| 收起 48px icon rail | **covered** | #123 行为；现有 `Sidebar` `collapsible="icon"` | 继续 SidebarRail / Trigger，不双关闭钮 |

## 2. Channel + Thread

| Pharos 需求 | 状态 | aisdkagents 真源 | 接线 |
| --- | --- | --- | --- |
| Recent：频道列表行 | **partial** | **#089–092** inbox 系列（行/视图/整屏） | `listChannels`；**不是** catalog 的 deploy/notification “channel” |
| 频道内消息流 | **covered** | **#037** `chat-thread`、**#040** `chat-screen` | hosted messages / replyTo |
| Composer | **covered** | **#001** prompt-input、**#011** attachments、**#002** mention、**#003** slash | send message；@ 成员走 Channel members，非 AI SDK mention 数据 |
| 消息操作 / 分支 | **covered** | **#024**、**#026** | 有则接；无 API 就先皮肤占位 |
| Thinking / 流式 | **covered** | **#027** | Super Agent / session stream |
| Thread 侧栏列表 | **partial** | inbox 行 + #037 结构 | `listThreads`；一级 reply 规则是 Pharos 的 |
| Share / 多人 thread | **covered**（皮） | **#166**、**#167**、**#169** | 协作 API 若未齐，只仿皮 |
| **Members** | **covered** | **#151** members-table、**#150** invite-members | channel members / invitations |
| **Files panel** | **partial** | #011 tray ≠ 库 | Channel files API；自研 panel 布局可仿 panel-dock |
| **Kanban panel** | **gap** | 无看板组件（queue/inbox 仅近似） | 现有 `ChannelKanbanPanel` + kanban API；皮可参考 entity row，板本身自研 |
| Channel SuperAgent panel | **partial** | #040 / #089 | channel superagent routes |

> Catalog 名含 channel 的 **#066/067/127** = 部署/通知渠道，**不要**映射成 hosted Channel。

## 3. Super Agent desk + cards

对齐 [README.md](./README.md) 的 primitives。皮肤候选 → 后端仍按该 README 的 API 列。

| Pharos card / 面 | Primitive | 状态 | aisdkagents 皮肤 | 后端（摘要） |
| --- | --- | --- | --- | --- |
| SA 1:1 desk | screen | **covered** | #040、#124、#123 Recent | Super Agent messages（仍缺 `card` part） |
| **Agent summary / 状态卡** | Entity / Summary | **covered** | **#052** `agent-summary`、**#051** create | agent status / instance；展示皮 |
| Tool call 过程 | Progress | **covered** | **#088** `tool-call-card` | ephemeral progress / session tools |
| Tool / native HITL 批准 | Approval | **covered** | **#102**、**#101** decision-inbox | Node approvals / human-board |
| 问卷 / Cursor 式提问 | Form / Choice | **covered** | **#108** `cursor-questions-panel` | questions / structuredQuestionnaire |
| 结果表/图/终端/产物 | Summary | **covered** | **#112–113**、**#120–121**、**#110** | ephemeral result / artifacts |
| HumanRequest 批准/选择/澄清 | Approval/Choice/Form | **covered**（皮） | #102 / #108 / decision 系列 | Thread human-requests **Yes** |
| Ephemeral progress/result | Progress/Summary | **partial** | #088 + results | API Yes；缺消息内 structured card |
| Start discussion | Form | **partial** | 无同名；用 Form 皮 + member picker（#151/#002） | **No** card kind（consent 字段仅 partial） |
| Login request / computer-use | Form + checklist | **gap**（产品） | 无 ego handoff 皮；permission 可仿 settings | **No** API |
| Remote action + screenshot | Progress | **gap**（产品） | #088 近似进度，无 live view | **Partial** ops stream；无 browser task |
| Kanban embed in SA | Entity | **gap**（皮） | 无；自研 compact entity row | Kanban API Yes；无 SA part |
| Skill / extension 批准 | Approval | **covered**（皮） | #147–149、#045 MCP、#048 tool-picker | ADR-0022 **No** OpenAPI 批准 |
| Compaction confirm | Approval | **partial** | 无专用；Approval 皮 | compact **No** OpenAPI |
| Context % | Progress meta | **partial** | #008 context-window | SuperAgent context hub partial |

## 4. Sessions / Machines / HITL board

| Pharos 需求 | 状态 | aisdkagents | 接线 |
| --- | --- | --- | --- |
| Sessions 树 / Machines 扁列表 | **partial** | #156 device-sessions、#091 inbox-views | 平铺五入口；Sessions=file tree，Machines=nodes+presence（Magpie/机况）；不是「登录设备」语义 |
| Owner session workspace (DSH iframe) | **gap**（整屏） | 无 DSH；#120 terminal-result 仅结果卡 | 现有 SessionWorkspace |
| Native human board | **covered**（皮） | #101、#108、#102 | human-board / native HITL |
| Agent status label | **partial** | #052 chips | AgentStatusLabel + status API |

## 5. Identity / settings / org

| Pharos 需求 | 状态 | aisdkagents | 接线 |
| --- | --- | --- | --- |
| Login / signup | **covered** | #135 sign-up-card（login 用同皮） | identity client；已有 login-03 block 可并存 |
| Invite accept | **covered** | #141 | invitations accept |
| Org switch | **covered** | #153 + #123 brand | selectTenant |
| Members / invites | **covered** | #150、#151 | invitations + tenant members |
| Profile / security / devices | **covered** | #154–156 | account settings；device code 页可仿 |
| Capabilities & permissions 屏 | **partial** | #049、#143、#195 | Node capabilities GET；缺 PATCH/kill switch |
| Skills / extensions UI | **covered**（皮） | #147–149、#045 | 待 OpenAPI |
| Notifications | **covered** | #125–132 | 产品未接可后置 |
| Billing | **covered**（皮） | #158–165 | 非当前基线 |
| Onboarding | **covered** | #134–142 | 可选 |

## 6. 建议采用顺序（皮肤）

1. **壳：** #123（进行中）→ #124 + #038（Channel/SA 主框）→ #039  
2. **聊天：** #037 + #001/011/002 → #024/027  
3. **Agent 卡：** #052、#088、#102、#108、#110/112/120  
4. **团队账号：** #153、#150/151、#154  
5. **自研补洞：** Kanban 板、Channel files 库、DSH session 框、Node directory 密度行、SA `card` part 与 Start discussion / computer-use（皮可用 Form/Approval/Progress，契约自研）

## 7. 明确不对齐 / 勿误用

| Catalog | 勿当成 |
| --- | --- |
| #066/067/127 *channel* | Pharos hosted Channel |
| #156 device-sessions | Machines/Nodes 目录 |
| Marketing / 大量 Admin governance | v1 产品壳 |
| Tools & Utilities Blocks（Jev/scrape 等） | Pharos UI 皮肤（除非以后做 demo agent） |

## 8. 与「全都覆盖了吗」的结论

- **壳、聊天、Agent/HITL 卡片、账号团队：** 基本能从 aisdkagents **点名对接**（含你说的 **agent 卡片 → #052**，tool/approval/result 一串）。  
- **Channel/Thread 协作模型、Kanban、Files 库、DSH Session、Node 目录、computer-use：** 皮肤只能**近似或自研**；能力靠 Pharos 后端。  
- **Super Agent 结构化 card part：** 皮肤有了，**消息契约仍是缺口**（见 super-agent-cards README §3）。

下一步落地时：每个新 UI 切片先写一行 `Pharos 面 → #NNN → API`，再仿皮接线。

## 9. 补充（全量 inventory 回填）

Pharos 面更细的清单与 aisdkagents **001–213 全表**已在会话 inventory 中扫完；下列是上文未单独点名、但对齐有用的条目。

| Pharos 面 | 状态 | aisdkagents | 备注 |
| --- | --- | --- | --- |
| SA / agent 列表与失败置顶 | **covered** | **#050** agent-list | SuperAgent desk 通道/实例选择 |
| Chat / session 历史列表 | **partial** | **#035** session-list、**#036** session-tabs | 可仿 Recent；非 Node session inventory |
| 后台任务托盘 / 长任务 | **covered**（皮） | **#084** task-tray、**#083** research-job | ephemeral / remote action 进行中 |
| Browser / computer-use 监视 | **partial** | **#085** browser-session | 皮有；Pharos browser task API **gap** |
| 协作 handoff | **covered**（皮） | **#168** handoff-card | 传给队友；接协作 API 后置 |
| Agent gate（多种停问人） | **covered** | **#100** agent-gate | 与 #101/#102 一组 |
| 生成式表单 / 改参再跑 | **covered** | **#103** generative-form、**#104** edit-before-run | HITL / Start discussion 表单皮 |
| Guardrail 一行提示 | **covered** | **#105** guardrail-notice | 错误/拦截 footer |
| Usage 条（#123 底栏） | **covered**（皮） | #123 内嵌；也可 **#185** usage-meter | 计划首轮不做；需要时再挂 |
| Trace / run log（开发者） | **covered** | **#171–174** | 非 v1 壳；调试用 |
| iOS 双抽屉 + Approvals | **partial** | 同 Web 卡皮 #101/#102/#108 | 与 Web 共用 card catalog 意图 |

**Catalog 完备性：** AI components **213/213**（001–213 无洞）+ Blocks **154**（其中约 90 块偏产品 UI：Chat UIs / HITL / Artifacts / 部分 Agent Patterns）。
