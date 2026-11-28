---
summary: 将 Node WSS / 客户端连接管理（心跳、在线、重连）从业务逻辑中拆出，经 ConnectionHub 特质交互；业务代码不直接碰 socket。当前单 VPS；扩展路线为独立网关进程 → 多网关负载均衡 → Redis/NATS 扇出并按 org/node 分片。NOW 已部分落地；扩容为文档。
---

# Server connection layer and scaling roadmap

状态：**部分落地（Partial）** — NOW：`ConnectionHub` 特质 + 内存实现、30–60s 心跳、仅状态变化的 status upsert、Node 侧抖动指数退避重连（见实现与测试）。FUTURE 扩容步骤仅为路线，未实现。

对照 **2026-11-28** axum / tokio-tungstenite 惯例：服务端须自发 Ping（库不会代发心跳）；客户端重连须指数退避 + **jitter**，避免惊群。

## 决定（NOW）

### 1. 连接与业务分离

- **ConnectionHub**（接口）负责：
  - 注册 / 注销 Node（或客户端）socket 出口
  - `send_to_node` / `broadcast`（按 tenant）
  - **presence** 事件入（上线/下线）
  - **inbound frames** 出（交给业务）
- 业务代码（session、dispatch、status 镜像等）**不得**持有或直接读写 WebSocket；只通过 Hub / inbound handler。
- 实现：`pharos-server-http::connection_hub`；Node stream 路由经 Hub 发 Welcome/Ping，经 handler 投递业务帧。

### 2. 心跳与状态推送

- Heartbeat 间隔 **30–60s**（当前 Welcome 广告 **45s**）；服务端按间隔发 `Ping`，缺席/写失败则拆线。
- Agent / machine **status 仅在状态变化时**写入/推送（`state` + `contextPercent` 指纹）；token 抖动不触发推送。

### 3. Node 重连

- Node（`pharos node connect`）：断开后 **jittered exponential backoff**（有上限）；成功会话重置 streak；`--max-reconnects` 仍有效。

## FUTURE（仅文档）

今日假设：**单 VPS**，同进程内 Hub + 业务即可。

| 步骤 | 内容 |
| --- | --- |
| 1 | 将 **gateway**（WSS 接受、心跳、Hub）拆成独立进程；业务经 RPC/队列消费 inbound。 |
| 2 | 多 gateway 挂在负载均衡后；粘性或可迁移的 Node 会话。 |
| 3 | Redis/NATS **pub/sub** 在 gateway 间扇出；按 **org / node** 分片；空闲 Node 降低心跳频率；每连接指标与限流。 |

### 容量假设（量级，非 SLA）

- 单进程 Hub：约 **1k–5k** 并发 Node 长连接（取决于帧速率与每连接状态体积）；超过则进入步骤 1–2。
- 心跳 45s：1k Node ≈ ~22 Ping/s 基线；状态变化推送远低于此。
- 分片后每 gateway 再按上述量级估算；跨 gateway 扇出延迟目标 &lt; 100ms（同区域）。

## 后果

- 正面：业务可测、可换传输；心跳/重连有统一策略；扩容有明确台阶。
- 负面：多一层抽象；多 gateway 前须先定义帧持久化与至少一次投递语义。
- 不做（NOW）：跨进程 Hub、Redis、粘性 LB。

## Sources

- Owner request 2026-11-28（connection layer NOW + scaling FUTURE）.
- Axum discussion #1127（须自管 heartbeat）；tokio-tungstenite / WebSocket.org 重连 + jitter 惯例（2026）.
- Related: [ADR-0008](0008-outbound-wss-node-and-capability-policy.md), [ADR-0023](0023-desktop-client-and-local-first-data-routing.md).
