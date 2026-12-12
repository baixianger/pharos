---
summary: 身份库采用固定上游生成的应用自有schema并由Pharos负责私有文件、原子初始化和版本验证；测试建表库不自动接管为生产身份库，本机合成身份/租户/Web联调已验收，部署及升级迁移仍开放。
---

# 版本化的身份存储

本 ADR 的私有文件与 SQLite schema 核验描述现有及单机后端。集中 Host 已选择 [PostgreSQL](0005-postgresql-central-host.md)；身份适配、schema 核验和迁移已于 2026-12-11 随 PG Host 切流量落地，证据见 `docs/deployment/2026-12-11_pg-cutover-record.md`。不能把下述 SQLite 验收视为 PostgreSQL 验收。固定上游生成定义、应用自有版本和显式迁移的原则继续适用。

身份信息与tenant业务库、组织到tenant映射库分开保存。Better Auth RS固定revision `23c89f4e51999fe5767804879c82c60249cf9f84`，采用其官方CLI生成应用自有身份及organization schema，并将store、组织模型与membership查询绑定到同一生成定义。Pharos拥有生成产物及独立版本策略。上游初始建表scaffold只用于空库，不能替代宿主的事务、文件权限、升级和完整性边界；逐表建立bundled测试实体也不能证明生产约束完整。

私有身份存储显式区分initialize与open：首次在新的0600文件中事务提交schema与版本、上游revision及插件manifest；重开核验受支持版本和实际物理schema/约束。未知、半初始化、宽权限、符号链接和约束不符的库拒绝打开，不隐式修补或采用现有测试库。首次失败后保留文件并拒绝自动认领，已有数据升级另设显式迁移。连接的外键策略必须实际验证，不凭preflight通过认定唯一索引或外键存在。

生成路线保留上游实体语义，代价是上游schema升级需要重新生成、审查并提供Pharos迁移；不自行根据字段名称添加唯一约束。特别是team membership的唯一性须按固定生成产物核实。实现、物理约束、真实HTTP与前端身份联调已在本机合成环境验收；参见[身份存储运行说明](../architecture/identity-store.md)。此决定不是部署完成证明，也没有已实现的旧库升级迁移。参考固定源码的[生成器](https://github.com/better-auth-rs/better-auth-rs/blob/23c89f4e51999fe5767804879c82c60249cf9f84/crates/cli/src/generate.rs)及[数据库说明](https://github.com/better-auth-rs/better-auth-rs/blob/23c89f4e51999fe5767804879c82c60249cf9f84/docs/content/docs/concepts/database.mdx)。
