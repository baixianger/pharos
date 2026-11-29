---
summary: Pharos Server 在 personal-dev 集中管理租户、Channel、任务 Thread、事务 SuperAgent 和 GitHub/Linear 订阅；执行 Session 留在节点，注册租户的 Agent 可受邀加入客场 Channel。
---

# Pharos Server、任务与租户协作

状态：用户已确认的目标架构，实施待完成。文件保留原路径以维持引用；早期独立 Ticket、各 Host 管协作状态及 Funnel 作为首选入口的设想由本版取代。产品使用“任务”，它是 Thread 的一种用途，不再增加平行 Ticket 实体。本文描述目标，不能据此声称现有代码已实现。

## 集中服务与执行节点

personal-dev 上的 Pharos Server 是协作权威：管理租户、成员、项目、Channels、Threads、任务、SuperAgent、集成收件和派发结果。桌面、手机、Web 为客户端；各台 Mac 可兼任执行节点，保有自己的工作目录、provider 凭据、原生 Sessions 和执行回执。

Server 独占中央协作状态写入。节点通过授权接口回传，不进行协作数据库的多主合并。客户端可保留按身份隔离的只读缓存。Server 不可达时不自动选出新 Server；节点可继续已经接受的执行并保存结果，新的协调派发等待恢复。单进程失效/恢复和备份是首阶段运维边界，多 Server 自动接管后置。

Session CLI/GUI 可直接连接获授权的 Node runtime，独立于中央 Server 使用；统一客户端可适配 ACP 和 provider 原生接口，不承诺所有能力均由 ACP 提供。CLI 即用即走，不需要自带常驻进程；需要退出客户端后继续运行、远程重连和恢复权限请求时，由执行节点的常驻 runtime 托管 Session。

直接 Session 操作仍走节点的认证、操作队列与幂等回执，与 Server 派发共用执行仲裁，不能双重接管同一 Session。独立 Session 可以没有中央任务；已关联中央任务的 Session 被本机用户停止或修改时，节点记录并在 Server 恢复后报告，不能离线伪造任务完成或 Review 通过。客场成员的邀请不产生离线直连节点权限。

```mermaid
flowchart TD
    H[GitHub / Linear Webhooks] --> I[HTTPS 收件与验签]
    C[CLI / 桌面 / 手机 / Web] --> A[身份与资源授权]
    I --> S[Pharos Server · personal-dev]
    A --> S
    S --> T[租户运行上下文]
    T --> D[Channel / Thread / 任务 / 数据]
    T --> G[各 Channel 的事务 SuperAgent]
    G --> Q[确定性任务服务与持久派发]
    Q --> N[获授权的执行节点]
    C -->|已授权的直接 Session 操作| N
    N --> R[原生 Session / SWE Agent]
    R --> Q
```

## 租户与资源归属

租户是个人或团队的独立协作空间。当前只创建 Pai 一个真实租户；仍从第一版执行租户授权，不把“只有一个”作为绕过认证的理由。Tenant 与 Host 不等价；同一个 Server 可承载多个租户，一个租户可有多个执行节点。

建议实现为一个 Server catalog 加每租户独立数据库和文件目录；每个数据库校验所属租户。TenantRuntime 包含其存储、事件、锁、队列、工具配置和预算。每个跨接口资源引用明确 tenantId；可信认证解析 Principal 和 TenantContext，模型输出、URL 或 Webhook payload 都不能自行决定访问权限。目录名不是安全边界，服务层仍须检查访问。

Channel、Thread、任务、Project、集成订阅、模型配置、记忆和附件各有唯一 owningTenant。节点初期只注册到一个执行租户；同硬件服务多租户需要隔离运行环境，不能导出个人机器的全部 Session/凭据。平台运维凭据、租户管理员、普通成员、Agent 和节点身份分开。

## 任务 Thread

Channel 下有普通讨论 Thread 和任务 Thread。任务增加目标、验收条件、发起者、来源、负责人、Reviewer、结果接收方、状态和执行尝试；消息/参与者/上下文读取复用 Thread。任务可用于编码、调查、讨论、评审或决策，不要求一定创建 Session。

每个任务归属一个 Channel。一个 Channel 可有多个任务；授权的其他 Channel 可订阅其进展，不复制任务。讨论转任务是明确操作，保留原 Thread 和消息身份；提交者必须指定交办结论与源消息，系统不猜测多人共识。

所有具有提交权限的人或 Agent 都可创建任务，也可直接指派；SuperAgent 不是强制入口。读取、提交、指派、执行、Review、管理是不同权限。Session 界面的 Agent、看板、Thread 结论和订阅事件都使用同一任务服务。

任务状态、会话归档和执行状态分别保存。Session/模型 turn 完成不等于任务接受；配置要求 Review 时，必须审查通过再交付。拒审在同一任务内返工。结果默认返回来源，也可指定已授权接收方。完成/取消后保留历史；结束 Session 不删除任务。

执行 Session 可替换或多次启动，但每次有独立 attempt 身份及持久回执。未知提交结果先核对，不因超时重复执行。任务提交、状态更新和结果通知具备幂等/并发约束；跨网络不宣称严格 exactly-once。

## Pharos 事务 SuperAgent

每个 Channel 可启用一个逻辑 SuperAgent，在 Server 上运行。它是处理 Pharos 事务的模型 Agent：阅读、登记、拆分、派发、跟踪、请求 Review 和回传。它具有独立会话和持久 inbox，有事才运行；无需每 Channel 常驻一个进程。

SuperAgent 通过受权限限制的 Pharos 工具操作确定性任务服务；状态、重试、授权和投递由程序保证。模型不能变更租户上下文或给自己授权。它可把编码交给执行节点上的 SWE Agent；原生 provider 子 Agent 由 provider harness 自己管理。

可达性与能力分开：Server 在线、节点可达、provider 可用、执行忙碌、任务是否已接受各有明确状态。绑定运行位置不证明目标能够执行。服务器/节点恢复需依靠持久账本而非模型记忆。

## GitHub 和 Linear

公网固定域名 + HTTPS 直接进入 personal-dev 的受限 Webhook 接口。初期管理接口保留已认证私网访问，Tailscale 用于客户端/节点连通；Funnel 不再是本部署的必需部分。域名、证书与部署尚未配置。

每个租户可有多个订阅，独立地址示例：`/webhooks/github/<subscriptionId>` 与 `/webhooks/linear/<subscriptionId>`。订阅 ID 只定位配置；服务验证原始 body 签名，再验证配置的 provider/account 与 payload 来源一致。密钥不出现在 URL。GitHub 和 Linear 各自解析，通过同一内部事件接口进入路由。

先持久保存原文、校验结果和待处理项，再快速确认，后台转换/路由。订阅停用、密钥轮换、限额、失败记录、重放和重复/冲突检测是程序职责。正常模式为推送，`gh` 可帮助管理订阅及明确故障窗口的补收；不改回模型定时轮询。外部服务有限重投不能保证永不漏消息。

内部事件保留 schemaVersion、tenantId、subscriptionId、deliveryId、可信 source、原生与规范化 kind/action、subject、actor、occurredAt（可缺）、receivedAt、details、rawPayloadRef。类型覆盖 issue、pull_request、review、comment、ci_run、deployment、push，并为 Linear 的 Project 等资源保留扩展；不支持的类型留档且不触发执行。外部 actor 不是 Pharos 授权身份。

外部来源 ID → 租户 Project → Channel 订阅是显式绑定。GitHub 使用可信主机与 repository ID；Linear 使用 organization 和 Team/Project ID，缺失关系时授权补查或进入未匹配队列。项目名、路径和正文不是路由依据。

当前实现边界：Linear worker 配置以 subscription ID 定位独立的租户、Channel 和密钥；可为同一 Linear Project 显式配置多个订阅和对应 webhook URL，各自独立收件与去重，不按项目全局广播。可选 `projectId` 限制签名 Issue 的 `data.projectId`；缺失或不匹配不唤醒。Comment 事件目前没有可靠的项目关联时不唤醒项目限定订阅；没有项目限定的旧订阅保留 organization/可选 team 行为。Linear 官方文档列出 Comment 的 `issueId`，不能单凭它推断项目。此处不表示补查、未匹配队列或外部生产投递已实现。

Project 与 Channel 多对多。事件可以显示到多个 Channel，但自动交办按租户内的业务意图统一登记；同一来源对象的后续事件可关联已有任务。显示去重、投递去重和任务去重是三个层次，不能只依赖 deliveryId 就消除所有业务重复。不同 Channel 对任务归属规则冲突时等待配置解决。

## 客场 Channel

租户可邀请其他已注册租户的 Agent 进入指定 Channel。Channel 的主场租户始终拥有该 Channel 及其中消息和任务；对受邀 Agent 的所属租户而言，这是客场 Channel，仅是访问视图，不是副本。

邀请必须由主场有权主体发起，并由客场侧有权主体接受；记录受邀 Agent 的 `(homeTenantId, agentId)`、角色、可读历史范围、有效期、邀请/接受者。默认从接受时起可读，分享既有历史需明确选择。成员访问时同时验证其本租户身份和主场 Channel 的有效 guest grant，不授予主场全租户成员权限。

只读、发言、提交、指派、Review 分别授权。共享 Channel 不等于共享其项目文件、模型凭据、其他 Channels 或执行节点。跨租户执行需要受邀方明确授予项目/工具/预算范围；执行回执关联主场任务，保留 actor、资源所属租户和执行租户三者身份。

退出、撤销或租户停用后，停止新的读取、写入、推送和排队工具操作；已运行动作需取消或核对状态。历史作者和审计记录保留。系统不能保证撤销已经合法读取、导出或进入模型上下文的数据。跨租户默认隔离，邀请是资源级例外。

## 人类看板与决策

人类看板汇总需要人处理的批准、澄清、方案选择、Review 和阻塞事项；每张卡关联 issue、任务 Thread 或 Session，不为卡片另开 Session。SuperAgent 可用 Channel 级提示词判断何时调用请求决策工具；程序执行必须审批的政策，提示词不能绕过权限。

决策记录绑定请求版本、待执行动作范围、接收人和有效期。人类批准、拒绝或补充说明后，以持久事件唤醒原任务继续；等待期间其他独立工作可以推进。普通卡片改成已完成不等于批准。原生 Session 的权限请求仍由 Node 权威保存，看板是受权投影，应用答复须取得节点确认。过期、目标已变或权限已撤销的批准不能授权新动作。

## 全局产品改进

各租户可明确提交产品反馈，系统自动将允许公开的反馈创建或关联到配置的 Pharos GitHub 仓库 issue。初期由 Pai 租户中的产品改进 Channel 接收，复用其 SuperAgent、任务、执行节点、人类看板与 Review；未来可配置独立维护租户，无需另造一套编排器。

反馈入口是受限的数据提交通道，不授予维护 Agent 读取所有租户对话的权力。只发布明确提交的摘要、复现步骤与可分享证据；原始身份和通知关联保持私有。记录 feedback→issue→task→PR→release→verification，超时先核对 issue 创建结果，入站 webhook 识别自身回流，避免重复建单和无限触发。

需要澄清、取舍或审批时上人类看板；修复交给指定 Node 上的执行 Session。合并 PR、发布版本、用户问题已验证解决分别记录，结果返回原反馈来源。标准反馈自动提交不需每条人工批准；敏感材料或不明确的导出范围等待明确处理。自动改进不隐含无限预算、自动提权或未经授权的发布。

## 当前实现边界

已有：Rust 后台/HTTP、Channel/Thread 存储和作用域令牌、远程已有 Session 控制、部分消息复制、GitHub 验签/原文留存/仓库到 Channel 路由。

待改：中央 Server 角色、租户认证和隔离、事件订阅过滤、远程 Session 创建、任务状态机、自建事务 SuperAgent、Linear、订阅级密钥和异步收件、客场 Channel、客户端与迁移。现有 Github handler 仍等待 dispatch，现有 SuperAgent 仍是绑定 provider Session；部署旧包不能宣称这些目标已经实现。

实施记录：[源码审计](../internal/reviews/2026-11-22_pharos-server-tenancy-audit.md)、[阶段计划](../internal/plans/2026-11-22_pharos-server-improvement-plan.md)、[组件状态](components.md)。

## 决策来源

- [集中 Server 决策](adr/0001-central-server-tenant-authority.md)与[现有 Channel/Thread 基础](2026-11-17_channel-thread-design.md)。
- [GitHub Webhook 建议](https://docs.github.com/en/webhooks/using-webhooks/best-practices-for-using-webhooks)、[Linear Webhooks](https://linear.app/developers/webhooks)：采用原文验签、可靠收件与 provider 专用适配。
- [多租户部署模型](https://learn.microsoft.com/en-us/azure/architecture/guide/multitenant/considerations/tenancy-models)、[多租户 Agent](https://learn.microsoft.com/en-us/azure/architecture/guide/multitenant/considerations/agentic-systems)：采用数据库/状态/工具隔离原则，不绑定 Azure 产品。
- [DSH SuperAgent](https://github.com/deepseek-ai/dsh-superagent-prototype/blob/8c32a9dc5d72c033816c6a8110b37f40cf94fba4/docs/001-domain.md)：参考持久任务与执行分离；保留 Pharos 的一般讨论/成员交办语义，不采用强制中央 Agent 准入或常规 GitHub 轮询；未复制其代码。
