---
summary: 按部署形态划分存储：单进程单节点（单机与个人自托管）用 SQLite 加本地目录，多租户托管用 PostgreSQL 加 S3 兼容对象存储；两个后端各自实现、共用契约测试；记忆元数据在数据库、大块内容在对象存储；托管 PG Host 已于 2026-12-11 切流量。
---

# 集中 Host 使用 PostgreSQL

> 实现状态（2026-12-12）：托管 PG Host 已切流量，superagent v7、webhooks v2；本地/单机仍使用 SQLite。本文保留原决定与迁移边界，实施证据见 `docs/deployment/2026-12-11_pg-cutover-record.md`。

集中多租户 Pharos Host 采用 Rust + PostgreSQL，统一承载身份与租户映射、协作、任务、SuperAgent 和集成的持久状态。用户已确认该方向；本地 Node、离线 Session 和免外部数据库的单机 Host 保留 SQLite。此决定取代 ADR-0001 中集中服务初期采用每租户独立 SQLite 业务库的存储方向，其余资源归属、邀请授权、Session 本地保有和集中协作权威不变。

选择 PostgreSQL 是为了支持服务端并发事务，以及未来多个 API/worker 实例共享持久状态。代价是集中部署增加数据库运维，并必须重做依赖 SQLite 写串行化、文件锁、初始化和备份的实现。两个后端共享业务规则与 HTTP 契约，各自实现事务和迁移；不把数据库驱动的通用接口视为 SQL、锁和权限语义已经兼容。

## 修订：按部署形态划分存储（提议）

目标是让用户可以完全不依赖外部服务：单机运行 CLI，Agent 本地建 Channel，数据留在本机；喜欢再自托管或使用托管服务。

| 形态 | 数据库 | 大块内容（文件、快照） |
| --- | --- | --- |
| 单机 | SQLite | 本地数据目录 |
| 自托管（单进程单节点） | SQLite | 本地目录，或自选 S3 兼容存储 |
| 托管 / 多实例 | PostgreSQL | S3 兼容对象存储 |

1. **划分依据是"是否单进程单节点"。** 单租户、无多实例并发的场景用 SQLite；多租户或多实例用 PostgreSQL。这取代本文早先"集中服务只用 PostgreSQL、单机 Host 冻结"的倾向。
2. **接口用窄业务操作，不用通用 SQL。** 例如"追加消息并保证幂等与顺序""领取任务租约"，两个后端各自实现事务与迁移。
3. **共用契约测试。** 同一套测试对两个后端都必须通过，否则不得发布。没有它，两边行为迟早分叉。
4. **不追求功能对等。** 跨租户邀请、客人 Agent、文件签名链接和套餐计量需要他人可访问的服务器，只在自托管（联网）与托管存在；单机是单租户，入站 Webhook 默认关闭。
5. **可导出的 Channel 包。** 消息、文件、记忆可打包导出，并导入到另一种形态，用户由单机迁到自托管或托管时不做数据库层迁移。
6. **对象存储用统一的 blob 接口。** 实现为本地目录与 S3 兼容 API 两种。桶不公开，按租户与 Channel 分前缀，下载走短期签名链接，服务端加密。每租户数据密钥（ADR-0009 推迟项）在此处启用时再评估。
7. **记忆拆成两层。** 记忆的元数据（来源消息、作者与时间、版本、有效期、权限、撤销状态）在数据库，是权威；较长的记忆正文或快照作为**不可变对象**存对象存储，以版本或内容哈希命名。数据库行指向对象。理由：记忆需要按权限、来源、有效期查询与即时撤销，对象存储不适合；而大块内容放数据库会膨胀。删除先在数据库标记并停止检索，对象在保留期后清除，派生摘要与缓存随之失效（沿用 runtime-layout 的记忆规则）。
8. **一致性顺序。** 先写对象、再在事务中写数据库引用；孤儿对象由定期清理回收，不得出现数据库指向不存在的对象。

代价：两个后端与两种存储实现增加了维护量，换取单机可独立使用和托管可扩展。契约测试和导出包是控制这份成本的手段，不是可选项。

数据库上线不等于集群可用：任务领取仍需持久租约和 fencing，外部操作仍需幂等与未知结果恢复；Native 临时私密内容的进程归属与丢失语义须单独保留。数据库事务不能证明外部执行只发生一次。

租户表布局、驱动版本、数据库版本、RLS、连接池和迁移程序仍待实现设计；应用授权不可由 RLS 替代。PostgreSQL 文档说明表所有者及特权角色可绕过 RLS，也说明默认 Read Committed 不保证所有并发业务不变量，因此不能直接照搬 SQLite 的事务假设。[行安全策略](https://www.postgresql.org/docs/18/ddl-rowsecurity.html)、[事务隔离](https://www.postgresql.org/docs/18/transaction-iso.html)。

当前完整 Host 仍使用 SQLite；PostgreSQL 身份能力已实现并有独立验收，不能据此认定中央控制与业务存储已就绪，见[组件登记](../components.md)。本决策不授权迁移现有数据。实施须通过双租户隔离、并发领取与旧 owner fencing、丢响应与重启恢复、离线导入核对、实际备份恢复，以及单机 SQLite/Node 离线回归后再评估切换。

The internal `PgControlStore` organization mapping and receipt capability now has bounded real-PostgreSQL nominal validation. Six committed schema/ACL drift-and-recovery cases and independent control-state checks also pass. A separate real-PostgreSQL negative confirmed that one explicit, nonprivileged migration-role membership is rejected at the role check; schema absence was checked by the test itself, not an independent control-schema inspector. This covers one role combination, not all privilege combinations. It is not composed into the complete Host; remaining role/fault gates and central business stores remain open. See the control mapping row in [components](../components.md).

The PostgreSQL invitation ledger and shared initializer have a bounded real-database storage acceptance: one isolated exact fixture passed, with independent schema and least-privilege column ACL checks. The quota concurrency fixture contains one ordinary API seed and 98 synthetic owner-seeded rows, and must not be reported as 99 API creates. The shared-initializer Control nominal regression passed its real-PostgreSQL fixture and independent state/ACL inspection; its separate extra-role follow-up also passed with a verified synthetic grant and subsequent fixture cleanup. Neither this ledger nor the existing mapping capability is a composed PostgreSQL Host: current bootstrap, tenant runtime and business storage still use SQLite, and migration and full Host acceptance remain open. See [components](../components.md).

A bounded [unpaused BetterAuth WAN baseline](../../internal/evidence/review-remediation/pg-control-directory-baseline-pg-lifecycle-01/root-independent-check.json) passed one real-PostgreSQL fixture: three remove/create/accept cycles took 9774, 5423 and 5489 ms without the Control barrier. Each exceeds the original five-second combined race-mutation budget in this environment. This observation does not establish a race pass, exclude barrier-related locking, or establish production capacity; a colocated comparison remains open. Independent identity state and disposable-resource cleanup were verified. ADR-0006 records a subsequent decision; its implementation remains open.
