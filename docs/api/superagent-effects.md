---
summary: Super Agent run/cancel响应提供作用域隔离的effects事实，完成工具与Node任务完成分开，旧不结构化回执不推断成功。
---

# Super Agent效果查询

`GET /api/v1/tenants/{tenant}/channels/{channel}/superagent/runs/{run}`与相同run的cancel响应在原有`runId/status/blockedReason`外返回`effects`。沿用当前用户、成员实例、Channel和私有run所有权验证；其他成员读不到这些事实。原有消息列表仍是聊天文字，不作为执行证明。

每条effect来自原`sa_tool`账本：`operationId`是工具操作ID，`tool`是工具名，`state`保留pending/waiting/unknown/complete，`outcome`表达pending/waiting/uncertain/succeeded/rejected/unclassified。只有结构化回执明确`ok:true/false`才归类成功/拒绝；旧纯文字回执保持unclassified，不按措辞猜测。

`succeeded`只说明工具动作被账本确认。`dispatch_task`成功说明Server已受理派工，Node任务是否完成仍查看task/attempt结果和对应回执，不能从run completed或tool succeeded推断。

`references`仅携带有界资源ID、revision、resultDigest及状态；不返回工具参数、聊天正文或任意回执原文。工具操作ID与`references.operationId`可能分别指协调工具操作与其关联业务派工操作，应保留各自身份。

本变更是已有API的加法；机器客户端可忽略额外字段。OpenAPI由Rust导出，见`contracts/openapi/server.json`。

终态运行中的 `pending` 条目表示停止前尚未执行的记录，须结合运行状态读取；它不会因查询或历史恢复继续执行。新权限/参数拒绝使用结构化回执；历史非结构化回执仍为 `unclassified`。

## 工具使用的上下文与版本

`list_channel_messages` 使用现有 `channel.read` 权限读取当前 Channel 最近至多20条主频道消息，并将消息内容限制在32KiB内；结果保持时间顺序，`truncated` 表示省略了更早内容。作者的 `kind/origin/actorId/ownerPrincipalId/sessionRef` 来自服务端持久身份，正文中的身份声明不改变这些事实。单条读取也返回这些作者事实。访客触发的运行不获得这个新的本地频道枚举入口。

外部事件只是触发数据。harness 提示模型读取频道内的相关指令，并在条件尚未满足时等待；这不是确定性的工作流引擎，仍需对实际模型行为验收，不应把有界历史中缺失指令当作没有指令。Webhook 不要求绑定 Routine，也不因此禁用已授权的执行工具。

`dispatch_task.revision` 始终是 `create_task` 或 `read_thread` 返回的任务版本。模型工具 `list_execution_targets` 的授权版本改名为 `grantRevision`，与任务版本分开；HTTP API 的 execution-targets 既有字段不受此内部工具变更影响。任务版本或授权状态在派工提交前明确拒绝时返回失败回执；数据库、提交或不一致重放错误仍是 unknown。

本次工具及harness策略版本为 `pharos-channel-tools-v6`，Host与模型工厂共用工具定义、harness指令拼接和版本常量，避免两份定义漂移。完整模型配置pin仍保留：新运行使用新版本，旧运行的pin和unknown审计不改写、不自动重放。部署沿用原模型、worker文件与认证信息。
