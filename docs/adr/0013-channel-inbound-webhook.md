---
summary: 每个 Channel 的入站 Webhook 验签持久化后异步唤醒 SuperAgent，SA 按既有授权自主使用工具与派工，不因来源禁用；载荷不直接取得执行权限；Routine 事件关联尚未实现。
---

# Channel 入站 Webhook

状态：**部分实现，generic JSON 入站与本机独立 Server 验收完成（2026-12-01）**。当前产品以以下 owner 决定为准，实现进度以下方“实现状态”为准（取代旧的未实现备注）；历史编号决定保留，不据此声称互联网投递或全部 Routine 触发器已完成。

**Owner 决定（2026-12-01 13:45 CET，覆盖历史第 5 条的“发消息”）：** Webhook 不向 Channel 发消息，只在验签、持久化后携带 payload 唤醒 Super Agent。醒来后，SA 可按现有工具与 consent 自主 @ 或创建、派发任务（如 `dispatch_task`）；Server 不拦截后续工具，不增加 `source_kind=webhook` 工具禁用规则，也不改变 `review_policy` 或 `awaiting_review`。

## 决定

1. **一个 Channel 可有多个 Webhook。** 由 Channel 所有者创建、轮换、吊销，每个有独立 URL 和密钥：`POST /webhooks/generic/{hook_id}`（扩展现有的 `/webhooks/{github|linear}/{subscriptionId}`，复用其验签与 DurableInbox）。
2. **认证。** 默认用 HMAC-SHA256 签名（对时间戳加请求体签名，时间戳窗口 5 分钟防重放）。为方便简单调用方，可选择"带密钥的请求头"模式，但界面提示其安全性较低。密钥只在创建时显示一次，不写日志。**实现（2026-11-27，未编译未测试）：** 请求头 `X-Pharos-Signature: t=<unix 毫秒>,v1=<hex>`，`v1` 为对 `"<t>."` 加原始请求体的 HMAC-SHA256；`Idempotency-Key` 作为投递 ID 去重；`X-Pharos-Event` 为可选事件标签（非法或缺省时记为 `message`）。"带密钥的请求头"简化模式暂未做。
3. **立即返回，不等模型。** 验签并写入持久 raw inbox 后返回 `202` 与事件 ID。SuperAgent 由 worker 异步唤醒（沿用唤醒文档）。调用方可用 `Idempotency-Key` 去重，也可查询事件状态。
4. **Webhook 内容是不可信输入。** 来源标记为 `origin = webhook:{hook_id}`，适用 [ADR-0009](0009-hosted-threat-model.md) 第 3 条（文本不触发执行）。入站内容不做筛查，保护靠该程序层规则与本条的限额。
5. **Webhook 只能唤醒与发消息。** 它向该 Channel 投递一条带来源标记的消息并唤醒 SuperAgent；创建任务、派发执行、启动本地 Session 仍由 SuperAgent 按自己的授权工具决定，Webhook 本身不携带任何执行权限。
6. **限额防滥用。** 每个 Webhook 有请求体大小上限、速率限制和每日唤醒次数上限。每次唤醒计入该租户的模型用量（[ADR-0012](0012-model-access-and-plans.md)），超额拒绝并写审计。
7. **审计。** 记录创建、轮换、吊销、验签失败、被限流和每次唤醒，不记录密钥。
8. **Agent 看不到地址和密钥。** Webhook 的 URL 与密钥只在创建时显示给创建它的人，由人填到外部系统里。SuperAgent 与任何 Agent 都读不到这份配置，这样被注入的 Agent 无法泄露它。
9. **Routine：触发条件加一条指令。** 一个 Routine 由"触发器 + 指令 + 目标 Channel 的 SuperAgent"组成，触发器有三类：定时（cron）、Webhook、预置集成（GitHub、Linear）。三类触发器都写入同一个收件箱，再唤醒 SuperAgent。Routine 与 Webhook 一样只能唤醒，不携带执行权限，创建与修改须由有权限的成员完成。
10. **GitHub 与 Linear 都是主动推送。** 两者都通过 Webhook 把事件 POST 到我们的地址，不需要轮询。GitHub 可按仓库、组织或 GitHub App 订阅（见[集成订阅与唤醒](../architecture/integration-wakeups.md)）；Linear 的 Webhook 用请求体的 HMAC 签名（`Linear-Signature` 头）验证，并带有投递 ID 可用于去重，见 [Linear 文档](https://linear.app/developers/webhooks)。这些预置集成相当于由我们帮用户生成地址和密钥，并预先验好签名与事件格式，比让用户自己写通用 Webhook 省事。

## 被否决

| 方案 | 原因 |
| --- | --- |
| 请求同步等待 SuperAgent 回复 | 模型耗时不可控，易超时重试导致重复 |
| Webhook 直接携带可执行指令 | 泄露一个 URL 就等于获得执行入口 |
| 全租户共用一个 Webhook | 无法按 Channel 隔离、吊销和限额 |

## 推迟

- 把 SuperAgent 的回复回调到外部 URL（需要防 SSRF 的出站白名单），v1 回复只发在 Channel 里。
- 按来源 IP 白名单。
- 自定义 payload 到消息的映射模板。

## 实现状态（2026-12-01）

- 管理 API 已有创建、列出、轮换、吊销、事件查询与审计；按租户和 Channel 验证人类成员权限，Agent bearer 被拒绝。创建时一次返回地址与密钥；列表与 SA 上下文不注入这些配置。地址由本 Server 的 `PHAROS_PUBLIC_ORIGIN` / `HostConfig.origin` 构造。
- 路由按 URL：`POST /webhooks/{github|linear|generic}/{id}`，未知 provider 返回 404；owner 创建的 hook 使用 generic 路径。GitHub/Linear 保持静态预置订阅与专用摘要，不按 payload 猜 provider，也不改为完整原始 payload。
- generic 默认使用时间戳加正文的 HMAC-SHA256（5 分钟窗口），也已支持 `X-Pharos-Secret` header-secret 模式；这修正历史第 2 条“暂未做”的实现备注。`Idempotency-Key` 必填；同一投递重放返回 duplicate 和原事件 ID。
- generic 将完整 JSON 放入 `payload`，外层保留 `origin: webhook:{hookId}`；嵌套对象、数组与额外键保留。递归移除字符串值中除换行、制表符外的控制字符。不再仅提取 `text`，不再标记 `payloadOmitted: true`。持久化的是清理后的完整 JSON 封装及 user message，摘要仍覆盖完整认证原文。
- 每 hook 大小、每分钟速率、每日次数限额及审计已实现；原文硬上限 256 KiB。coordinator webhook delivery 上限提高到 2 MiB，给封装与序列化留余量，完整载荷不截断；direct consent 输入上限保持原值。验签、持久化成功返回 202，不等模型。
- 独立本机 HTTP Server 验收覆盖：人类创建/列出、Agent 管理 403、嵌套 JSON 202、签名错误 403、缺去重键/非 JSON 400、重放、256 KiB 完整 JSON 持久化、超限 413、吊销；核对 SA inbox 和 user message 及 Channel 消息数量。未替换线上 Server，未验收互联网投递。
- Webhook 本身不发 Channel 消息，SA 后续工具不被此入口拦截。现有 Routine 管理及 cron worker 已有；generic POST 不触发 webhook Routine 指令，尚未实现该关联，此次未新增引擎。
- 文件、multipart、非 JSON（仍返回 400）不在本实现范围；ADR-0014 文件库、ADR-0020 Teams/Slack/@ 桥接及其他预置集成未在此次实现。

## 代价与限制

- URL 与密钥持有者可以提交影响模型的不可信输入，SA 可能据此使用其既有授权工具；不能绕过工具权限与 Node grant，但也不能将限流或验签称为后续动作隔离。按上方 Owner 决定，不新增 Webhook 来源工具禁用规则。
- 验签、持久去重和唤醒已有实现（`pharos-server::integrations`、`pharos-server-host::worker`）；可用性仍以具体部署的验收为准，不能由本 ADR 推定。
