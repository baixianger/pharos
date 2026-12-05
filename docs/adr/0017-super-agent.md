---
summary: Super Agent 仅作托管 Server 付费增值；一 Channel 一实例，创建时直接填厂商/模型/提示词（无角色模板/租户目录/版本），口碑 v1 仅展示完成质量标签与完成率；保留原始提议，当前实现边界见 RFC-008。
---

# Super Agent

状态：**历史提议（Proposed）**。本文的“未实现”描述保留原提议时的范围；2026-12-05 源码已有 per-Channel `Coordinator`、模型/业务端口和持久运行状态。当前执行与独立部署边界见 [RFC-008](../RFC-008-INDEPENDENT-SUPERAGENT-SERVICE.md)，不能以本页旧状态判断完成度。承接 Channel 协作与托管边界（[ADR-0008](0008-outbound-wss-node-and-capability-policy.md)、[ADR-0009](0009-hosted-threat-model.md)、[ADR-0013](0013-channel-inbound-webhook.md)、[ADR-0015](0015-chat-wake-via-node.md)），把"谁在 Channel 里统筹派活"说清楚。

## 现状

Channel 已有成员、绑定、投递与入站 Webhook 设计；执行仍落在各厂商 Session 上。缺少一个明确的、按 Channel 隔离的统筹角色：谁接 Routine/外部事件、谁选执行方、谁在目标项目里拉起一次性 session。自托管部署可继续用 Channels / Threads / 人工派发，不依赖 Super Agent。

## 决定

1. **仅托管 Server 提供，且为付费增值。** Super Agent **只**跑在托管（hosted）Server 上。自托管（self-hosted）部署**没有** Super Agent；Channels、Threads 与人工派发仍可用。不在指定 Node 上跑受管 Super Agent 会话。
2. **类 / 实例：一个定义，每 Channel 一个实例。** 产品上只有一种 Super Agent 定义（class）；每个 Channel 至多一个运行实例，各自独立上下文与统计，不跨 Channel 共享会话或口碑。
3. **单个底层执行 session 只绑定一个 Channel。** 不把同一执行 session 串进多个 Channel 的上下文。
4. **创建 Agent = 直接填配置；无角色模板 / 无租户目录 / 无版本。** 新建执行角色时直接填写 vendor、model、prompt。不提供角色模板库、租户级目录或版本发布。后续复用靠「复制已有 Agent」（duplicate existing），而不是引用某一模板版本。
5. **外部入口可接入 Super Agent（仅托管）。** 至少包括：Routine（定时或事件触发）、Channel Webhook（见 0013）、Linear 等已接入的事件源。入口只负责把经验证的任务交给该 Channel 的 Super Agent，不能直接在 Node 上执行。
6. **口碑 v1 = 完成质量展示，不作自动派活权重。**
   - 人工可见的质量标签（例如「容易过度设计」「容易偷工减料」）+ 完成率。
   - 滚动窗口：**近 30 天**。
   - 可见范围：Channel **owner / admins**。
   - **仅展示**，v1 **不**作为自动派活权重或否决依据。
   - 细粒度能力画像（Rust、frontend、computer use 等）**延后**；v1 不做能力标签匹配市场。
7. **可发起次抛/日抛执行节点。** Super Agent 可在 Channel（或子 Thread）内主动立项，经 Server → Node，在目标项目目录按需拉起一次性执行 session：绑定当前 Channel/Thread，干完归档或回收。这是"派活"的一种，不是常驻占坑。选型在 v1 以人工配置与简单启发式为主，不以口碑自动加权。
8. **安全底线不因 Super Agent 放宽。**
   - 只能在**已授权的 Node** 与**项目白名单**内新建 session。
   - 设**并发上限**与**超时回收**，防止一个 Channel 拖垮 Node。
   - **高风险动作**（git push、删数据、对外发送等）仍走既有审批/HITL；不因任务由 Super Agent 发起而绕过。
   - 消息文本仍不可信（0009）；工具权限只来自程序层授权与 Node 本地策略（0008）。

## 为什么按 Channel 切开、且只在托管侧提供

跨 Channel 共享一个 Super Agent 会把不同项目的上下文、权限与口碑混在一起，也更容易在错误的项目目录拉起 session。一 Channel 一实例与"执行 session 不跨群"一致。

只在托管 Server 上提供，是因为统筹、入口聚合与付费增值都落在托管控制面；自托管用户已有 Channel/Thread/人工派发，不强制引入这一层。

## 代价与限制

- 自托管用户拿不到 Super Agent；要用就得走托管付费档，或继续人工派发。
- 每个 Channel 各自配置实例；复制已有 Agent 只复制配置快照，不共享运行态。
- 口碑 v1 噪声与标签主观性会影响展示，但因不作自动权重，不会静默改派活。
- 一次性 session 的拉起依赖 Node 在线与项目白名单；离线时任务应排队或显式失败，不得静默改到未授权机器。
- 本文无实现与验收，不能据此声称 Super Agent 已可用。

## 需要做的事

- 数据模型：Channel ↔ Super Agent 一对一实例、vendor/model/prompt 直填、duplicate 快照、口碑 v1（质量标签 + 30 天完成率，owner/admin 可见）。
- 托管门禁：自托管构建/部署路径明确无 Super Agent 面；付费增值开关。
- 入口：Routine / Webhook / Linear 到 Super Agent 收件箱的契约（仅托管）。
- 派活：并发与超时、经 0015 的 Node 唤醒/拉起路径；v1 不以口碑自动加权。
- 审批：高风险动作与现有 HITL 对齐，禁止旁路。
- 验收：白名单外拒绝、并发上限、超时回收、跨 Channel 串上下文为否、自托管无 Super Agent 面。

## 后续相关 ADR

- Context 用量与一键 Compact：[ADR-0021](0021-super-agent-context-and-compaction.md)
- Skills / MCP 扩展与蒸馏：[ADR-0022](0022-super-agent-skills-and-extensions.md)
- 外部聊天桥与微信 ClawBot 控制面：[ADR-0020](0020-external-chat-bridges.md)

## 未决

（已关闭。）

| 原未决 | 决定 |
| --- | --- |
| Super Agent 跑在托管 Server 还是指定 Node | **仅托管 Server**，付费增值；自托管无 Super Agent |
| 口碑计数窗口与成员可见性 | **滚动 30 天**；**owner/admins** 可见；v1 **仅展示**，不作自动派活权重；能力画像延后 |
| 角色模板是否进租户目录 / 版本 | **无**角色模板、**无**租户目录、**无**版本；直填 vendor/model/prompt；复用靠 **duplicate** |
