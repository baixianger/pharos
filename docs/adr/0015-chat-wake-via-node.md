---
summary: 托管 Server 上的聊天唤醒经 Node 命令队列送达：待投递变成一条 chat.wake 命令，Node 本地校验 session.chat 能力、向已绑定的会话发提示、凭自己的凭证换取短期回复令牌；令牌不进队列，回复仍由 Agent 自己运行 pharos 命令；为提议状态，尚无实现。
---

# 聊天唤醒经 Node 送达

状态：**提议（Proposed）**，未实现。依据 [ADR-0008](0008-outbound-wss-node-and-capability-policy.md)、[ADR-0009](0009-hosted-threat-model.md)，并保持 [跨厂商协作路径](../architecture/cross-vendor-collaboration.md) 里描述的聊天核心语义不变。

## 前提：注入本来就发生在 Node 上

把消息交给 Agent 的那一步，一直是 Node 通过各厂商的会话适配器完成的：ACP（Cursor、Antigravity、OpenCode）、Codex 的 app-server、Claude Code 的无界面进程、dsh 的受管主机，都是 Node 本机的"原生客户端"。本 ADR **不新增任何注入方式**，只补上 Server 到 Node 的那一跳。

## 现状（读代码，2026-11-27）

聊天核心已有完整的待投递、认领、回复、防循环与对账。但认领聊天唤醒的只有本机与网状路径的投递器（`pharos-http/src/services/thread_delivery.rs`）。托管 Server 的 Node 命令队列（`nodes/me/commands/claim`）目前只承载任务派发，且只有 `session.send` 一种操作。所以托管模式下，一个绑定在远端 Node 上的成员（例如你电脑上的 Codex）收不到 Channel 里的消息。

## 决定

1. **聊天唤醒是 Node 命令的一种。** 托管 Server 为"绑定在某个 Node 上的成员"的每条待投递创建一条 `chat.wake` 命令，沿用现有的持久命令账本、租约与回执。命令编号取投递编号，所以重复创建是幂等的。
2. **命令里只有消息，没有令牌。** 载荷含投递编号、会话引用与被标为不可信的消息正文。**回复令牌不写进队列**，避免密钥落进持久账本。
3. **Node 自己换令牌。** Node 认领命令后，用自己的 `phn1_` 凭证向 Server 申请这一次投递的短期回复令牌（约 300 秒，只绑定这条投递的成员、会话与绑定版本，只能回复那条消息），写入本机 0600 文件。
4. **Node 本地是最终关口。** 执行前校验：本地策略开启了 `session.chat`；会话引用确实属于这个 Node 上的绑定；载荷大小受限。Server 的"允许"只是请求（ADR-0008）。这条命令能做的只有"向一个已绑定的会话发一段文本"，没有任何文件系统路径，所以不涉及授权目录。
5. **提示由 Node 组装。** Node 把消息、"不可信"标记与回复命令（指向 Server 的地址与本机令牌文件）拼成提示，经该厂商的会话适配器发出。各厂商的差别全部留在适配器里，命令本身与厂商无关。
6. **回复仍由 Agent 自己运行 `pharos … reply`，直接连 Server，不经 Node 转发。** 向 Agent 推送走 Node，向 Channel 或 Thread 发送、@ 别人走 CLI，这是两个方向（见[协作路径](../architecture/cross-vendor-collaboration.md)）。因此 Agent 所在机器需要能访问 Server。聊天核心不变：回复成功后原投递变 `consumed`；Node 的回执只表示"提供方已接受"，对应核心里的 `stored`。
7. **失败语义沿用核心。** Node 离线时命令留在队列，投递保持 `pending`；Node 重启后进行中的命令变 `uncertain`，不重放，只能显式对账；同一会话同时只有一条在途，其余按先进先出排队。
8. **防循环与成本控制不在这里。** 跳数上限仍由核心负责；基于 token 或时间的限流是单独的缺口，不由本 ADR 解决。

## 为什么令牌不放进命令

命令账本是持久的，运营方与备份都能读到。短期令牌虽然只有 5 分钟，但进入账本意味着它在被使用前一直以明文留在服务端。让 Node 用自己的凭证现换，则令牌只存在于 Server 的令牌哈希表和 Node 本机文件里，与 ADR-0009"凭据不出 Node"的方向一致。代价是多一次往返，且 Node 必须在线才能换到令牌，这本来就是执行的前提。

## 被否决

| 方案 | 否决原因 |
| --- | --- |
| 令牌随命令一起下发 | 令牌落进持久账本 |
| 让 Server 直接连用户电脑上的会话 | 违反"Node 主动出站、Server 不入站"的前提 |
| 新建一套并行的聊天命令队列 | 重复租约、幂等与对账逻辑；复用现有账本更简单 |
| 按厂商各做一种命令 | 厂商差别应留在适配器里，命令保持厂商无关 |

## 需要做的事

- 创建命令：在聊天核心发出待投递时，对"绑定在 Node 上"的成员写入命令（`pharos-chat/src/hosted_tasks.rs` 的命令账本或同构的新表）。
- Server 路由：令牌换取接口（仿 `nodes/me/commands/...`），并写入 OpenAPI。
- Node worker：`pharos-cli/src/node_worker.rs` 目前只认 `session.send`，增加 `chat.wake`，接入 `node_policy` 的 `session.chat` 与 `node_audit`。
- 会话适配器：复用现有 `SessionAdapter`，不新增厂商代码。
- 验证：双租户隔离（租户 A 的投递不能出现在租户 B 的 Node 上）、Node 离线与重启、`uncertain` 不重放、令牌只能回复那一条消息。

## 未决

- 托管模式下成员如何绑定到 Node（注册流程与谁有权绑定）。
- 回复命令里 Server 地址从哪里来（Node 配置还是命令载荷），以及多个 Server 时的区分。
- `chat.wake` 的命令过期时间：Node 离线很久后是否仍应投递一条陈旧消息。
- 无实现与验收，不能据此声称托管模式下的跨厂商协作已可用。
