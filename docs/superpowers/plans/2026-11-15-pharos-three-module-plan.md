---
summary: 工作台三模块现为 Sessions、Channels（含真实 Threads）、Machines；当前执行以 Channel 加 Thread 专项计划为准，保留各模块既有验收限制。
---

# Pharos 整体执行计划：Sessions、Threads、Machines

**2026-11-17 当前任务更新：** 用户已从 Machines 后续讨论转回协作设计，确定 Channel 主流 + 真实子级 Thread，并要求先计划与文档、再串行 agent loop。范围包含更名波及的 core/API、CLI、Web 和 Swift。旧 Threads Goal 已退役；[新设计](../../2026-11-17_channel-thread-design.md)、[八阶段计划](2026-11-17-channel-thread-implementation.md) 和[当前交接](../../handoff-channels-threads.md) 覆盖下文旧的“当前任务”和群聊命名。Sessions / Machines 的验收未因此完成。


**给接手 Agent：** 这是 Pharos 的总计划，三个模块都是主体。群聊唤醒与 GitHub 的具体工程步骤见[群聊专项计划](2026-11-15-thread-wake-github.md)；专项计划服从本文的产品范围和依赖顺序。不要只做群管理员，也不要把本文件当作“功能已经实现”的说明。直接完成已授权的开发和验证，除非遇到真实的外部操作审批或不可获得的信息。

**目标：** 建成一个可在多台机器上使用的个人 Agent 工作台：Sessions 管一个 Agent 的工作会话，Threads 管人和多个 Agent 的通用群聊，Machines 管机器、会话发现和真实资源/额度；各模块共享可靠身份、原生连接、数据和状态。

**技术环境：** macOS 26+，SwiftPM，SwiftUI/WebKit 客户端，Rust Host 和 HTTP/事件接口，SQLite 持久化；`me.pai.pharos`，个人项目，`© 2026 Pai`。`webui/` 是网页源码，`Sources/Pharos/Resources/WebCanvas/` 是打包副本；现有 DSH 中心界面由 `webui-build/` 管理。

## 0. 交接现状与全局要求

- **2026-11-17 当前任务：Machines core/API。** 用户已转到 Machines，本轮不改 Web、Swift、Widget 或 CLI 源码。首批修复与真实/模拟边界见 [Machines 交接](../../handoff-machines.md) 和 [API 契约](../../2026-11-17_machines-core-api.md)。远端 owner transport、真实账号额度仍开放；Threads 真实模型 gate 保持 blocked，不得写成已完成。

- **2026-11-16 用户收敛要求：** 以 T3 Code 的成熟实现和已确认的 Session 协议为基线，只做 Pharos 必需的适配及已复现缺陷的最小修复；优先复用现成机制，避免自建调度框架、扩大复杂表单范围或穷举极端故障测试。核心接入、真实会话与问答/Queue 验收仍需保留，未测项明确记录。

- 2026-11-17 工作区基线 `main` / `dad3d4a`，有多处未提交改动和未跟踪文档；接手先查看 `git status --short`、`git diff` 和实际代码。**保护并接续现有改动**，不要 reset、清理或覆盖。行号可能变化，用 `rg` 找符号。
- 阅读仓库 `AGENTS.md`、[当前审计](../../2026-11-15_workspace-audit.md)、[协作设计](../../2026-11-17_channel-thread-design.md)、[消息模型](../../MESSAGE-MODEL.md) 和[群聊专项计划](2026-11-15-thread-wake-github.md)。根 `DESIGN.md` 仅为历史 stub；当前客户端是 `apps/web` / `apps/ios`，不是 Node-local / WKWebView mac 壳。源码与历史“DONE”不一致时以真实代码和验证为准。
- 保留人的控制：审批和提问必须由人处理；人类可自然语言发言和 @成员，不强制建话题或任务。不要实现强制角色卡、专用交叉审阅或辩论模式；功能讨论、交叉审阅、QA 可以是普通群聊内容。
- 测试允许适当启动真实 Agent 并消耗一定 token；记录真实 provider、版本、机器、Session 和脱敏证据。对外发消息、修改 GitHub 配置、推送、删除、历史改写等按仓库规则先获明确授权。凭据走 `credential-registry` skill，不在日志、参数、文件名或回复中输出密钥。
- 机器指标和额度不做主动定时轮询；使用现有事件/快照、页面按需读取和用户刷新。用户数据、当前 Session、未提交代码、群消息与已有看板不可为测试清理。
- 本计划完成标准：逐模块列出实现、真实测试、模拟测试、未验证项和风险；不能用 mock、退出码或界面外观代替实际后端/数据证据。GitHub 不可用、某 Agent 不支持恢复等要明确报告，不得伪造通过。

## 1. 三个并列模块与公共底座

```mermaid
flowchart TD
    Human[人类] --> Sessions[Sessions：单 Agent 工作会话]
    Human --> Threads[Threads：人和 Agent 的通用群聊]
    Human --> Machines[Machines：机器、会话发现、用量]
    Sessions --> Access[共享 Agent 接入：会话路由与生命周期]
    Delivery --> Access
    Access --> Native[ACP 与原生 Provider 适配器]
    Native --> Model[统一消息与事件模型]
    Model --> DSH[DSH 兼容消息与界面]
    Threads --> Delivery[群消息存储、正文投递和异常恢复]
    Threads --> Admin[每群 SuperAgent 与人类看板]
    GitHub[一群绑定一个或多个 GitHub 仓库] --> Admin
    Machines --> Host[各机器所属 Host]
    Host --> Access
    Host --> Widget[本机 Swift Widget]
```

### 公共底座：身份、原生 Session 与消息格式

- 每个可操作会话的身份至少可精确关联 `host / provider / Pharos session ID / native session ID`，群成员另有关联的 `member ID`。远端会话只由所属 Host 驱动；离线、身份冲突或未知时不猜测本机或其他 Session。
- **共享 Agent 接入层：** Sessions 和 Threads 共同使用同一会话能力；适配器连接 ACP 或厂商原生接口，按所属 host / provider instance / Session 精确路由，管理进程、状态、发送、恢复、事件、审批与能力。Sessions 负责单会话交互和用户 Queue/Steer，Threads 负责群消息及持久投递策略；HTTP、Web 和 Swift 只使用服务契约，不各写一套适配器。选择以实际能力和证据为准，不把 ACP 当作群消息存储，也不能向已退出的进程发送请求。
- 用户要求统一到 DSH 消息格式并复用 DSH 界面。核对现有 `CanonicalTurn/Step/Block`、Rust 映射、`webui-build/src/pharos-host/` 和 DSH 界面的实际输入；明确“原生 Provider → 统一模型 → DSH 兼容格式 → 界面”的契约。可以保留当前中间层，但必须保留实际文本、流式、工具、附件、审批、身份和无法映射的原始数据，不得伪造厂商能力。
- `rust/crates/pharos-http/src/services/real.rs` 既有独立 `SessionAdapterChoice` 又有正在完善的 `Auto` 多 Provider 装配；枚举、注册或模拟通过均不等于同机按实例创建、发送、恢复和审批已验证。接入层按 host/provider instance/session 路由，禁止回落到默认 Provider 或按 native ID 猜测归属。
- 各层分工：Provider 适配器负责原生协议；Host 负责会话和进程生命周期；群服务负责持久消息、逐成员投递与防循环；客户端负责展示和用户操作。浏览器与 Mac 原生桥共享同一服务语义，避免一边有按钮另一边不接线。

### Agent 接入层：结合现有代码的目标划分与迁移

1. **中立契约层。** 当前 `adapter-codex/src/session.rs` 定义通用 `SessionAdapter`、`PromptMode` 等，`pharos-session` 和其他适配器依赖 Codex 命名；`pharos-adapter-agy/src/session.rs` 又镜像同一契约，HTTP 用 `AgyAdapterShim` 转换。把可复用的接口、数据类型和错误语义提取到依赖方向中立的现有 `pharos-protocol`（或在评估依赖循环后新建小型契约 crate）；分别保留厂商专有实现与扩展。现有 `agent-core` 主要是另一套 JSON-RPC request/response 类型，不因为名字叫 core 就将全部运行时塞进去。不得在一次迁移中合并或丢失两套类型的不同字段和状态语义。
2. **Provider 驱动。** `adapter-codex`、`pharos-adapter-dsh`、`pharos-adapter-agy`、`pharos-adapter-cursor` 只依赖中立契约；逐步把当前位于 `pharos-http/src/services/{claude_adapter,opencode_adapter}.rs` 的 Provider 实现迁到合适的适配器模块。ACP 传输与通用会话可按需提取并复用于 AGY、Cursor 和长尾命令，厂商特性留在薄适配；不宣称当前已具备通用 ACP。
3. **宿主与会话编排。** 以现有 `pharos-session` 的 `SessionService`、`LifecycleStore` 和 Host bridge 为基础，负责 Session 归属、生命周期、可靠队列和恢复；将当前 `pharos-http/src/services/multi_provider.rs` 的实例注册及路由逐步移到中立的宿主/会话运行时，HTTP 层仅做请求映射和依赖装配。`pharos-http/src/services/session.rs` 是异步 API 服务契约，与 `pharos-session` 同名同步契约职责不同，迁移时明确边界，不机械合并。
4. **身份与能力。** 使用持久的 host / provider instance / Pharos session / native session 复合身份；同厂商多个实例、同 native ID、跨主机和重启均不串线。按目标实例而非所有适配器取并集暴露 Steer、恢复、审批等能力。审批/问题回执按所属实例和请求身份精确路由；当前 `MultiProviderAdapter::respond_native_question` 遍历试发的实现需要消除，不能误投给其他厂商。
5. **Threads 和 CLI。** `thread_delivery.rs` 已通过 `state.sessions` 访问会话能力，应继续复用同一服务入口；群消息保存、正文投递记录、成员权限、管理员和自动轮次留在 Threads。Agent 的 `pharos` CLI 加入/群内发言调用 Threads 服务；适配器不得实现自己的群消息协议或直接改群数据库。Sessions 人类 Queue 与 Threads 自动投递各自保存语义，但共同经过 Session 的串行化、审批阻塞和可观察的发送边界，禁止并发双发或互相绕开。
6. **实施顺序。** AGY 先完成正在进行的可靠投递、原有多 Provider 路由和回归，按上述依赖方向做局部调整；契约抽取、驱动迁移、通用 ACP 可分阶段提交，不为大重构暂停修复。迁移前后以实际调用者和持久数据验证 API/CLI、消息格式、旧会话恢复和 Web/Swift；记录必要的数据/API 迁移和不兼容变更。明确不修改用户未授权的其他工作。

**共同验收：** 两种以上真实 Provider、同 Provider 两个实例和跨 Host 同名/相同 native ID 的路由；直接 Session 输入及 Threads 正文投递使用同一接入；按实例能力显示 Queue/Steer/审批/恢复；审批回执只到所属实例；忙碌、断线、结果未知及退出恢复均不误投或盲目重发。真实测试与模拟测试分别记录。

**公共底座验收：**

- [ ] 使用至少两个实际可用的不同 Provider 验证同一产品中的会话归属、输入、历史、实时输出和真实能力；记录缺失或不支持项。
- [ ] 用真实 provider 数据和 fixture 验证 Provider → 统一消息 → DSH 界面的文本、工具、流式、审批、附件、历史和未知字段；检查真实事件/持久数据与 UI 是否一致。
- [ ] 测试本机与可用远端 host 的同名或相似 Session、身份冲突、离线与恢复，确认不串路；单元/模拟和真实端到端分别记录。

## 2. 模块一：Sessions

### 产品与技术路线

Sessions 是人和单个 Agent 的工作会话。一个 Session 的工作可以是编码、跨会话沟通、审查、评论或其他自然语言任务；参考 T3 Code 的成熟交互，保留更适合 Pharos 的实现。

### 参考对象与取舍

| 参考对象 | 可以借鉴 | Pharos 的选择 |
| --- | --- | --- |
| [T3 Code 输入框](https://github.com/pingdotgg/t3code/blob/main/docs/user/composer.md)、[ACP 接入](https://github.com/pingdotgg/t3code/blob/main/docs/user/providers-acp.md)及[驱动设计](https://github.com/pingdotgg/t3code/blob/main/docs/internals/adding-a-provider.md) | 服务端持有待发队列，运行时可选择 Queue 或能力允许的 Steer；通用 ACP 接入目录和本地命令、按需提供厂商薄适配，其他协议保留原生驱动。 | 复用成熟协议实现，不重复造轮子；保留 Pharos 的机器路由、DSH 消息界面及更好的现有原生能力。T3 的停止/重启后队列保持暂停策略作为参考，按下述 Pharos 可靠性契约验收，不盲目复制其 UI。 |
| [T3 Code 源码管理](https://github.com/pingdotgg/t3code/blob/main/docs/user/source-control.md) | 会话关联 worktree、查看改动、提交、推送和创建 PR 的完整体验。 | Pharos 显示真实能力和执行结果；外部写入与 worktree 删除按授权和数据状态处理，不因为参考产品支持就自动清理。 |
| 仓库已有 DSH 前端与 `docs/MESSAGE-MODEL.md` | 复用 DSH 消息展示、已有工具与流式交互。 | Provider 保持原生连接；统一映射到 DSH 兼容消息，不因为统一展示而抹掉原生能力或未知数据。已有 canonical 中间模型是否保留，以真实数据保真和实现成本验证。 |

### 接入规格与兼容矩阵

- **统一生命周期：** Host 管理每个 provider instance 的安装/认证状态、进程与会话；以 host、provider instance、Pharos session ID 和 native session ID 精确路由。实例间账号、工作目录、配置和凭据隔离；不得按默认 Provider 猜测已有会话的归属，也不得擅自接管其他桌面应用持有的会话。
- **原生与通用 ACP：** 优先沿用能力和恢复路径更好的原生实现；通用 ACP 覆盖兼容标准的长尾 Agent，提供可执行文件、逐项参数、工作目录及安全凭据引用，直接启动且不执行 shell 拼接。初始化时协商协议版本和能力，仅暴露该实例实际支持的功能。Registry、远端传输和自动下载安装须独立设计和验证，不假设现已具备；厂商特殊行为放在薄适配层，不污染通用协议层。
- **标准转换：** Session 接入层把原生/ACP 的会话事件转换为统一模型，再转换为 DSH 兼容格式；保留来源、原始扩展、事件顺序、工具、流式和真实审批，不凭空合成能力。Threads 调用 Session 的发送/恢复能力，自行管理群消息、权限、已读和轮次。
- **Queue 与 Steer 的契约：** Queue 是 Pharos 可靠持久队列：仅在当前回合结束且无审批阻塞时按序认领，支持编辑、排序、取消；每 Session 单条在途，结果不明时暂停并显式处理。Steer 是对当前活动回合的追加指导，仅在真实 Provider 已验证支持时显示；不等同取消、重启或静默改成 Queue。可选择队列项作为 Steer，但须原子处理移除与失败恢复；不支持时明确提示。
- **状态与恢复：** 区分空闲、工作、等待人类、连接失效、进程退出、未知结果；空闲时使用原连接，失效后按实际支持恢复原生 ID。恢复不成功应保留待发项并报告，不新建空会话冒充原会话；不主动轮询，优先用已有事件和用户按需刷新。
- 逐 Provider、版本和传输的 Queue、Steer、恢复、审批及测试等级见 [Backend 兼容矩阵](../../BACKEND-MATRIX.md#0-session-接入与消息能力现状2026-11-15)；审批和右侧面板细项分别以生成的 [HITL 表](../../providers/CAPABILITIES.md)和[面板表](../../providers/SURFACE-CAPABILITIES.md)为准。

### 功能细节

1. **会话列表与进入：** 展示会话标题、Agent、所属机器和真实状态；从活跃/已发现会话进入，支持按实际能力恢复历史。新会话流程选择在线机器、已安装/可用 Agent 和目录或 worktree；不可连接的项显示原因。
2. **会话内容：** 人类与一个 Agent 交互，渲染正文、思考、工具调用、工具结果、附件、流式更新和审批/问题；Session 的工作内容可自然变化，不强制固定主题。
3. **后续输入：** 当前回合运行时，默认行为以现有用户设置为准；若无设置，可采用 Queue 作为实施默认并可调整。队列项可编辑、取消及调整顺序；支持时可选 Steer。服务端持久保存，失败/未知清楚可见。
4. **恢复与同步：** 客户端重连、Host 重启和 CLI 退出分开处理；恢复必须指向原生 Session。会话运行中需要人处理时展示实际审批，不因后台消息代答。
5. **工作收尾：** worktree 状态、Diff、Commit、Push、PR、清理按真实能力显示；操作确认和授权遵循仓库及用户要求，失败保留证据。

- 创建/连接时选择机器、Agent 和工作目录或 worktree；展示活跃与可恢复的历史 Session，保留准确来源和原生 Session ID。支持真实 provider 能力范围内的历史、流式、工具、附件、模型/模式、权限和生命周期。
- Agent 工作时，后续消息可排队；只有主动选择 Steer 才按 provider 支持的方式插话。服务端持久拥有顺序队列，不依赖客户端存活；编辑、排序、取消、重启和多客户端应保持一致。附件如未支持持久队列，要在提交前明确提示，不得丢失。
- Session 结束一轮但连接仍活着时沿现有连接继续；CLI 或连接退出后按原生能力恢复**同一** Session。结果不明时不能盲目重复发送，也不能用新建空 Session 假装恢复。
- Worktree 工作流支持状态查看及用户主动触发的 commit、push、PR、清理；执行之前遵守仓库对外/不可逆操作授权规则。未认证、非 Git 仓库、脏 worktree 和不支持的远端动作要显示真实结果。

### 当前缺口与代码位置

`rust/crates/pharos-session/`、`rust/crates/pharos-http/src/services/{real,real_session,remote_session}.rs`、`rust/crates/{adapter-codex,pharos-adapter-*}/`、`Sources/PharosClientKit/`、`Sources/Pharos/UI/{Canvas,Shell}/`、`webui/{workspace,transport}.js`、`webui-build/src/pharos-host/`。当前队列已有 UI、部分持久化和原生接线，但发送/删除分开，服务端无完整去重与自动消费；原生 Git 和部分新控件尚未完全接通。详见[审计](../../2026-11-15_workspace-audit.md)。

### 执行与验收

- [ ] 核实 T3 Code 当前跟进队列与原生接入思路，对照已有实现，列能力矩阵并完成按机器/Provider/Session 的真实接入；不为模仿 T3 牺牲现有更好的能力。
- [ ] 实施通用 ACP 配置和能力协商，验证至少两个不同的标准 ACP Agent；对原生/ACP 双路径比较实际能力，不支持的选项明确隐藏或报错。不得把独立厂商适配器的存在当作通用接入已完成。
- [ ] 分 Provider 验证 Queue 顺序、取消/编辑、应用和 Host 重启、重复请求、未知结果；分别验证活跃回合 Steer 的实际效果和不支持时的处理。记录软件版本、路径、证据和未验证项，及时更新兼容表。
- [ ] 完成 DSH 兼容的消息适配，真实数据覆盖文本、streaming、工具、附件、权限、历史与保留字段；不重复创建第二套会话 UI。
- [ ] 修复服务端队列的领取、确认和重启恢复；测试顺序、编辑、删除、多客户端、审批暂停/恢复、CLI 关闭、发送结果不明与附件；原生和 Web 语义一致。
- [ ] 针对实际可用的 Codex、DSH、AGY、Cursor ACP 等分别测试：CLI 活着正常等待时下一条输入；真实 CLI 退出后按支持能力恢复相同 Session；不支持时真实显示。每家记录版本、原生 ID、命令/事件证据，mock 单独列示。
- [ ] 对用户主动发起的 Git/worktree 操作验证真实可用性、权限失败和脏数据保护；不自动 push、建 PR 或删工作目录。

## 3. 模块二：Threads

### 产品与技术路线

Threads 是人和多个 Agent 的通用群聊；人类可以直接用大白话发消息、@一个或所有 Agent，随时改变讨论内容，无需创建话题或任务。可通过一句话提示引导外部 Agent 真实入群。交叉审阅、功能讨论和 QA 可作为普通对话，但不做成强制专用模式。

### 参考对象与取舍

| 参考对象 | 可以借鉴 | Pharos 的选择 |
| --- | --- | --- |
| [Pachat](https://pachat.ai/)及[接入说明](https://pachat.ai/install.md) | 多 Agent 与人共同聊天和易复制的接入提示。 | 保持群聊通用，不引入强制角色卡、交叉审阅或辩论模式；不照搬其定时收件箱检查。外部 Agent 必须实际具备接收投递和 CLI 回复能力才能称为已接通。 |
| [ACP v1 回合](https://github.com/agentclientprotocol/agent-client-protocol/blob/main/docs/protocol/v1/prompt-turn.mdx)和[会话](https://github.com/agentclientprotocol/agent-client-protocol/blob/main/docs/protocol/v1/session-setup.mdx) | 对支持 ACP 的 Agent 发送后续输入、按其声明的能力恢复 Session 和处理权限请求。 | 群消息存储、逐成员投递和送达确认由 Pharos 负责；ACP 本身不保证群聊、唤醒已退出的进程或所有厂商兼容。其他 Provider 使用已验证的原生路径。 |
| [DeepSeek SuperAgent 面板](https://github.com/deepseek-ai/dsh-superagent-prototype/blob/main/docs/005-panel.md) | 每群协调任务、让需要人处理的事项优先可见、从异常追溯到来源。 | 一个群选择内置管理员或 Grok Bot；普通聊天仍直接进行。只把需要人处理的重要事项送看板，避免把整个原型或其单仓库产品模型搬进 Pharos。 |

### 功能细节

1. **创建和成员：** 人类默认在群里；可以绑定已存在的 Agent Session，显示成员、所属机器和真实在线/等待状态。群消息、成员和上下文按群隔离；绑定和解除绑定不误送历史消息。
2. **发消息：** 人类直接聊天或 @一个/所有 Agent；群消息持久保存，逐目标显示存储、待发送、结果未知、读取/回复或失败等有证据的状态。显式 @所有人的初始投递不被自动交流上限截断。
3. **入群：** 生成一段现成提示，指导外部 Agent 安全连接、识别成员、接收直接投递和通过 CLI 回复；提示要指向真实可达的能力，不能只给空壳命令或远端不可访问的本地地址。
4. **唤醒与人类处理：** 正常等待时用现有连接直接投递群消息；CLI 退出时按所属 Host 和 Provider 恢复原 Session 后投递；等待审批时保留消息并将真实问题送到该群看板，人类处理后按事件补投。失败或身份不确定时保留并报告，不能虚报送达。
5. **管理员：** 群可选 Pharos 内置 SuperAgent 或 Grok Bot。管理员可以引导讨论、分派任务和汇总结果；人类可以随时加入或直接下发任务。切换管理员保留历史与未完成工作，不偷偷双重派发。
6. **人类看板：** 显示需人决定的重要事项、原问题/选项、成员、来源与可执行的处理动作；普通聊天、状态变化和普通 PR 不制造待办。处理失败保留原事项。
7. **防无限交流：** 使用简短提示词引导 Agent 聚焦、避免重复并及时结束，同时由程序对自动消息链强制最大交流次数。计数在持久路由层，覆盖管理员和普通 Agent；重试、重启、群发和重复事件不能绕过。人类发言不受阻，明确的人类新输入可开启新链。
8. **GitHub：** 每群绑定一个或多个仓库；PR、评论及经配置的事件以可追踪来源交给该群管理员，由其派给成员。事件去重、权限、异常和需要人升级必须可见；不默认自动向 GitHub 发言或提交。

- 群消息由 Pharos 持久保存，并以成员为单位记录目标和投递状态。后台通过 ACP 或已验证的原生 Session 连接直接投递带群名、发送者、消息 ID 和正文的上下文；Agent 通过经授权的 Pharos CLI 发群消息。正常空闲输入不另发读群通知。区分已存储、待发送、在途、已被 provider 接受、结果未知、已回复及失败；不要推断 Agent 已理解或处理。
- CLI 活着且等待普通输入时走现有连接；CLI 关闭、连接失效或 Session 失活时，在所属 Host 恢复原 Session 后投递正文。等待人类审批时保留消息，把需人的事项放在该群人类看板；真实人类处理并经 Provider 确认后，事件触发补投。不能自动批准或将超时当作未送达后盲目重试。
- 每个群可不配置管理员，也可选择 Pharos 内置 SuperAgent 或 Grok Bot。管理员组织自然语言讨论、派活和跟进结果，隔离不同群；人类也能直接发任务。参考 [DeepSeek SuperAgent 面板](https://github.com/deepseek-ai/dsh-superagent-prototype/blob/main/docs/005-panel.md)：只把真正重要、需要人处理的事项放到看板，问题和失败能找到来源和动作。管理员切换不能丢任务或静默重复派活。
- 防止无限聊天采用**提示词 + 程序最大交流次数**：提示词让 Agent 聚焦并适时停止；程序在逐成员消息路由层对自动回复/派发链路强制上限，覆盖普通 Agent 和两种管理员。人类发言永不被该上限拦截；人类明确 @所有成员时，初始消息应送给所有明确目标，后续自动往返单独计入额度。重试、群发、重启、迟到回复不能绕过；达到上限保留历史并提示原因。
- 一个群可绑定一个或多个 GitHub 仓库，PR 等事件进入所属群的 SuperAgent，由它按真实权限与群成员派活；普通事件不自动打扰人。事件身份、签名、去重和来源归属需验证，未授权不得代用户修改远端仓库。

### 当前缺口与专项计划

当前工作区正在并行修复群投递、CLI 和审批链路，旧审计和既有 ID-only 读群实现不代表新路线已完成。实施者先检查当前 `rust/crates/pharos-thread/`、`pharos-http/src/services/thread_delivery.rs`、`router.rs` 与 `pharos-cli/`，在保留未提交工作的前提下迁移到直接正文投递及 CLI 发言；逐项工程与测试见[群聊专项计划](2026-11-15-thread-wake-github.md)和 [Backend 兼容矩阵](../../BACKEND-MATRIX.md)。

### 执行与验收

- [ ] 让消息及逐成员投递在可靠持久边界中一致提交；保证重启恢复、并发领取、身份变更、未确认结果和重复事件下不丢失、不误投、不盲目重发。
- [ ] 实现后台向对应 Session 投递标明来源的群消息正文，及 Agent 通过有权限的 Pharos CLI 发言；验证实际 provider 输入和 CLI 调用，而非只验证提示词。覆盖可用连接、退出恢复和不可恢复/不可达的真实状态。
- [ ] 实现群人类看板、真实审批/提问操作和处理后事件触发补投；支持内置与 Grok Bot 管理员，验证不同群身份、状态和管理员切换不串线。
- [ ] 程序化限制所有自动交流链；测试两个普通 Agent 无管理员介入互相回复、多目标扇出、事件重放、重启和人类后续发言。提示词提供结束引导，但不能取代硬上限。
- [ ] 在真正的本机 Agent 上逐家测试正常空闲、CLI 退出恢复、群正文实际送入/CLI 回复和审批后补投；用户允许适度 token 消耗。不可用或不支持的 provider 明确标注，不用模拟证明端到端。
- [ ] 以上群聊基础验收后，完成多仓库绑定、GitHub 事件接入、每群 SuperAgent 派活、低打扰人类看板；先用本地事件测试，再在获得所需外部授权后验证真实仓库链路。

## 4. 模块三：Machines

### 产品与技术路线

Machines 展示每台机器的可发现 Session、真实可获取的账号用量/余量和机器状态。参考 Magpie 的会话发现与数据来源思路，不默认其每项能力都适用于 Pharos 或所有厂商。

### 参考对象与取舍

| 参考对象 | 可以借鉴 | Pharos 的选择 |
| --- | --- | --- |
| [Magpie](https://github.com/yetone/magpie) | 多 Agent 会话、token 使用和各账号/额度窗口的汇总方式；其 README 同时描述会话、用量和额度功能。 | Pharos 按所属机器和真实来源展示；不引入 Magpie 整个网关、菜单栏或未经验证的数据采集方式。发现的局部 token 不等于账号余量，不能计算假的配额。 |
| macOS SwiftUI / WidgetKit 与仓库 `Sources/PharosWidget/` | 本机快照和系统桌面小组件。 | Widget 使用生产快照、不把示例值当真；远端机器信息由所属 Host 提供，小组件只承担本机余量/状态展示。 |

### 功能细节

1. **机器列表：** 本机和已接入的其他机器有稳定身份、名称、在线/离线和最近可用信息；切换机器时不能显示上一台机器的指标或会话。
2. **会话发现：** 在每台机器上只读、增量发现支持的 Agent 会话，区分活跃和历史、来源及是否可恢复；选择历史会话后通过真实支持的路径继续。
3. **账号用量：** 按机器和 Provider 显示真实可用的 token、额度、剩余量、重置时间与数据来源；未登录、未提供或缓存过期如实提示，不展示私密凭据。
4. **机器资源：** CPU、GPU、内存、磁盘分别显示可采集的占用和采样时间；不能采集的字段显示不可用，区分百分比和容量。
5. **刷新与 Widget：** 优先消费已有状态/缓存、打开页面按需读取、人类手动刷新；不增加定时网络或采样轮询。Swift Widget 读取本机可信快照，空值和过期清楚可见。

- 由所属 Host 在明确允许的目录中增量、只读发现活跃和历史 Session，合并时保留机器、Provider、原生 ID、来源、可恢复性和采样时间。目录不可读、主机离线、厂商不支持必须显示真实状态，不当成空列表。
- 展示每台机器各 Agent 已登录账号**真实提供**的 token 用量、余量、额度和重置时间；Session 局部 token 消耗与账号剩余额度分开。没有可信来源就显示不可用，不能根据会话数或不完整用量合成百分比。
- 展示 CPU、GPU、内存和磁盘使用；不同平台可用性和采样口径不同，显示采样时间、来源和不支持状态。本机及远端 Host 的数据不能混淆。
- 数据来自已有缓存/被动事件、打开页面时按需读取或人类显式刷新；不为了机器指标或额度新增定时网络/硬件轮询。Swift WidgetKit 显示本机真实额度/状态快照；占位示例不能伪装成真实数据。

### 当前缺口与代码位置

`rust/crates/pharos-http/src/{hosts,machine_discovery}.rs`、`Sources/PharosClientKit/Models/{ClientMachineModels,QuotaSnapshot}.swift`、`Sources/Pharos/UI/Shell/PharosMainShellView.swift`、`Sources/PharosWidget/PharosWidget.swift`、`webui/workspace.js`。当前已去掉虚构的额度百分比及 Mac 端定时获取机器指标，但真实多机账号余量、远端数据链路和生产 Widget 仍需验证。

### 执行与验收

- [ ] 核对 Magpie 相关实现和各 provider 当前真实数据源，完成增量发现、来源与失效语义；以实际扫描结果和错误输入测试验证，不递归扫描整个 HOME。
- [ ] 建立真实额度/用量采集和可信度矩阵，清楚区分用量与余量；至少验证本机和一个实际可用远端 Host，无法提供的厂商显示原因。不能引入泄露凭据的读取或日志。
- [ ] 验证 CPU/GPU/内存/磁盘在支持的平台有正确单位和采样时间，不支持则为空；断网、切机器、显式刷新和缓存过期均不展示其他机器的数据。
- [ ] 验证真实安装的 Widget 使用 App 写入的**本机**可信快照，扩展权限、空值、过期、系统刷新和显示一致；检查后台无新增定时网络采样。网页、API、Widget 对同一来源显示一致的数据。

## 5. 横向体验：blob 头像和界面结构

- 继续使用已有 `blob-avatar@2.2.0` 及其 MIT 归属；身份应稳定，状态变化映射到合适表情，遵循减少动态效果设置。群成员堆叠/紧凑布局仍需真实 WebKit 和无障碍验证。
- 已修复详情重绘时部分头像清理；检查切群、频繁状态变化、主题变更、缩放、无成员/大量成员和低性能情况下资源释放。不要以快照或纯字符串测试代替真实挂载行为。
- 以现有界面为基础拆分职责：视图渲染、交互状态、原生桥、服务/API、Provider 适配和持久层各自拥有清楚边界。优先修复重复的状态或行为分歧，不为重构而重构；保持界面精简，不重复解释显而易见的标签。

## 6. 执行顺序、测试与完成条件

1. **基线与共同接入：** 保存当前工作区状态；核对现有真实能力、DSH 格式映射、host/provider/session 身份和 blob 状态。修复会阻止群聊测试的公共底座；与原 Session 工作共享实现。
2. **Threads 基础优先：** 按[群聊专项计划](2026-11-15-thread-wake-github.md)完成正文可靠投递、CLI 发言、正常连接/退出恢复、审批看板/补投、两种管理员和程序防循环。不要把未验证的模拟测试记成完成。
3. **GitHub 群协作：** 仅在群聊可靠投递具备生产基础后，完成多仓库绑定、事件接入、SuperAgent 派活和低打扰看板。需外部授权的测试按权限边界执行。
4. **Sessions 与 Machines 剩余项：** 完成第 2、4 节未随公共底座解决的队列、原生接线、真实数据、被动刷新及 Widget；三个模块分别验收，不因为群聊完成就宣布整个产品完成。可提前执行与步骤 2 无依赖的只读调研和本地测试。
5. **整体回归：** `cd rust && cargo fmt --check && cargo test --workspace`，仓库根目录执行 `node --test Tests/WebCanvas/*.test.mjs`、`swift build && swift test`；确认 WebCanvas 同步且不覆盖用户文件。必要时按项目已有完整检查补充 lint/build。
6. **真实体验验收：** 在 macOS App 中测试三栏、跨机器选择、Session 恢复、群聊天/审批/唤醒、管理员切换、防循环、机器真实指标和 Widget；核对数据库、后端事件、Provider 收发和屏幕，不以 UI 外观替代后端验证。
7. **交付：** 更新当前审计和 `docs/handoff.md`，证据写 `internal/evidence/`；明确每个 provider、机器、GitHub 和 Widget 的真实/模拟/未验证清单、已知故障和迁移要求。默认不提交或推送用户未要求的改动。

## 7. 最终检查清单

- [ ] 三个模块均有真实实现、测试和清晰未支持状态；单 Provider 运行不能冒充多 Provider。
- [ ] 人类可直接在群里沟通；内置/Grok Bot 管理员与每群看板可用，普通消息不制造人类待办。
- [ ] 提示词引导停止，程序上限阻止 Agent 无限自动往返；人类和 @所有成员的显式输入不被误拦。
- [ ] CLI 活着与关闭的两条路径分别测试；审批前保留、审批后补投得到真实证据。
- [ ] GitHub 仓库事件去重、权限与群归属可验证，外部操作有明确授权。
- [ ] 各机器指标/额度有真实来源和采样时间；本机 Widget 不展示虚构额度，不引入定时轮询。
- [ ] 头像、Web/Swift 桥与界面状态释放经过实际交互回归；记录尚未验证的边界。


## Sessions: HTTP agent process lifecycle decision (2026-11-16)

DSH and OpenCode HTTP services are started and owned directly by Pharos, following T3 Code; tmux is not part of their hosting path. Start on demand, share per configured instance, and close an unused shared server after a 30-second idle period. Normal Pharos exit stops its servers. After an abnormal exit, verify the previous owner and recorded process identity before cleaning up a Pharos-owned orphan; never signal a foreign process. On next use start a new server and resume the persisted native session, with interrupted turns marked unknown and pending queue items preserved. Active turns and pending approvals keep a server in use.

This is the target product decision, not a claim that migration or real-provider regression has already passed. Protocol versions, safety boundaries and evidence requirements are maintained in [the HTTP server design](../../2026-11-16_http-agent-server-design.md).
