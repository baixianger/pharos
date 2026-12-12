---
summary: 集中 Host 的 PostgreSQL 业务数据采用共享租户键表和事务内授权；该设计已于 2026-12-11 随 PG Host 切换落地。
---

# PostgreSQL 租户业务数据

> 实现状态（2026-12-12）：共享租户键表与事务内授权已用于生产 `pharos_cutover`；成员唯一约束在真实库中复核通过。

作为 [ADR-0005](0005-postgresql-central-host.md) 的后续，集中 Host 的业务数据采用固定共享 schema，租户自有表以 `tenant_id` 开头的复合主键和外键约束租户引用。私有、已验证的租户能力负责在同一数据库事务中校验当前身份成员及频道权限，并原子保存消息、作者、投递状态、幂等回执和 outbox。每频道使用事务性计数器确保事件按提交顺序可见；普通 PostgreSQL sequence 不提供该保证。共享表减少逐租户 schema 的迁移和连接池配置复杂度，但仍必须逐查询绑定租户并检查权限，不能把复合外键或可选 RLS 当作授权替代。

强制当前成员权限的前提是数据库能保证每个组织和用户至多一条成员记录，并且业务事务与撤权操作使用相容的行锁；PostgreSQL 身份库的初始化代码已为成员表加上 `(organizationId, userId)` 唯一约束（`member_organization_user_unique`，见 `pharos-server/src/identity/postgres_store.rs`），但此处只核对了代码，未在真实数据库上复核；SQLite 本地身份库的 v2 schema 没有该约束；v3 目标 schema 已加入同名唯一索引（`local_atomic/member_unique.sql`），v3 参考 schema 检查与两个 v2→v3 迁移测试（设置 `PHAROS_TEST_MIGRATION_EVIDENCE_PARENT` 指向无符号链接的私有目录后）均通过，现有 v2 库不受影响。迁移尚未接入正常启动；测试库里没有成员行，"已有重复成员时拒绝迁移"的路径未被测试覆盖。租户映射预留也不等于业务运行时或 Host 已就绪。该架构在 2026-12-11 前尚未实现；切换后已用于生产 PG Host，离线单机 Host 和 Node 仍使用 SQLite。历史迁移授权边界保留，实施证据见 `docs/deployment/2026-12-11_pg-cutover-record.md`。

PostgreSQL 参考：[复合约束](https://www.postgresql.org/docs/18/ddl-constraints.html)、[行锁](https://www.postgresql.org/docs/18/explicit-locking.html)、[事务隔离](https://www.postgresql.org/docs/18/transaction-iso.html)、[sequence](https://www.postgresql.org/docs/18/functions-sequence.html)、[行安全](https://www.postgresql.org/docs/18/ddl-rowsecurity.html)。
