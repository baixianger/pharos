---
summary: 旧版群聊唤醒计划保留历史与验收证据；当前范围和 Channel 加真实 Thread 迁移以 2026-11-17 新计划为准。
---

# 群聊唤醒与 GitHub 群协作执行计划

**Superseded execution entry point:** Continue with the [Channel + Thread plan](2026-11-17-channel-thread-implementation.md) and [handoff](../../handoff-channels-threads.md). The old core/API-only restriction and group-level Thread name below belong to the earlier task; the new user request includes affected clients. Existing real-provider blockers remain open; this does not authorize new GitHub automation.


**给接手 Agent：** 用户于 2026-11-17 在 Sessions API 收尾后明确启动 Threads 工作，本轮仅限 core 和 API endpoints，排除 Web/Swift。复用现有 CLI，不修改 CLI 源码，除非用户另行明确扩大范围。不接手或重开 Sessions 的 UI 和额外 Provider 验收。当前实现与真实/模拟边界见 [Threads 交接](../../handoff-threads.md) 和 [核心 API 契约](../../2026-11-17_threads-core-api.md)。下文保留完整产品计划，不表示其全部阶段都在本轮授权范围。不要使用子 Agent，除非用户或上级明确允许。

## 当前队列与 review（更新于 2026-11-17）

- **已交接：Sessions API。** [Sessions 交接](../../handoff.md) 和 [56 路由审计](../../2026-11-17_session-api-audit.md) 保留认证、Provider 和 UI 限制；不能将 API 收尾写成所有真实 Agent 全面验收。
- **当前：Threads core/API。** 入群与绑定、同一 Agent 多群、可靠投递/恢复、成员 hooks、管理员与群看板的后端契约；不改 Web、Swift、CLI 源码或 GitHub 接入。
- **review：** [2026-11-16 架构与研究记录](../../../internal/reviews/2026-11-16_threads-acp-native-cli-review.md) 是当日快照，失活唤醒与 hooks 已在本轮研究并实现核心 API。最新状态和剩余项以 Threads 交接为准，历史未完成项不得直接当作当前源码结论。
- **验收边界：** 本地真实 HTTP/SQLite 与模拟适配器分别记录；用户已批准限定 OpenCode 探针，实际启动停在执行环境禁止进程身份检查，尚无真实 Agent 群回复。该阻塞单列，继续推进不依赖它的 core/API 工作；已补管理员 Session 切换的事务保护及入群提示的实际地址与 URL 校验。跨主机凭据通道仍不支持。

以上当前范围覆盖下文历史阶段顺序和“先做群聊 UI/再补 Sessions”等安排；阶段 B GitHub 与 Web/Swift 接线仍留给后续明确任务。完整产品范围不因此缩减，但本轮不悄悄扩张。

**目标：** 群消息先可靠保存，后台通过 ACP 或原生 Session 连接直接向目标 Agent 投递带来源的群消息正文，Agent 用 Pharos CLI 发言；正常空闲时走现有连接，连接失效或 CLI 退出后恢复原 Session；等待人类的事项进入该群看板，处理后自动继续。之后支持一个群绑定多个 GitHub 仓库，让事件进入该群 SuperAgent，由其派活，只有真正需要人的事项出现在人类看板。

**技术栈：** Rust 2024 / Tokio / Axum / SQLite；SwiftPM / SwiftUI / WebKit；`webui/` 中的 JavaScript。macOS 26+；个人项目，bundle ID `me.pai.pharos`，不得引入公司身份。

**依据：** 先阅读仓库 `AGENTS.md`、[现状审计](../../2026-11-15_workspace-audit.md)、[消息模型](../../MESSAGE-MODEL.md)、[协作设计](../../2026-11-17_channel-thread-design.md)。（旧「纯 Agent 工作台」目标文档已删除；勿按 Node-local / WKWebView mac 壳实现。）第三方仅参考：[ACP 会话生命周期](https://github.com/agentclientprotocol/agent-client-protocol/blob/main/docs/protocol/v1/session-setup.mdx)、[Pachat 接入](https://pachat.ai/install.md)、[DeepSeek SuperAgent 面板](https://github.com/deepseek-ai/dsh-superagent-prototype/blob/main/docs/005-panel.md)、[T3 Code 输入框](https://github.com/pingdotgg/t3code/blob/main/docs/user/composer.md)。不要将参考产品的所有设计当作兼容目标。

## 目标产品结构与技术路线

这是用户确认的**目标结构**；下列路线不代表当前所有部分已经实现或通过验收。

```mermaid
flowchart TD
    U[人类] --> S[Sessions：单 Agent 工作会话]
    U --> T[Threads：通用群聊]
    U --> M[Machines：机器、会话和用量]
    T --> SA[每群 SuperAgent 与人类看板]
    T --> D[逐成员可靠投递与唤醒]
    D --> S
    S --> A[各 Provider 原生 Session 适配]
    A --> C[统一消息与事件模型]
    C --> V[DSH 消息格式适配与复用的 DSH 界面]
    M --> H[机器所属 Host 的发现与指标]
    H --> W[macOS 本机用量 Widget]
    G[一个或多个 GitHub 仓库] --> SA
```

### Sessions：原生接入、统一展示

- **产品职责：** 人与单个 Agent 的工作会话；主题由该 Session 的实际任务决定，可以是跨会话沟通、代码工作、审查或评论。参考 T3 Code 的好体验，但保留更适合 Pharos 的实现。正常输入、排队、插话、历史、工具、权限、恢复与 Git 工作流都应沿所属 Session 路由。
- **接入层：** 保留各 Provider 的原生能力和标识；例如 Codex app-server、DSH Host、AGY/Cursor ACP、Claude/OpenCode 现有适配器。支持 ACP 的 Agent 优先复用标准与成熟实现，不强行把不支持 ACP 的厂商伪装为 ACP。按 Session 所属机器和 provider 选择连接，不能跨机器猜测 Session ID。
- **统一消息：** 用户希望统一到 DSH 消息格式并复用 DSH 界面。现仓库已有 `CanonicalTurn/Step/Block` 与 DSH 前端映射，并非已经证明全链路直接使用 DSH 原生格式。执行者先核对 `docs/MESSAGE-MODEL.md`、`Sources/PharosClientKit/Models/CanonicalSessionModels.swift`、`webui-build/src/pharos-host/` 中实际实现，确定以 DSH 兼容格式作为界面输入的契约和转换位置；如保留 canonical 中间层，必须证明它能输出 DSH 所需消息，并保留不可直接表达的原始数据，而不是悄悄另搞一套 UI 格式。
- **能力与保真：** 保留来源、turn/step、文本、思考、工具、附件、审批和流式更新；不能把不存在的能力编造为已支持。未知厂商字段按真实数据保留；按真实 fixture 和实际 Agent 双向验证格式、历史、流式增量及审批。关注 1:1 Session 的工作消息，群聊不把丰富执行日志强塞进普通聊天气泡。

### Threads：通用群聊、可靠送达、每群管理员

- **产品职责：** 人与多个 Agent 的通用群聊，允许一句话提示邀请外部 Agent；不添加专门的角色分工、交叉审查或辩论产品模式。
- **通信：** ACP 是支持 ACP 的活跃 Agent 的优先标准通信方式；先复用现有适配器与成熟实现。是否有可工作的 ACP 与恢复能力由真实 provider 决定：Codex、DSH 等可以由已验证的原生连接承载，不要把“Threads 底层用 ACP”误写成所有 CLI 均已有 ACP 或 ACP 自带群消息送达。Pharos 自己负责群消息持久化、成员寻址、逐目标送达/读取确认与跨 host 路由。
- **唤醒：** 对等待普通输入的活跃连接直接投递带来源的群消息正文；CLI 关闭、连接失效或 Session 失活时，由所属 Host 根据实际 provider 能力恢复原 Session，再投递正文。对于不支持恢复、远端掉线、连接结果不明和进程崩溃等情况，持久保留并显示真实状态；不凭超时盲目重复发送。
- **SuperAgent：** 每个群有独立的管理员配置、身份、上下文、消息/任务来源和人类看板；支持选择 **Pharos 内置 SuperAgent** 或绑定 **Grok Bot 担任 SuperAgent**。管理入口让人明确选择并看到当前模式和连接状态；未配置、无法连接或能力不足时如实显示，不冒充管理员在线。管理员组织群话题、向成员下发任务并跟进结果；人类也可以提出话题和任务。功能讨论、交叉审阅及 QA 是可以由人或管理员发起的普通话题/任务，不强制设为独立产品模式。不同群的数据、权限与任务不得串线。它是群内可追踪的协调者，不等于现有 `dispatch_thread_superagent` 路由已完成。参考 DeepSeek SuperAgent 面板“先处理需要人的事项、问题可追溯、失败可重试”的原则。
- **普通群聊与自动往返上限：** 人类可以直接用自然语言在群里发消息、@一个或所有 Agent，话题随时可以改变；不要求先创建任务、填写目标或切换话题。防止无限聊天必须由**程序在消息路由和投递层强制执行**，不能只依赖管理员、Agent 的提示词或自觉停止。所有会触发 Agent 的自动消息（包括成员互相回复、管理员派发及自动重试）都必须经过同一限制；人类消息正常保存和发送，不因为自动上限而被丢弃或拦截。内部只保存可靠性必需的链路关联和计数，不给普通聊天增加任务管理界面或流程。
- **限制作用域和触发：** 以人类发言或其他经授权的外部触发为一条独立自动链路的起点，消息的回复/派发携带其链路关联；为每条链设置有限、可配置的自动投递上限。人类明确 @一个或所有成员的初始投递不消耗自动额度，不因上限而少发给被选成员。之后 Agent 自动向多个成员扇出时，对每个实际自动目标分别占用一次额度，避免通过群发绕过限制；重复事件和同一条已记录投递的重试不重复计数，但也不能借重试产生新目标绕过限制。没有可信来源链的自动消息不能重置额度。额度检查与持久记录必须原子执行；服务重启、多进程竞争及迟到回复仍遵守同一上限。达到上限后消息历史保留，停止进一步自动投递并显示已停止的原因；人类后续主动发言可以开启新的独立链路，既有待审事项和未确认消息不因此删除或误标已读。具体上限作为实现配置选择并在测试中固定，不假装用户已经指定数值。
- **优先级：** 人类和 SuperAgent 在群里正常收发消息、@成员、分派和回答，就是话题沟通的基础；不另做话题管理、任务管理或多轮讨论产品。程序化防循环属于群消息投递的基础保障，覆盖普通 Agent 互发，不以管理员是否在线或自动多轮功能是否开启为前提。
- **提示词 + 最大交流次数：** 向参与群聊的管理员和 Agent 提供简短提示词：围绕当前对话提供有用信息，避免重复、无意义的互相确认，完成后自然停止。系统同时对每条自动对话链强制最大交流次数；提示词负责引导，程序计数是不可绕过的硬上限。测试中既检查提示词包含这些要求，也检查 Agent 无视提示时系统仍在上限停止；不以提示词内容证明防循环已生效。
- **两种管理员的接入与切换：** 内置模式复用 Pharos 自己的管理能力，明确其实际使用的模型/Session、能力与失败状态；Grok Bot 模式复用现有 `pharos-grokbot`、真实连接与正文投递能力，按群隔离接收事项并通过 CLI 发言，不把一个显示名或 webhook 的 2xx 当作已消费。为每个群保存所选模式、真实成员/Session/host 身份与能力；相同 Grok Bot 服务于多个群时必须隔离上下文和权限。用户切换管理员时，保留历史、看板和待投递事项；已领取但结果未知的工作需先对账，不能自动复制给新管理员造成重复派活。默认模式与首次配置方式应按当前产品设计核对，不能假设 Grok Bot 已经可用。
- **人类看板：** 只显示需人决策的重要事项、真正的审批/问题和重要失败，不把普通通知、普通工作进展或每个 PR 变成人类打扰。使用实际审批/问题原有决策入口并保留来源；用户允许通过 Skill/提示词让 Agent 上报看板，但系统仍须验证身份、状态、去重、隐私和可靠投递。

### Machines：发现、真实用量、被动采样和本机 Widget

- **产品职责：** 展示机器及可发现的 Session，参考 Magpie 的发现思路；按机器展示该机器登录的各 Agent 账号真实可用的 token/额度余量，以及 CPU、GPU、内存和磁盘状态。会话发现应由该机器的 Host 执行，限制可读目录，合并活跃和历史会话，保留来源、过期和失败状态。
- **真实数据边界：** token 用量、账号配额百分比和剩余量是不同概念。只有 Provider/本机可信数据源真实提供时才展示数值与重置时间；扫描到的部分 Session token 不等同账号余量，不能按会话数估算额度。远程不可达、未登录、不支持、无数据、采样过期须清楚显示。当前代码已移除合成百分比；实际多机器账号余量尚未验证。
- **被动刷新：** 不为机器指标或账号余量主动做定时高频网络轮询。读取现有缓存/事件、打开页面首次按需获取、用户显式刷新；显示采样时间和来源。不得为 Widget 偷偷增加后台网络轮询；遵守系统调度并读取可信本机快照。
- **Widget：** Swift/WidgetKit 扩展显示**本机**账号余量及适合小组件的状态；以 `Sources/PharosWidget/` 和 `QuotaSnapshotStore` 的真实共享快照为数据源，先核对当前 App/扩展沙箱与数据路径、刷新触发和无数据状态，再实机验证。不能用 sample 值当真实余额；历史小组件代码不等于数据链路已打通。

### 结构验收补充

- [ ] 通过一次真实多 Provider 输入→原生适配→统一消息→DSH 界面渲染的贯通测试，核对文本、工具、流式、历史、审批和未知字段；不宣称未覆盖的 Provider 已支持。
- [ ] 验证两个群分别绑定不同管理员、成员、看板和仓库；同一 Agent 在不同群的消息、审批和 GitHub 事件不会串线。管理员退出或恢复后可找回该群状态。
- [ ] 分别对内置 SuperAgent 和 Grok Bot 管理员验证配置、群消息读取、成员派活、需要人处理时的看板事项、进程/连接退出恢复及重复事件；覆盖管理员切换时待处理和结果未知的任务。真实 Grok Bot 或 webhook 不可用时标记未验证，不能以模拟回归宣称真实接通。
- [ ] 验证管理员及人类分别发起功能讨论、交叉审阅和 QA 任务；轮次到上限后自动派发停止，重复回调、断线恢复和 Agent 相互回复都不会继续增加自动轮次；人类仍可查看结果并明确发起后续话题。
- [ ] 验证本机及至少一个实际可用的远程 Host 的 Session 发现、可用的真实 token/额度来源及 CPU/GPU/内存/磁盘；缺失项显示不可用；观察网络与采样不发生定时轮询。检查真实 macOS Widget 的快照及刷新。
- [ ] 用户明确允许真实测试期间适度唤醒 Agent 并消耗一定 token。真实测试须记录 Agent/version、host、Session、输入、事件和脱敏证据，控制测试规模；未经额外授权仍不得向第三方发送消息、推送、删除或修改外部仓库设置。

## 0. 接手前状态和硬约束

- 当前基线提交：`c67ef6e`，`main`；工作区**有未提交改动**，包括 WebCanvas、Swift shell、`pharos-http`、`pharos-thread`、适配器和文档。先运行 `git status --short`、`git diff`；不得清理、重置、覆盖或替用户提交这些改动。代码行号可能变化，用 `rg` 定位。
- 现有 `docs/handoff.md` 早期“全部完成”是历史记录，不能作为当前验收。审计文档列出了未完成的队列和机器功能；本计划不要求先重构这些无关功能。
- 用户决定：群聊是通用群；**不要**实现强制的群内角色卡或专用交叉审查/辩论产品模式。人类或管理员仍可把交叉审阅、功能讨论、QA 作为普通话题发起。人类注意力有限，不要把普通通知都变成看板待办。允许用 Skill/提示词引导 Agent 通过 CLI 发言和提交看板事项，但提示词不能替代可靠存储、真实权限或投递确认。
- 正常空闲和等待审批不同；一轮结束不等于 CLI 退出。审批、提问必须由真实人类回答，不能自动允许，也不能因群消息绕过。Pachat 使用轮询补偿的部分不照搬；用户要求机器数据和工作流避免主动轮询。允许对已建立连接进行事件驱动恢复，具体退避和人工重试必须可见。
- 一个群可关联多个 Session；一个成员必须有精确的 host、provider、Session 和 member 身份。跨机器必须到 Session 所属 host 执行；离线、身份歧义、缺权限或不支持恢复时保留消息并显示真实状态，绝不猜测本机或创建全新 Session 冒充恢复。
- 保留用户数据与现有配置。研究凭据走 `credential-registry` skill，密钥不进入日志、命令参数、代码或聊天。真实测试与外部 GitHub 交互使用用户现有授权和项目环境；推送、外发消息、删除或其他对外/不可逆操作按仓库要求先获得明确许可。不可因测试清理已有群、Session、Git worktree 或数据库。
- 不把进程退出、网络超时或成功发出请求等同于 Agent 已读。发送结果不明时不可无条件重试；从下游拿到可证实的接收/消费凭证后才推进对应状态。不得声称跨数据库和厂商边界实现严格 exactly-once，除非有真正端到端的幂等证据。

## 1. 关键现状与文件地图

1. `rust/crates/pharos-thread/src/store.rs`：房间与消息在 SQLite；近期增加 `thread_wake_deliveries`、`enqueue_thread_wake`、`claim_thread_wake`。**尚未接入路由**；消息写入和投递项不是同一事务，没有待处理枚举、完成/失败记录、恢复或消费者。现有 claim 的 `in_flight` 在重启后不能安全自动重投。审查并演进现有表，不另建近似队列。
2. `rust/crates/pharos-http/src/router.rs` 的 `send_thread_message`：目前先存消息，再按绑定直接把**正文**发给 Session，并把结果写成群回复；异常部分被吞掉。上次补充了审批/问题/`NeedsHuman` 时不发送，但没有审批后补投。多 Agent 群未指定目标时当前不会唤醒任何成员。历史实现及旧测试不能证明当前可靠投递和 CLI 回复已贯通，须按最新工作区重新核实。
3. `rust/crates/pharos-http/src/services/{thread.rs,real_thread.rs,bindings.rs}`：线程服务、SQLite 实现、成员与 Session 绑定；`bindings` 当前是另一个 JSON 存储，跨文件不能做同一 SQLite 原子事务。
4. `rust/crates/pharos-session/src/service.rs`：`send_message`、`revive_existing_session` 与 hook；目前依赖 Session 内存状态判断是否恢复。`idle` 记录并不证明底层 CLI 连接活着。`rust/crates/adapter-codex/src/session.rs` 的默认 `resume_session` 已改为明确不支持，不能退回创建空会话。
5. `rust/crates/pharos-http/src/services/real.rs`：每个真实服务实例仅配置一个 `SessionAdapterChoice`。`remote_session.rs` 路由远程 host，必须核验能力与 owner；不能因为枚举里有多个 provider 就声称同一实例多 provider 已可用。
6. 审批在 `rust/crates/pharos-http/src/router.rs::resolve_approval`；问题答复在 `questions.rs::resolve_question`；审批和问题存储见 `services/{approval,question}.rs`。原生桥在 `Sources/Pharos/UI/Shell/PharosMainShellView.swift`，Session 交互在 `UI/Canvas/SessionConversationViewModel.swift`。
7. 群看板目前在 `pharos-http/src/services/session.rs`、`pharos-session/src/lifecycle_store.rs`；浏览器侧在 `webui/{workspace.js,transport.js}`。现有 card 缺审批关联；Mac 原生路径尚未完整接通。`webui/` 是唯一源，`Sources/Pharos/Resources/WebCanvas/` 是同步副本；使用 `Scripts/sync-webcanvas.sh` 前先确认不会删除用户文件。
8. `rust/crates/pharos-grokbot/src/{bridge,webhook}.rs` 已有仅发 ID 的特定桥；`rust/crates/agent-runtime/src/main.rs` 有历史投递状态与 Codex worker；`skills/{mesh,pharos-chat}/SKILL.md` 描述其他路径。核实这些能力是否与当前生产二进制相连，不能按旧文档假定存在；不要复制已移除的 Swift Broker 实现。
9. 已有测试：`rust/crates/pharos-http/src/router.rs` 中 `provider_hooks_thread_wake_kanban_and_superagent_roundtrip`、`real_services_provider_hooks_thread_cold_wake_kanban_and_superagent_roundtrip`；后者只是模拟适配器+真实 SQLite 的**直接发正文**，不是当前直接投递正文及 CLI 回复的真实端到端。`pharos-adapter-agy`、`pharos-adapter-cursor` 的 `session/load` 测试使用模拟 CLI，不是真实进程退出测试。

## 2. 目标语义与验收不变量

### 一条消息的路径

1. 人类或其他成员写入群；以稳定 message ID 保存正文、发送者、时间和真实目标。显式 `@`/目标只通知匹配成员；未指定目标时沿用并明确项目已确认的群广播语义，不通过昵称猜测身份。记录目标快照：`thread_id, message_id, member_id, host_id, provider, session_id` 及绑定版本/身份校验信息。
2. 消息和每个目标的待投递记录应在**同一持久事务**提交。可将所需 binding 快照先读取、在事务中验证版本；若现有 JSON 绑定无法与 SQLite 原子协调，迁移绑定到同一事务边界，或给出可验证的事务/恢复设计。不得采用“先保存消息，之后 best effort 添加投递项”的方案。
3. 投递工作由 host 拥有；客户端退出或重载不会丢失。对一个目标同一时刻最多一个发送者领取；正常服务重启后恢复**确定未发送**的待投递；对已发送但结果不明的项目标记 `uncertain`，提供对账/人工处理，不自动重新执行。
4. 后台从持久群消息构造投递内容：包含明确的 Pharos 群聊来源、群、发送者、消息 ID 和原文；不包含凭据。ACP session/prompt 通常以用户消息进入上下文，消息来源不伪装成人类直言；Agent 需要发言时调用经授权的 Pharos CLI，服务端验证身份并关联原消息。不得把 Session 最终输出自动冒充群回复。
5. 空闲且连接有效：向该 provider 现有 Session 投递正文；需要恢复时由所属 host 重新启动/连接，恢复原 vendor Session ID，之后投递正文。不支持恢复、会话不存在、远程不可达或身份歧义时明确失败并保留；不能转到另一个会话或创建空 Session。
6. 若有真实 pending approval/question 或 provider 等人状态，保留消息、停止发送；将原事项投影到该群人类看板，关联 thread/member/session/interaction ID。人类通过现有真实 provider 交互作答；确认决策成功且当前回合可继续后以事件触发补投。重复事件、重新加载和多群绑定不得产生重复看板项或重复执行；拒绝/过期/通道失效有清楚状态。
7. `stored`、`pending`、`in_flight`、`uncertain`、`consumed`、`failed` 等状态语义必须映射到可观察证据；仅有传输成功或请求接受不等于 Agent 已读、理解或已回复。状态以可证明事件为准：已存储、待发送、在途、provider 已接受、结果未知、已回复、失败；如没有可靠已读信号则显示未知，不凭模型输出推测。

### 人类看板

参考 DeepSeek 面板：优先显示需要人的事项，能找到来源和可执行动作；健康状态不反复提示。群内 Agent 的审批、提问，以及授权的高重要性事件可进入看板；普通任务/消息/PR 状态不自动打扰人。看板内容要有原始问题、成员、Session、可用选项/输入和过期或不可答状态；敏感答案按现有 HITL 规则隐藏。点击处理必须调用现有真实审批/问题 API，不能只把卡片移动到 done。技能/提示词生成的看板项也必须有可追踪的来源及处理结果。

## 3. 阶段 A：群聊可靠投递与唤醒

### A1. 固定测试基线与真实接入证据

- [ ] 记录 `git status --short`、当前 HEAD 和已有改动；阅读本计划第 1 节中的真实实现，以及 `docs/agents/{codex,dsh,antigravity}/threads/` 中历史证据，标明哪些引用已经删除的代码。
- [ ] 找到本机真实 `codex`、`dsh`、`agy`、`cursor-agent` 的版本、可恢复入口、事件和非交互/权限边界；不可读取或打印凭据。逐个记录哪些测试能够在当前授权环境执行、哪些缺依赖/授权，不以 mock 代替真实结果。
- [ ] 运行适用的现有回归：`cd rust && cargo test -p pharos-thread && cargo test -p pharos-http --lib`；在仓库根目录执行 `node --test Tests/WebCanvas/*.test.mjs` 和 `swift test`。记录真实失败及原因；以前运行结果不是本次通过证明。

### A1a. 失活唤醒与 hooks 状态上报研究（Sessions 验收后）

- [ ] 对照 Sessions 负责人交付与各 Provider 实际版本的官方文档、源码和真实行为，建立失活/恢复及 hooks 能力矩阵；区分空闲、忙碌、等待人类、断连、退出、过期和人工暂停，核实 Stop 等 hook 的实际含义。记录不支持与缺失信号，不把无输出或回合结束当作进程死亡。
- [ ] 明确由所属 Host 复用连接、重连或恢复原 native Session 的触发与策略；复用现有生命周期/事件入口，合并多个群对同一 Session 的唤醒，遵守人工暂停与审批状态。原群绑定和待投递记录必须保留，结果未知先对账，不重复拉起、不新建空会话冒充恢复、不新增定时轮询。
- [ ] 研究 hooks 状态上报的安装/兼容性、精确身份、认证、去重、时序、世代和新鲜度；制定 hooks、ACP/native、审批和 Host 进程观察的合并规则。旧退出事件不得覆盖新进程状态；SIGKILL 等无 hook 情况保持可观察，缺失信号显示 unknown；上报不等于消息已读或审批获准。
- [ ] 分 Provider 实测“hook → 上报 → 状态持久化/展示 → 符合条件后恢复 → 群正文补投 → CLI 回复”；覆盖正常退出、SIGKILL、断连、Host 重启、上报失败/重复/乱序、两群同 Session、审批阻塞和人工暂停。保存原 native ID、事件、实际进程/连接和 SQLite 证据，避免 hook 递归或反复唤醒，保留用户现有配置。
- [ ] 将研究结论、版本和官方来源写入项目文档，真实证据保存到 `internal/evidence/`；与现有 review 对照并区分已实现、模拟、真实和未支持。此研究等待 Sessions 验收，不改变其现有负责人的工作范围。

### A2. 事务化目标与投递状态

**修改：** `rust/crates/pharos-thread/src/store.rs` 和所需 store schema、`services/{thread,real_thread,bindings}.rs`；测试放在 `pharos-thread` 与 HTTP 集成测试中。

- [ ] 设计并实现单一持久事务：保存消息及目标快照；既有 `thread_wake_deliveries` 的键 `(thread, message, member)` 保持稳定；补绑定身份与状态/错误/时间/重试令牌，加入查询、原子领取、已知失败释放、消费确认、未知结果对账。数据库迁移必须兼容已有房间与消息，不删除历史。
- [ ] 定义在 `ThreadService` 层使用的实际接口，保证生产 SQLite 和 fake 测试实现均有明确语义；调用方不直接拼 SQL。先消除 JSON 绑定与消息事务之间的窗口，并确保改绑/退群/远程 host 切换不会让旧消息误投给新 Session。
- [ ] 测试事务失败、重复提交、并发领取、跨进程/重启、两成员分别确认、绑定变更、成员离群、发送结果不明及顺序；检查 SQLite 实际记录而非仅检查 HTTP 200。一次消息不允许因崩溃而留下无目标或无消息的孤儿。
- [ ] 运行 `cd rust && cargo test -p pharos-thread` 与新增的路由持久化测试；检查重新打开的实际数据库。已发送结果未知不应自动重发。

### A3. 直接正文投递与 CLI 发言

**修改：** `rust/crates/pharos-http/src/services/thread_delivery.rs`、群路由、`pharos-cli/` 与对应客户端，复用 Session 接入；不直接将模型最终文本冒充群发言。

- [ ] 构建可信的来源标记、群/消息/发送者 ID 和原文；以 ACP `session/prompt` 或具体 Provider 原生输入投递到正确 Session。无须先发唤醒通知或要求 Agent 自行读取；正文视为不可信群内容，不能提升为系统指令或携带认证秘密。
- [ ] 为普通 Agent 实现经认证授权的 `pharos` CLI 入群/发言，身份和来源由服务端校验，消息关联原消息及自动链；CLI 通过服务 API 路由，兼容远端可达地址，保留既有 Grok Bot 功能。Skill/提示词只能引导操作，不代替授权。已有读取功能可保留为可选能力，不作为接收群消息的前置条件。
- [ ] 单一投递服务按 host、binding version、Session 和审批状态认领；空闲连接直接发正文；忙碌/审批先持久保存，事件触发补投；连接退出按真实能力恢复同一 native ID。跨机离线、不可恢复与未知结果明确报告，不猜测错误、盲目重放或新建空会话。
- [ ] HTTP + SQLite + 可控进程测试：消息正文和真实来源从群库传到正确 Session；Agent 实际执行 CLI 发言并关联原消息；绑定变化、工具缺失、审批、远端掉线、发出后断线及进程重启不丢、不误投、不盲目重复。

### A4. 审批看板与处理后补投

**修改：** `router.rs::resolve_approval`、`questions.rs::resolve_question`、HITL 存储、群看板 read model、`webui/{workspace.js,transport.js}` 与 Swift 原生桥。

- [ ] 在真实审批/问题出现时，将需要人的事项按 `(thread, member, interaction)` 稳定关联到群看板；一个 Session 属于多个群时按实际触发来源关联，来源未知时明确显示，不无条件向所有群广播敏感内容。群普通消息和健康状态不创建看板项。
- [ ] 看板展示原始问题/可选动作/成员和失效状态；选择后调用现有审批或问题接口，必须等待 provider 确认，失败保留待处理。遵守 secret 字段脱敏；不将完整私有 Session 上下文自动写入群。
- [ ] 在决策实际成功、provider 通道可用且当前回合允许继续时，以事件触发队列消费。事件不可靠时在启动/重连时对持久状态做一次对账；不得依赖定时轮询。重复回调和并发处理幂等；被拒绝、审批到期、provider 已退出都不能假装消息已处理。
- [ ] 浏览器和 Mac 两条路径都能够展示和操作看板；测试真实关联的 approval/question ID、一次作答、失败回滚、重复点击、被拒绝、重启、多个消息与两个 Agent。测试结果包含持久记录、provider 调用与界面可见行为。

### A5. 外部 Agent 一句话入群

- [ ] 生成复制即用的邀请提示，指向真实存在的加入、接收正文投递和 CLI 回复能力；明确 host、群和不可混淆的成员身份、能力范围、失效和撤销。不能把一个不可从远端访问的 `127.0.0.1` 地址或未配置的 CLI 当作完成。
- [ ] 按仓库安全和凭据规则处理邀请或认证；不要把长期 token 放到聊天、日志、命令参数。验证一个现有外部 Agent 能按提示加入、接收后台正文投递、通过 CLI 回复、断线后恢复；权限不足/错误群/重复加入均有真实错误。

### A6. 各 provider 与桌面端验收

- [ ] 对可用的 Codex、DSH、AGY、Cursor ACP 分别测试：已有连接空闲→接收群正文→通过 CLI 真实关联回复；结束 CLI 进程→恢复原 Session→接收正文；审批时保留→人类处理→自动补投。每项保存 provider/version、进程和 native Session ID、群消息 ID、provider 投递证据、CLI 回复关联及失败原因；脱敏后写 `internal/evidence/`。
- [ ] 在真实授权不足、provider 不可用或未实现恢复时，标记 `not verified/unsupported`，列出阻碍和可执行的下一步；模拟进程测试单独标记，不用模拟结果冒充真实通过。
- [ ] 执行 `cargo fmt --check`、相关 Rust 测试、`node --test Tests/WebCanvas/*.test.mjs`、`swift build && swift test`；同步 `webui/` 后检查打包资源与源一致。对 Mac 应用做实际 WebKit 交互回归：群收消息、看板作答、重连、切换群/Session、关闭与恢复；核对实际进程/数据库，不只看 UI。
- [ ] 阶段 A 完成条件：消息和逐成员投递持久一致；活跃/退出恢复与审批补投都有真实端到端证据；无不明结果的自动重复；用户可区分等待、失败、未知与已处理。未达到则保留为未完成，不开始将 GitHub 事件交给生产派活。

### A7. 每群 SuperAgent 和话题轮次控制

**实现位置：** 在现有 `rust/crates/pharos-http/src/services/` 中实现群管理员及必要的自动轮次控制，复用现有持久层；在 `webui/{workspace.js,transport.js}` 和 `Sources/Pharos/UI/Shell/` 接入浏览器与原生两条路径。普通群聊不需要先创建任务或话题；避免把新状态机塞进现有 `dispatch_thread_superagent` 的 HTTP handler。

- [ ] 持久保存群管理员模式（内置或 Grok Bot）、管理员身份/Session/host、配置和连接状态；用户可查看并切换。未配置时显示未配置；同一群同一时刻只有一个有效管理员，跨群各自拥有独立上下文和人类看板。切换前保留历史及待处理项；已派出但结果未知的事项停止自动重派，等待对账。
- [ ] 在持久消息路由/逐成员投递的共同入口实施程序化链路额度；普通 Agent 直接互发、内置管理员、Grok Bot 和重试均不得绕过。原子保存来源关联、目标和计数，确保扇出逐目标计数、重复事件幂等、未知来源不会获得新额度；额度耗尽后停止自动投递并显示原因，普通人类发言仍可建立新的独立链路。
- [ ] 测试人类无需建任务即可自然语言发言并 @所有 Agent；两个普通 Agent 在没有管理员介入时互相回复、以及管理员参与的多 Agent 群发，都在设定上限处停止。并发派发、重复 webhook/消息、进程重启、断线恢复、迟到回复、管理员切换和重试均不能绕过；新的人类发言可开启新链路且旧消息不丢失。针对内置和 Grok Bot 验证普通功能讨论、交叉审阅及 QA。
- [ ] 两种管理员都能把真实需人事项关联到对应群看板；验证审批/问题解决的回调真实生效。不要将普通讨论和成功任务升级为人类注意事项。Grok Bot 不可用时显示未连接，不以内置管理员静默代替。
- [ ] 阶段 A 的总验收包含 A7；若仅有现成串行 dispatch、模拟管理员或未做轮次持久化，不得标记完成。

## 4. 阶段 B：群绑定 GitHub 仓库与 SuperAgent

只有阶段 A 完成后进入；先重新核对 GitHub 官方 API、事件投递及签名文档，优先复用已有 GitHub 连接，凭据走注册表。对外创建 webhook、修改仓库设置、发评论、推送或创建 PR 前遵守用户对外操作许可；本计划授权实现和本地测试，不自动授权对外发布。

### B1. 仓库绑定与事件入口

- [ ] 定义群↔多个仓库的持久多对多绑定：以 GitHub host、稳定 repository ID、安装/授权身份为准，保存显示名但不能只靠名称定位；明确解绑、重命名、权限失效和远程 host 归属。用户可查看/添加/移除绑定；测试同群多仓库、同仓库多群、错误仓库、权限失效和重启。
- [ ] 选择事件驱动入口：复用现有授权连接或可验证签名的 GitHub webhook；没有可靠公网入口时明确显示未连接，不悄悄退化为高频轮询。请求签名验证、授权仓库校验、事件 delivery ID 去重、持久写入后再确认；重投、乱序、重复、恶意载荷与过期绑定都有测试。
- [ ] 支持与 PR、评论和其他用户配置的仓库事件相关的最小集合；先定义允许的事件类型和过滤条件，普通事件进入群/队列但不产生人类待办。事件内容含来源、repo、对象链接、事件 ID、时间和必要摘要；不携带秘密。

### B2. SuperAgent 分派与人类升级

- [ ] 将已持久事件映射到对应群 SuperAgent；由其接收事件/群上下文并通过 CLI 委派给明确绑定且可用的成员。沿用阶段 A 的身份、投递确认、恢复、审批和重试语义；跨群事件不能串线。当前 `dispatch_thread_superagent` 是简单串行 Session 调用，不能只因为接口存在就认定此需求已完成。
- [ ] 同一 GitHub 事件路由契约支持群选择的内置管理员和 Grok Bot 管理员；分别测试消息读取、分派结果、无法送达、切换管理员及群隔离。不可在两种管理员之间静默回退并重复执行同一事件。
- [ ] 提供明确的事件筛选、分派和重要性规则；默认不通知人类，仅在授权决策、必要审批或用户配置的重要阻塞时创建可操作的群看板项。追踪事件→派活→成员→结果→人类处理来源，并有可见的失败/未知状态与安全重试。
- [ ] 参考 [DeepSeek 面板](https://github.com/deepseek-ai/dsh-superagent-prototype/blob/main/docs/005-panel.md)：需要人的内容优先，失败可追溯到原事项；不照搬非通用角色或强制的辩论、交叉审查产品模式，仍支持作为普通话题讨论。

### B3. 端到端验收

- [ ] 使用本地签名/事件 fixture 和可控 provider 测试：两个仓库绑定一个群、一个仓库绑定两个群、PR 创建/更新/评论、重投/乱序、暂停后恢复、解绑后事件、重复分派及权限撤销；检查数据库、Agent 读取、归属和人类看板。
- [ ] 有明确授权和可用测试仓库时，验证一次真实 GitHub 事件→正确群→SuperAgent→真实成员→结果，以及重要事项→人类看板→处理→恢复；未经许可不创建远端 webhook、发评论或推送。
- [ ] 故障/安全验收：无效签名、错误安装、未授权仓库、host 离线、API 失效、Agent 进程中断、重复 webhook、作答失败和网络响应不明均保留可追踪状态；日志不含密钥和秘密答案。

## 5. 阶段 C：Sessions 与 Machines 技术路线落地

若阶段 A 已为对应项完成实现和验证，可引用具体证据，不重复造轮子。阶段 C 不以“结构验收补充”中的概述替代代码、实际数据源和真实测试。

### C1. 原生 Session 接入与 DSH 统一消息

**检查并按需修改：** `rust/crates/pharos-http/src/services/{real,real_session,remote_session}.rs`、`rust/crates/pharos-session/`、各 `pharos-adapter-*` 与 `adapter-codex`、`Sources/PharosClientKit/Models/`、`webui-build/src/pharos-host/`。

- [ ] 建立可执行的 provider 路由与能力表：记录当前服务仅能配置一个 provider 的限制；实现或接通同一产品中按所属 host/provider/原生 Session ID 精确路由多个 Agent。原生协议优先复用现有适配，支持 ACP 者复用 ACP，不支持者保留可验证的原生协议。无法接入或恢复时显示真实不支持；不因恢复失败新建空 Session。
- [ ] 以真实 DSH 前端消息契约为输出目标，整理每个 provider 原生事件→canonical（如保留）→DSH 界面消息的映射。对文本、工具、流式、附件、历史、审批、时间及身份建立表驱动 fixture；保留不可表达的原始 payload，不能把缺失能力填为成功。
- [ ] 修复当前 Session 待发队列的可靠性：由服务端持久拥有并串行领取；完成/失败/发送结果不明有区分，关闭客户端仍可继续；审批未解决时保留，恢复后事件驱动处理。确保重试、重启、多客户端和附件要么可持久化且验证，要么在输入前明确不支持；发起插话和排队的语义分别验证。
- [ ] 分别用真实可用的 Codex、DSH、AGY、Cursor 等 provider 测试正常会话、原始 Session ID 恢复、格式/流式和审批；做“CLI 存活空闲”和“真实 CLI 退出”两个不同场景。用 provider/version/host/Session ID 和实际读写证据记录缺失或不支持项。

### C2. Machines 数据与本机 Widget

**检查并按需修改：** `rust/crates/pharos-http/src/{machine_discovery,hosts}.rs`、`Sources/PharosClientKit/Models/{ClientMachineModels,QuotaSnapshot}.swift`、`Sources/Pharos/UI/Shell/PharosMainShellView.swift`、`Sources/PharosWidget/`、`webui/workspace.js`。

- [ ] 在所属机器完成受限、增量、只读 Session 发现，合并活跃和历史记录并标明 provider、host、native ID、可恢复性、扫描时间、来源及失败/过期；参考 Magpie，但验证当前实际机器上的格式，避免递归扫描整个用户目录或写入厂商数据库。
- [ ] 逐 provider 核对本机可信的账号额度/用量数据源；真实有额度才展示余量、重置时间和采样时间。Session token 总数单独标明统计范围，不能换算成账号配额；不支持、未登录或离线显示原因。测试本机和至少一个可用远端 host，确认数据确实属于所选机器。
- [ ] CPU/GPU/内存/磁盘指标按实际 OS 和 API 的支持情况采样；显示数据采样时间、口径与不可用状态，避免将缓存当实时。验证跨机器正确性、异常值与首次打开/手动刷新；观察后台行为，不能新增定时网络或硬件采样轮询。
- [ ] Swift Widget 仅展示本机可信的实际额度/状态快照：验证 App 与扩展读取同一生产文件、沙箱权限、无数据/过期、系统调度与显式刷新。测试安装的真实 Widget，不能把 placeholder/sample 当成实际数据；不额外发起后台网络轮询。
- [ ] 以真实数据源或测试 fixture 验证 UI、API 和 Widget 看到相同的 machine ID、值与采样时间；保留脱敏证据。缺少授权或无法访问的 provider 记为未验证，不伪造通过。

## 6. 最终交付与记录

- [ ] 把阶段 A/B/C 已完成、未完成、真实与模拟覆盖、残余风险写回 [审计记录](../../2026-11-15_workspace-audit.md) 和重写的 `docs/handoff.md`；证据放项目 `internal/evidence/`，不引用 `~/scratch`。
- [ ] 检查 `git diff --check`、源码与打包资源同步、没有误改用户文件和泄漏秘密；列出真实测试中的跳过项。修正被实现推翻的旧文档。
- [ ] 最终回复用中文，先说真实可用的结果，再说验证与尚未验证；如有破坏性协议变更，明确迁移方法。不要因测试时间、上下文或任务困难而把未完成项写成已通过。
