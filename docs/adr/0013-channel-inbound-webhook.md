---
summary: 每个 Channel 可创建带密钥的入站 Webhook，外部系统 POST 后持久入库并立即返回 202，再唤醒该 Channel 的 SuperAgent；Webhook 内容按不可信输入处理，只能唤醒和发消息，不能直接派发执行；地址与密钥 Agent 不可见；Routine 把定时、Webhook、GitHub/Linear 统一为触发器。
---

# Channel 入站 Webhook

状态：**提议（Proposed）**，未实现。是 [集成订阅与唤醒](../architecture/integration-wakeups.md) 的通用化：那份文档已规定"验签 → 持久 raw inbox → 路由 → 唤醒 SuperAgent"的管线并以 GitHub 为例，本文只增加"任意外部系统按 Channel 调用"的入口，复用同一管线。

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

## 实现状态（2026-11-27）

- 已写（未编译、未运行）：`pharos-server/src/integrations.rs` 增加 `Source::Generic`、签名校验、正文只保留前 4096 字符并带 `origin: webhook:<id>`；`pharos-server-host/src/worker.rs` 放行 `generic` 提供方、按头部读取签名与去重键、接受时返回 202。订阅仍来自运营方私有配置，provider 取 `"generic"` 且不带其他来源字段。
- 去重设计：通用来源的摘要由"已签名的请求头加原始正文"算出，所以同一签名投递换 `Idempotency-Key` 重放仍是重复，而稍后用新时间戳重发相同正文（例如定时的 `tick`）是新投递。正文文字去掉除换行与制表符以外的控制字符。
- 未做：由 Channel 所有者创建、轮换、吊销 Webhook 的接口；每个 Webhook 的速率与每日唤醒上限；审计记录；Routine 与定时触发；GitHub/Linear 以外的预置集成。
- 更正：先前对照报告写"Linear 时间戳窗口未强制"有误，现有代码已强制 60 秒窗口。

## 代价与限制

- URL 与密钥泄露后，攻击者最多能消耗该 Webhook 的限额并投递不可信消息，不能直接执行，但可能被用于刷用量。
- 无实现与验收，不能据此声称 Webhook 已可用。
