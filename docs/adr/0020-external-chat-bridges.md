---
summary: 双向外部聊天桥（Slack/Discord/飞书/钉钉/企微/Telegram/Teams）一对一映射 Pharos Channel/Thread，外部人类为 external members，Node 中继入站与机器人出站；微信经官方 ClawBot 仅作管理员↔Super Agent 的 1:1 私聊控制面（非群桥）。套餐范围与外部审批是否允许仍未决。为提议，尚无实现。
---

# External chat bridges

状态：**部分落地（Partial）** — `pharos-server-http::bridges` 已有 connector 契约、`MemoryBridgeHub`、Slack Events 骨架、微信 ClawBot 1:1 stub（无 live token）。套餐范围与外部审批仍 **NEEDS OWNER**。承接 Channel 协作、入站 Webhook（[ADR-0013](0013-channel-inbound-webhook.md)）、聊天经 Node 送达（[ADR-0015](0015-chat-wake-via-node.md)）与 Super Agent（[ADR-0017](0017-super-agent.md)）。**Web UI 延后。**

Checked official platform docs/SDKs on **2026-11-28** (see Sources). Re-check before implementation per `AGENTS.md`.

## 决定

### 1. 双向 Channel 桥（群/频道类）

- **一平台一个 connector**（不是每个外部群一个进程模型）。支持：
  - **Slack** — Events API + bot token（`chat.postMessage` 等）
  - **Discord** — Bot Gateway（含 privileged `MESSAGE_CONTENT` 评估）
  - **Feishu / Lark** — 事件订阅（Webhook 或 SDK 长连接）+ 发消息 API
  - **DingTalk** — 推荐 Stream 模式机器人回调（`/v1.0/im/bot/messages/get`）
  - **WeCom（企业微信）** — 智能机器人/应用回调（加密回调 + `response_url` 主动回复）
  - **Telegram** — Bot API（Webhook 或 `getUpdates`；出站 `sendMessage`）
  - **Microsoft Teams** — Bot Framework Connector（Activity + `serviceUrl`）
- **映射：**
  - 外部 chat / channel → **一个** Pharos Channel
  - 外部 thread / reply chain（平台有则）→ Pharos **Thread**
  - 外部人类 → Pharos **`external` members**（非租户身份；不可越权执行）
- **流量：**
  - **入站：** Node（或托管 bridge worker）收平台事件，验签/鉴权后写入 Pharos；消息与 `@` 提及进入对应 Channel/Thread，可唤醒 Super Agent（文本仍不可信，见 [0009](0009-hosted-threat-model.md)）。
  - **出站：** Agent 回复与 ephemeral 成员结果卡，以 **该平台 bot** 身份发回匹配的外部 thread/channel。
- **密钥：** bot token / app secret 仅存 Server 机密存储；不进 chat、不进 Agent 可见配置、不写明文日志（同 0013 精神）。

### 2. 微信 ClawBot（非群桥）

- **不是**群桥。经腾讯官方 **微信 ClawBot / iLink Bot**（个人微信机器人）提供 **org admin ↔ 该 Channel Super Agent** 的 **私聊 1:1 控制面**。
- 能力：问进度、派任务、收完成与「需要你决策」告警；回复 approve / reject。
- **一 WeChat 账号绑定一 Super Agent / admin 对。** 消息落在「微信ClawBot」会话，不是向扫码账号发普通私聊。
- 实现参考：personal-dev 上已有 poller 设计（`/opt/grokbot-wechat`）；协议侧以 Tencent `openclaw-weixin` / iLink（`ilinkai.weixin.qq.com` QR bind + long-poll）为准，实现前在 personal-dev 复核。
- 不把个人微信群映射为 Pharos Channel。

### 3. 与既有入口的关系

- 通用 Webhook（0013）继续服务任意系统 POST；本 ADR 的 connector 是 **有状态、双向、身份化** 的聊天桥。
- 出站仍遵守 0015：Server 不把执行令牌塞进不可信文本；Node 本地策略与授权根复验。

## 未决（owner 尚未决定）

1. **套餐范围：** 仅付费 Organization，还是 Personal 也可用部分桥？
2. **审批面：** 外部平台是否允许完成 HITL approve/reject，还是 **只能在 Pharos** 内审批？

选定前：实现可先做 **入站镜像 + bot 出站文本**；外部按钮审批与个人档开通 **不得默认打开**。

## 被否决

| 方案 | 原因 |
| --- | --- |
| 把微信 ClawBot 当群桥 | 官方能力是个人绑定私聊控制面，不是群机器人产品面 |
| 每个外部群一个独立 Pharos 租户 | 破坏 Organization = tenant（0018）；映射应落在 Channel |
| Connector 凭证交给 Agent 读取 | 泄露即接管外部工作区 |

## 需要做的事（Server/Node，无 UI）

- 数据模型：`bridge_connection`、外部 id ↔ Channel/Thread/`external` member 映射、平台事件去重键。
- Node：平台接入进程或托管 bridge worker；入站正规化；出站 bot 发送；断线重连。
- 鉴权：每个管理与投递 API 做租户/Channel 授权；验签失败审计。
- 验收：映射往返、重复事件去重、密钥不进日志、微信路径不创建群 Channel。

## Sources（查阅日期 2026-11-28）

| Platform | Source |
| --- | --- |
| Slack | [Events API](https://docs.slack.dev/apis/events-api/), [chat.postMessage](https://docs.slack.dev/reference/methods/chat.postMessage/) |
| Discord | [Gateway / intents](https://docs.discord.com/developers/events/gateway)（含 `MESSAGE_CONTENT`） |
| Feishu / Lark | [Event overview](https://open.feishu.cn/document/server-docs/event-subscription-guide/overview), [im.message.receive_v1](https://open.larkenterprise.com/document/server-docs/event-subscription-guide/event-list) |
| DingTalk | [机器人接收消息 / Stream](https://open.dingtalk.com/document/dingstart/robot-receive-message)（文档页更新 2026-11-25） |
| WeCom | [接收消息](https://developer.work.weixin.qq.com/document/path/100719), [主动回复](https://developer.work.weixin.qq.com/document/path/101138), [回调配置](https://developer.work.weixin.qq.com/document/path/90930) |
| Telegram | [Bot API](https://core.telegram.org/bots/api/)（`getUpdates` / `setWebhook` / `sendMessage`） |
| Teams | [Bot Connector REST](https://learn.microsoft.com/en-us/azure/bot-service/rest-api/bot-framework-rest-connector-api-reference?view=azure-bot-service-4.0) |
| WeChat ClawBot | [Tencent openclaw-weixin protocol](https://github.com/Tencent/openclaw-weixin/blob/main/docs/protocol.md), [Clawbot 相关接口](https://developers.weixin.qq.com/doc/aispeech/knowledge/openapi/Clawbotrelated.html), [OpenClaw WeChat channel](https://docs.openclaw.ai/channels/wechat) |

## 代价与限制

- 各平台线程模型不一致（Discord 论坛帖、Slack thread_ts、Telegram reply）；映射表必须可演进。
- Discord 读消息正文可能需要 privileged intent 与审核。
- 无实现与验收，不能声称桥已可用。
