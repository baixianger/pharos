---
summary: 测试服上的 PostgreSQL 18.7 只监听回环、独立于产品 compose；用 `pharos-server-host init-pg` 初始化五套 store，产品目前仍由 SQLite 提供服务。
---

# 测试服 PostgreSQL 实例

## 现状

- 测试服 `nearto-staging` 上有独立容器 `pharos-pg`（`postgres:18.7`，`--network host`，`listen_addresses=127.0.0.1`，`unless-stopped`）。
- 它与 `pharos-server` compose 完全独立：产品仍从 `/srv/pharos/data` 的 SQLite 提供服务，PG 里还没有产品流量。
- 路径：数据 `/srv/pharos/pg/data`（uid 999，容器内 `PGDATA=/var/lib/postgresql/18/docker`），密钥 `/srv/pharos/pg/secrets`（目录 0711，文件 0400 属 uid 999），隧道配置 `/srv/pharos/pg/config/tunnel.json`（root 0600）。

## 版本硬约束

`PgIdentityStore` 只接受 `server_version_num = 180007`（PostgreSQL 18.7）；16.x 会直接 `UnsupportedSchema`。镜像固定 `postgres:18.7`（`sha256:64c8b0d31e4ab6ea665e8426ea406a94bf52de3c05b3a4a8bf713704eefa9328`）。

## 角色

| 角色 | 用途 | 权限 |
| --- | --- | --- |
| `pharos_pg_migrator` | 初始化与迁移连接（数据库 owner） | LOGIN；非 superuser / createdb / createrole / replication / bypassrls，不加入其他角色 |
| `pharos_pg_app` | 应用连接 | 同上；按组件授予最小列级 ACL |

数据库 `pharos` 归 migrator 所有；`PUBLIC` 没有 CONNECT。

## 初始化（只在全新库上）

1. 私密配置必须由操作者所有、0600、绝对路径，JSON 只含 `app_url` 与 `migration_url`。
2. 运行 `pharos-server-host init-pg PRIVATE_CONFIG`。它依次建立 identity v2 → control v1 → business v9 → agents v2 → superagent v3，再以 app 角色重开验证。
3. 任一 namespace 已存在时拒绝，不接管、不迁移。

## 校验（app 角色）

```sql
select 'identity',format_version,instance_nonce::text from pharos_identity.pharos_identity_manifest
union all select 'control',format_version,identity_nonce::text from pharos_control.control_manifest
union all select 'business',format_version,identity_nonce::text from pharos_business.manifest
union all select 'agents',format_version,identity_nonce::text from pharos_agents.manifest
union all select 'superagent',format_version,identity_nonce::text from pharos_superagent.manifest
order by 1;
```

预期：五套 store 共用同一个 `identity_nonce`；版本依次 `2 / 1 / 9 / 2 / 3`；`pg_tables` 共 46 张；app 角色执行 `create table public.x` 被拒绝。实测输出在 `internal/evidence/2026-12-10_pg-provision/vps-verify.txt`。

## 从开发机连接

```sh
ssh -N -L 127.0.0.1:55435:127.0.0.1:5432 nearto-staging
```

配置里的 host/port 指向隧道端口；密码只存在 0600 文件（服务端 secrets、本机 `internal/evidence/` 下），不打印、不进命令参数。

## 停用与回滚

```sh
sudo docker stop pharos-pg && sudo docker rm pharos-pg
```

数据目录保留。删除 `/srv/pharos/pg` 前先备份；该容器不在产品请求路径上，停掉不影响现网 Server。

## 边界

这不是 PG Host。Host 仍拒绝 PostgreSQL 后端（`HostBackend::require_ready` 返回 `MissingCapability`），业务路由仍由 SQLite 的 `TenantAccess` 与 chat store 装配。缺口与里程碑见 `internal/design/2026-12-10_pg-host-lane.md`。
