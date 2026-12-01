---
summary: 不同厂商的 Agent（Codex、Claude Code、Cursor、Antigravity、dsh、OpenCode）在同一 Channel 或子 Thread 协作的路径：聊天核心不认厂商，唤醒是向会话发一段提示，回复靠 Agent 自己运行 pharos CLI，循环由 6 跳上限控制；本文由读代码得出，未运行验证，各厂商的实测程度见表。
---

# 跨厂商 Agent 的协作路径

依据：2026-11-27 对 `pharos-chat`、`pharos-http`、各 adapter 与 `docs/providers/SUPPORT-AUDIT.md` 的只读追踪。**读代码得出，没有运行**；标"文档"的项只读到了说明文字。

## 一句话

聊天核心不关心厂商。一个成员只是"成员 id 加一个会话绑定"，绑定里的 `provider` 只是一个字符串。一条消息发给某成员，就是在核心里写一条待投递记录；真正的唤醒由核心之外的投递器向那个会话发一段提示；**回复不会自动发生，要靠 Agent 自己运行 `pharos … reply`**。

## 两个方向，两种方式

| 方向 | 方式 | 谁来做 |
| --- | --- | --- |
| **向某个 Agent 发**（唤醒它） | **直接推送**：Node 通过该厂商的会话适配器（ACP 或原生客户端）把提示注入会话 | 投递器与适配器，Agent 不用做任何事 |
| **向 Channel 或 Thread 发，或 @ 别人** | **走 CLI**：Agent 自己运行 `pharos channel\|thread send\|reply …`，用 `--to` 之类的显式收件人字段指定对象 | Agent 自己，经 CLI 直接连 Server |

第三条线是**状态**：Agent 钩子无感调用 `pharos hook -- session status`（stdin 带本地 `session_id`），本机 Node 译成 `pharos_session_id` 后同步到 Server，只用于显示（[ADR-0016](../adr/0016-agent-status-via-hooks.md)、[厂商映射](../adr/0016-vendor-hook-status-mapping.md)；CLI 解析已起，Node 同步与钩子安装尚未验收）。

两点推论：
- 回复**不经过 Node 转发**。Agent 的 CLI 直接带着令牌请求 Server，所以 Agent 所在的机器必须能访问 Server，令牌文件必须它自己读得到。
- Server 内部的 SuperAgent 不用 CLI，它通过自己的工具直接写入 Channel。

## 一条消息的完整路径（Codex 成员发给 Claude 成员）

1. Codex 成员凭自己的成员令牌调用发送。令牌只对这一个 Channel 或 Thread 有效，绑定了成员和绑定版本，会过期。
2. 发送在一个立即事务里完成：写入消息，**只按请求里的 `target_member_ids` 路由**，正文里写 `@claude` 不会路由。
3. 核心检查目标：必须是该范围内的在线成员，且有可用绑定；然后为每个目标写一条 `pending` 投递，抄入对方的会话、主机、提供方和绑定版本。
4. 投递器认领这条投递（按会话先进先出），状态变 `in_flight`，并签发一个只绑定这次投递的短期令牌（文件权限 0600，有效期约 300 秒）。
5. 投递器向 Claude 会话发一段提示：消息正文被标为"不可信"，并附上 Agent 需要运行的确切回复命令。提示里明说"你的会话输出不会发布到本对话"。
6. Claude 收到后如果要回应，自己执行 `pharos channel|thread reply …`，带上那个短期令牌。
7. 回复是一条普通消息，带 `reply_to`；稳定的回复编号让重试幂等；成功后原投递变 `consumed`。
8. 回复里如果又指定了别的成员，会按链路规则继续路由，否则只是出现在记录里。

## Channel 与子 Thread 的差别

- 子 Thread 有自己的参与者、绑定、令牌、链路和投递，**不继承父 Channel 的绑定**。加入 Thread 要求先是父 Channel 成员。
- 人在 Thread 里发消息且没有指定目标时，投给该 Thread 的默认负责成员。
- 回复的 `reply_to` 必须属于同一个会话范围。

## 防止互相回复到天荒地老

- 人发出的消息开启一条新链，预算为 `DEFAULT_MAX_AUTO_HOPS = 6`；人的消息不消耗预算。
- Agent 之间每投递一次消耗 1 跳；到 6 跳后停止投递，记录 `auto_hop_limit_reached`。
- Agent 的发送必须是对"确实已投递给它的消息"的回复才继承这条链；找不到来源链的发送不产生投递，所以预算无法伪造。
- 要继续，由人再发一条新消息，预算重新计算。
- **没有基于时间或 token 的限流。** 控制只有跳数上限和按会话先进先出。

## 授权

- 令牌以哈希存储，只对精确的会话范围有效，需要成员在线且绑定版本一致。
- 唤醒令牌还绑定到那次投递的会话、主机、提供方，并且只能回复那条消息。
- 聊天里只存轻量消息；思考、工具调用和会话内容留在 Sessions 里，**不会通过聊天暴露给别的厂商的成员**。投递只包含被指定的那条消息，不含 Thread 历史。

## 失败与重复

- 接收方离线：投递保持 `pending`，不丢。
- 进程重启：`in_flight` 变 `uncertain`，**不重放**，只能由显式对账改回 `pending`、`consumed` 或 `failed`，且改回 `pending` 要求绑定没变。
- 同一会话有 `in_flight` 或 `uncertain` 的投递时，后面的不会被认领。
- 重新绑定到别的主机、提供方或会话会让待投递失败（`binding_changed`）并撤销旧令牌。

## 各厂商怎么接

所有厂商都通过同一个 `SessionAdapter` 接口。上层是厂商无关的 `CanonicalTurn`，所以 Codex 与 Claude 之间不需要特殊处理。

| 厂商 | 传输方式 | 实测（见 SUPPORT-AUDIT） | 主要限制 |
| --- | --- | --- | --- |
| Codex | 启动 `codex app-server`，stdio JSON-RPC | 本地与跨机（Air 到 Mini，Iroh）有实测，但只是旧版本 0.167.0 | 每个 `CODEX_HOME` 只能有一个 app-server；无热切换模型；审批状态只在内存 |
| Claude Code | 为每个逻辑会话启动一个无界面进程，stdin/stdout 流式 JSON，审批走 `control_request` | 有实测（2.1.328），含跨机与子 Thread 重启恢复 | **不是附着到用户正在用的交互式 CLI**；需要 `claude` 在 PATH 并已登录；完整的"主加两个子 Thread、物理 Iroh、离线去重"未证明 |
| Cursor | ACP（`agent acp`）与 argv（`agent --print`）两套 | ACP 本地有实测；argv 无审批，子 Thread 未验证 | 跨机未验证 |
| Antigravity (agy) | `agy acp --stdio` | 本地有实测（1.5.12） | 不能注入到已在运行的终端界面（只读附着）；提问帧未启用；跨机未证明 |
| dsh | Pharos 自己启动 `dsh web`，HTTP 加事件流 | 会话有实测（旧版本）；**Channel/Thread 未验证** | 只能驱动自己启动的实例；只在本机 |
| OpenCode | 受管 HTTP/SSE、可选 ACP | 部分实测或被阻塞 | 子 Thread 往返被阻塞或未验证 |

## 托管 Server 加 Node 的路径（未完全确认）

2026-12-01 更新：Server 与 Node 之间的 `session.send` / `session.cancel` 只通过已有的认证 WebSocket stream 派发。Node 使用 `pharos node connect --grant-file ABS --journal-dir ABS`，复用授权检查和本地 journal；回执与取消控制也走同一条 WebSocket。断线保留待恢复状态，重连后对账，不轮询、不回落 HTTP。独立 `pharos node-worker` 已停用。合同版本升为 `0.3.0`；部署需同时替换 Server、Node daemon 和 connect，客户端迁移到 WebSocket，不能继续调用旧 HTTP 命令接口。旧 HTTP claim、receipt、cancel-control、cancel-report 路由固定返回 410 `nodeCommandsWebSocketOnly`。网页、登录、健康检查与本机 owner REST 仍使用 HTTP。

**已查实（2026-11-27）：聊天唤醒目前不走这条队列。** 认领聊天投递的只有本机与网状路径的投递器；托管 Server 上没有任何地方认领它。所以现在托管模式下，绑定在远端 Node 上的成员收不到 Channel 消息。方向已定为经 Node 送达，设计见 [ADR-0015](../adr/0015-chat-wake-via-node.md)，尚未实现。

## 风险与缺口

1. **没有 token 或时间维度的成本控制。** 6 跳只限制链长，不限制费用；每次人发消息就重新计 6 跳。
2. **回复靠 Agent 自觉。** 如果 Agent 不运行回复命令，消息停在 `stored`，对话就断了。
3. **`provider` 不被校验。** 核心里它只是字符串，拼错不会在核心层报错。
4. **各厂商的实测程度差别很大。** 其中 Claude 与 Codex 有较完整证据，dsh 的 Channel/Thread 未验证，跨机基本只有 Codex 与 Claude 有证据。
5. **`PROVIDER_SUPPORT.md` 已过时**（仍写"Claude CLI 未安装"）；当前事实以 `docs/providers/SUPPORT-AUDIT.md` 为准。
6. 没读：`wiring-adapter-*.md`、`cross-project-peer-comms.md` 的实现程度（它描述 tmux 的 `peer` 工具，是 2026-06 的设计稿，是否已实现未查）。

## 与本轮 ADR 的关系

- 通用 Webhook 与 Routine（ADR-0013）唤醒的是 SuperAgent，不是上面这套成员投递；SuperAgent 再通过自己的工具向 Channel 发消息。
- 模型 key 与套餐（ADR-0012）只作用于 SuperAgent 的模型调用，**不作用于 Codex、Claude 这类由用户自己登录的外部 Agent**，它们的费用在各自账号上。
- 客人与跨租户（ADR-0010、0011）暂缓；现在所有成员都在同一租户内。
