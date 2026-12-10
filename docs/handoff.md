---
summary: 2026-12-10：测试服 PostgreSQL 18.7 与五套 store 已就绪，并行 PG Host（M1）已上线并在测试服实测登录与 tenant 列表；产品仍走 SQLite，下一步 M2 频道表面。
---

# Handoff — 2026-12-10

## 当前位置

- `origin/main` = `001df493`；工作区分支等同 origin/main。
- 产品 Server：镜像 `sha-5d86bef5e6b6`，SQLite（`/srv/pharos/data`），`/ready` 200；客户端 2.0.27 在 mini 与 Pro。
- **PG Host（M1）**：测试服容器 `pharos-server-pg-host-1`，镜像 `@sha256:22bbebd4…`，只监听 `127.0.0.1:18792`，只提供 identity/tenants 表面。
- **PG 存储**：容器 `pharos-pg`（postgres:18.7，回环），五套 store 已由 `init-pg` 建立，owner 由 `bootstrap-pg` 建成（合成账号 `pgtest-owner@pharos.local`，密码在 `/srv/pharos/pg/config/owner-password`）。

## 本轮完成并验证

1. `pharos-server-host init-pg`：identity v2 / control / business v9 / agents v2 / superagent v3 一次性初始化，app 角色重开验证；本机与测试服各跑通。
2. `bootstrap-pg`：框架 sign-up → 组织 → 会话绑定的 tenant provision → 注销 → 回读 ready tenant；测试服实测返回 ready。
3. `serve-pg` + PG tenant bridge：登录、`/api/v1/me`、`/api/v1/tenants` 均按 PG 工作；无 cookie 401。证据 `internal/evidence/2026-12-10_pg-provision/`。
4. 测试服 PG 实例只回环、独立 compose、scram、secrets 0400；产品 stack 完全未动。

## 下一步（PG 车道）

- **M2**：PG 频道表面（channels/threads/messages/members，人类）。`pg_channel_stream` 的读/发已有，缺挂载、建频道与成员列表。
- 在公开入口前补 Host/Origin 前置中间件（产品 Server 有，PG Host 目前没有）。
- **M3**：agent/会话、Super Agent、worker/Node 投递的 PG 路径（Node 本地仍 SQLite）。
- **M4**：SQLite → PG 数据迁移与切换，保留 SQLite 回滚镜像。

## 主线其余步骤（不变）

定向投递逐目标状态 → 防循环 → 三目标端到端 → SA 记忆/计划（依赖 business v9→v10 + superagent v3→v4 迁移）→ Web 目视 → opencode → 收尾发版。

## 已知坑

- PostgreSQL 必须精确 **18.7**（`server_version_num=180007`）；16.x 直接 `UnsupportedSchema`。
- 本机构建 host：`LIBRARY_PATH=/opt/homebrew/opt/icu4c/lib`；运行再加 `DYLD_LIBRARY_PATH`。
- `serve-pg` 的 https origin 会下发 `__Secure-` cookie；用纯 HTTP 客户端验证时要手动带上该 cookie。
- Cargo.lock 记录成员依赖，新增 crate 依赖必须同时提交 lock，否则 CI 的 `--locked` 构建失败。
- 工作区两份 v10/v4 DDL 仍未完成（哈希门禁与实测 catalog），不能用于 provision。
- macOS CI 的 `pairing_live` 失败是已知 mDNS 环境坑，不是代码回归。
