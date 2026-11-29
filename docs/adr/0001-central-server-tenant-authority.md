---
summary: 采用集中 Pharos Server 管理租户内协作状态，执行节点保有 Session；当前一个租户，跨租户协作仅通过明确的 Channel 邀请。
---

# 集中 Server 与租户协作权威

已接受的架构方向，实施待完成。Pharos Server 统一管理 Channel、Threads、任务、事务 SuperAgent 和集成订阅；客户端共用权威状态，执行节点保有 provider 与原生 Session。这样把任务幂等、评审和派发放在一个事务权威中，代价是 Server 不可达时新的协作写入和派发等待恢复；不采用多 Host 对协作数据库的多主合并。

当前只启用一个租户；租户隔离从第一阶段建立。初期一个 Server 进程、租户目录和每租户独立业务库/文件根是现有 SQLite 实现；集中服务的存储目标现由 [ADR-0005](0005-postgresql-central-host.md) 改为 PostgreSQL，免外部数据库的单机版保留 SQLite。多 Server 选主和扩容仍需独立验收。租户 Agent 可通过明确邀请访问另一租户的特定 Channel，资源归属不变，邀请不隐含执行节点或凭据授权。

产品任务复用 Thread，独立执行 Session；不再增加平行 Ticket 实体。权限、状态转换和恢复属于程序，模型仅通过授权工具协调事务。目标契约见[Server 设计](../2026-11-22_ticket-handoff-design.md)，详细改动与迁移留在[计划](../../internal/plans/2026-11-22_pharos-server-improvement-plan.md)。

Session CLI/GUI 保持独立直连执行节点的能力。常驻 Node runtime 托管长时 Session；中央 Server 是协作和任务协调的依赖，不是普通 Session 操作的必经入口。两种入口共享节点执行仲裁，避免重复执行。

首版集中 Server 与 SuperAgent 单机部署。保留未来拆分 API replicas 与 SuperAgent worker pool 的能力；个人 Node 不随中央服务扩容，只有主动添加执行机器或未来提供云端执行池时才另行扩展执行容量。Channel 状态不绑定进程，领取工作使用持久租约和 operation 身份。多实例部署前迁移共享存储并做 fencing/故障验收，不将单机 SQLite/WAL 直接用于共享盘多写。[职责与扩容路线](../architecture/runtime-layout.md)

SuperAgent 模型/工具调用层采用 Rig，权限、记忆归属、任务账本与人类审批由 Pharos 管理；HTTP 契约采用统一 OpenAPI，内部 Node RPC/ACP 保持各自协议并映射同一业务类型。[契约协调](../architecture/api-contracts.md)
