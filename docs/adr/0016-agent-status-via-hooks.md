---
summary: Agent 的实时状态由各厂商钩子调用无感的 `pharos hook -- session status`（从 stdin JSON 解析本地 session_id 与事件并映射到 5 态）上报给本机 Node；Node 查绑定译成 pharos_session_id，经出站 WSS `agentStatus` 帧同步到 Server；未绑定则丢弃；状态只用于显示、不授权、约 2 分钟超时变为未知；为提议。
---

# 经 Agent 钩子上报状态

状态：**提议（Proposed）**。承接 [ADR-0015](0015-chat-wake-via-node.md)：那份决定了"向 Agent 发"走 Node 推送、"向 Channel 发"走 CLI，本文补上第三条线："Agent 现在在干什么"。

厂商事件与 stdin 字段见 [0016-vendor-hook-status-mapping.md](0016-vendor-hook-status-mapping.md)。Step 1 以 Claude Code 与 Codex 为起点。

## 现状

Node 目前只上报"节点在线"和"共享了哪些会话"。没有每个 Agent 的实时状态。`pharos hook --` 限时 1 秒、静默、fail-open，允许 `session` 等客户端根命令。钩子配置是全局或项目级的，**不能**为每个会话硬编码 `--session`。

## 决定

1. **状态由 Agent 自己的钩子上报，配置一次即可无感。** 钩子统一调用大致为：

   ```text
   pharos hook -- session status --owner-token-file /private/path/owner-token
   ```

   不要求在 hooks.json 里写死会话 ID 或状态。CLI 在 `--session` / `--state` 未显式给出时，或带 `--from-hook-stdin` / 非 TTY 的 stdin 时，从厂商写入的 **stdin JSON** 读取已核实字段 `session_id`（本地 vendor_session_id）与 `hook_event_name`，再按[配套映射](0016-vendor-hook-status-mapping.md)落到 5 态。显式 `--session` / `--state` 仍可用于手工或测试。
2. **状态是 5 个固定枚举，没有自由文本：**

   | 状态 | 含义 | 界面怎么说 |
   | --- | --- | --- |
   | `idle` | 空闲，可以接收消息 | 空闲 |
   | `working` | 正在处理 | 处理中 |
   | `waiting_human` | 在等人确认或回答 | 等你确认 |
   | `offline` | 会话已结束或进程已退出 | 已离线 |
   | `unknown` | 超时未更新，或事件不足以判定 | 状态未知 |

   不上报提示、工具参数或输出。`waiting_human` 只是显示提示，审批/提问内容仍走 HITL。
3. **钩子只报本地身份；Node 负责翻译。** 上报载荷是本地 `(vendor?, vendor_session_id)` 加状态（及可选的 `hook_event_name`），**不是**云端 `pharos_session_id`。本机 Node 查本地绑定/发布表，译成已登记的 `pharos_session_id` 后再出站同步到 Server（沿用 Node 凭证，不新开入站端口）。**未绑定或未发布的会话直接丢弃**，不发明身份、不同步。Server 只存每个（租户、Node、会话）最新一条状态与时间戳。
4. **状态只用于显示，不用于授权，也不改变投递语义。** 钩子可能被误配、伪造或丢失。
5. **会过期。** 钩子尽力而为（1 秒限时、静默）；崩溃发不出结束事件。超过约 2 分钟未更新显示为 `unknown`，并显示"最后更新于"。
6. **限量与合并。** Node 侧按会话合并（约 ≥1 秒），并限制每 Node 总速率。
7. **多个来源时取最新。** 钩子与适配器观察（如 ACP）以时间戳较新者为准；适配器可作为钩子缺失时的后备。
8. **`pharos hook --` 须转发 stdin。** 包装器继续丢弃 stdout/stderr、限时 1 秒、始终成功退出；为解析厂商 JSON，stdin 传给子进程（不再丢弃）。

## 为什么不让 Server 自己猜 / 为什么不在钩子里写死 Session

Server 看不到 Agent 内部。全局 hooks.json 也无法预知每个会话的 Pharos ID。由 stdin 带上厂商 session_id、由本机 Node 做绑定翻译，才能"配一次就无感"，并避免未纳入 Pharos 的会话污染云端。

## 代价与限制

- 各厂商钩子能力不同；映射见配套文档。
- 状态可能错或过时，界面须明示时间。
- stdin 字段以厂商文档为准；未识别事件保守处理（跳过或 `unknown`）。
- Node 翻译与丢弃语义依赖本地绑定/发布表正确。

## 需要做的事

- CLI：stdin / 显式参数解析与 5 态映射（已实现）；`hook.rs` 转发 stdin。
- Node（formerly Owner）：`POST/GET /api/v1/sessions/status` 按 `native_id` 翻译、丢弃未绑定、约 1 秒合并与 Node 总速率限制、约 2 分钟非 `offline` 显示为 `unknown`（本地已实现）；接受后入队 `GET …/sessions/status/outbound`。
- Server：`NodeStreamClientFrame::AgentStatus` + `/nodes/me/stream` 摄入；`GET …/nodes/{nodeId}/sessions/{sessionId}/status` 读最新条并约 2 分钟过期为 `unknown`（已实现骨架；OpenAPI/钩子安装另见后续）。
- 每厂商一份无感钩子模板（无硬编码 SESSION）；先 Claude Code / Codex；**尚未安装启用**项目钩子。
- 界面：状态标签与"最后更新于"。

## 未决

- 超时是否按厂商不同。
- 状态对 Channel 全员可见还是仅会话所有者。
