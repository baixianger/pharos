---
summary: 讨论将 Super Agent 的执行 Worker 从 Server 中独立部署和伸缩；本文是未采纳的 RFC，不是 ADR，也不代表已有独立服务。
---

# RFC-008：独立 Super Agent 服务

状态：**Draft / 待讨论，尚未决定**  
日期：2026-12-03  
当前代码观察基线：`b1e42afa`

## 想解决什么

Super Agent 的模型调用、协调与恢复，和普通 Server API 的负载不同。希望以后可以单独部署、增加或减少 Super Agent 的执行容量，而不必同时扩缩整个 Server。

这里的“独立服务”指独立的运行和运维单元，不预设独立仓库、独立版本、微服务框架或新的消息中间件。一个 Channel 对应一个逻辑 Super Agent，不意味着为每个 Channel 启动一个系统进程。

本文征求意见，不授权实施重构；达成决定后再记录 ADR。当前客户端安装、升级和三平台发布工作继续按原范围进行。

## 当前已经分开了什么

| 部分 | 当前实现 | 距离独立部署的差距 |
| --- | --- | --- |
| 协调、上下文、压缩、模型接口 | [`pharos-server/src/superagent/`](../rust/crates/pharos-server/src/superagent/mod.rs)，包含 `Coordinator`、`ModelPort` 和 `ToolPort` | 代码模块已分开，仍属于 Server crate；当前协调器使用 SQLite Connection |
| 模型执行与任务轮询 | [`pharos-server-host/src/worker.rs`](../rust/crates/pharos-server-host/src/worker.rs) | 由 Host 启动进程内任务，绑定 Host 的配置、Bridge、状态和生命周期 |
| 启动与发布 | [`main.rs`](../rust/crates/pharos-server-host/src/main.rs)、[Server 镜像](../Deploy/pharos-server/Dockerfile) | `serve` 携带可选 Worker 配置；没有独立 Worker 启动角色或独立部署单元 |
| 独占与退出 | [`WorkerLease`](../rust/crates/pharos-server-host/src/worker_lease.rs)、[`HostLifecycle`](../rust/crates/pharos-server-host/src/host_lifecycle.rs) | 已有本地目录独占、停止与任务 drain；这不等于跨机器的任务领取或副本协调 |
| 定时唤醒 | Worker 循环中的 cron tick | 全部 Worker 停止时，没有已验证的外部自动唤醒路径 |

项目已有 PostgreSQL 业务存储与租约机制，但不能据此推断 Super Agent 当前整条执行链已支持多个分布式 Worker。尤其不能用多台机器各自的本地文件锁冒充分布式互斥。

## 供讨论的职责划分

```mermaid
flowchart LR
  U[Web / CLI / 外部事件] --> A[Server API：身份、授权、业务入口]
  A --> Q[持久任务、运行状态与回执]
  Q --> W[Super Agent Worker：模型与协调]
  W --> A
  A --> N[Node：Coding Agent 与项目执行]
  N --> A
```

这个图表示候选职责，不是已经确定的通信协议或数据库设计。

| 运行单元 | 候选职责 |
| --- | --- |
| Server API | 登录、租户与成员权限、Channel/Thread/任务的业务入口、人类审批、Node 连接与派发、查询与通知 |
| Super Agent Worker | 领取已授权的运行、恢复上下文、调用模型、请求工具操作、记录进展与结果、遵守预算和取消 |
| Node | 在用户授权范围内操作本机 Coding Agent、Session 和项目，提供可核对的执行回执 |

Worker 的服务身份与用户身份需要分开表达。任务必须绑定 tenant、principal、membership、Channel、Super Agent 和配置版本；Worker 不能通过填入这些 ID 自行获得权限。用户权限、授权或审批发生变化后，工具执行时仍须重新核验。

## 扩缩容需要成立的条件

**增加副本。** 多个 Worker 从同一持久权威领取任务；使用可核验的任务租约与 epoch，旧持有者失去租约后不能继续提交结果或副作用。不同 Channel 可以并行；同一 Channel 的串行范围、优先级和公平性需要明确。增加机器数不能绕过模型并发、租户预算和供应商限流。

**减少副本。** 待退出 Worker 先停止领取新任务，再处理正在运行的任务。可完成的任务提交最终回执；无法完成的任务保留恢复信息或明确标为未知。达到退出期限时不能把“模型调用被本地取消”当作供应商已停止，也不能把租约过期当作未知副作用可以重做。

**缩到零。** 这是单独的能力，需要仍然存活的唤醒方。新消息、Webhook 和到期 Routine 如何拉起 Worker、允许多长冷启动、等待期间显示什么状态，都要讨论。仅部署零个 Worker 加一个数据库，不会自行恢复处理。

**恢复与滚动更新。** 模型轮次、工具调用、任务操作 ID、配置版本和回执必须在 Worker 退出后仍可核对。重启先确认已有副作用，再决定继续；不承诺网络条件下无法保证的“模型只调用一次”。新旧 Worker 是否允许短时共存及不兼容版本如何拒绝领取，需要明确约束。

## 实现形态的候选

| 候选 | 好处 | 代价 / 待确认 |
| --- | --- | --- |
| 同一代码与镜像，增加 API / Worker 启动角色 | 最少交付变化，代码与版本容易同步；可独立启动和配置资源 | 需真正解除 Worker 对 API 进程内对象的依赖，不能只新增一个命令名 |
| 共用领域库，单独 Worker 二进制和镜像 | 依赖、权限和运维范围更清楚 | 多一个构建与发布单元，需要管理兼容性 |
| 继续同进程，只调整并发 | 当前维护成本最低 | 无法满足独立部署与独立扩缩容的目标，可作为过渡状态 |

建议先评估第一种的可行性，**尚未选定**。任务领取可以优先研究复用现有 PostgreSQL，但还需比较让 Worker 通过受限 Server 接口领取，还是直接访问专用数据库接口；不预设新增 Redis、Kafka 或 Kubernetes。

## 需要讨论的问题

1. 独立服务包含哪些后台任务：仅模型运行，还是也包含 cron、Webhook 后续处理和 Product Feedback？Webhook HTTP 接入是否留在 API？
2. Worker 直接访问哪些存储？Coordinator 的 SQLite 状态如何迁移？任务、上下文与回执各自的唯一权威在哪里？
3. Worker 怎样访问仍在 Server 内存中的 Node 连接与业务 Bridge？怎样认证、限定权限，并处理 API 暂时不可用？
4. 同一 Channel 的互斥范围是一轮模型调用、一项任务还是整个运行？等待人类审批时是否释放执行容量？
5. 第一阶段是否需要缩到零？如果需要，由谁保存并触发定时唤醒，冷启动等待上限是多少？
6. API 与 Worker 是否共用版本线？滚动更新时，旧任务和新 Worker 的兼容范围是什么？

## 若决定实施，怎样证明完成

验收应覆盖实际分进程部署，而不只看模块目录或编译结果：API 在 Worker 全停时仍能认证、接收请求并查询任务；两个 Worker 能安全处理不同任务，同一 Channel 不发生重复并发提交；执行中缩容、崩溃和失去租约后可恢复且未知操作不被盲目重放；权限撤销与跨租户拒绝仍有效；按最终选择验证滚动更新和零副本唤醒。

需要可观察的排队时间、任务积压、活动运行、租约年龄、失败与恢复、模型用量和退出 drain 状态。具体指标与扩缩容触发条件随部署形态讨论，暂不选择自动伸缩产品。

关联现有职责说明：[运行职责与目录归属](architecture/runtime-layout.md)。本 RFC 未修改其中已经接受的角色与授权约束。
