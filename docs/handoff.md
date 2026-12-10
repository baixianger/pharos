---
summary: 2026-12-10 深夜：测试服上 PG 18.7 实例与五套 store 初始化已完成并校验，产品仍走 SQLite；下一步是 PG Host 的 M1（PG tenant bridge + 第二端口），主线其余步骤不变。
---

# Handoff — 2026-12-10

## 当前位置

- `origin/main` = `d96ae163`；工作区当前分支等同 `origin/main`（`fix/tui-review-execution-20261207`）。
- 客户端 **2.0.27** 在 mini 与 Pro 已安装；Server 镜像 `ghcr.io/baixianger/pharos-server:sha-5d86bef5e6b6`，`/ready` 200。
- 测试服新增 `pharos-pg`（`postgres:18.7`，`127.0.0.1:5432`，独立 compose）；五套 store 已初始化：identity 2 / control 1 / business 9 / agents 2 / superagent 3，同一 `identity_nonce`。**产品流量未切换，仍是 SQLite。**

## 本轮做了什么

1. 新增 `pharos-server-host init-pg PRIVATE_CONFIG`：identity → control → business → agents → SuperAgent 的一次性初始化，再以 app 角色重开验证；已有 schema 一律拒绝接管。
2. 测试服起 `pharos-pg`（回环、独立于产品 compose、scram、secrets 0400/uid 999、隧道配置 0600）。
3. 本机 PG 18.7 与测试服各跑通一次；校验输出在 `internal/evidence/2026-12-10_pg-provision/`。
4. 文档：`docs/deployment/pg-test-server.md`、`internal/design/2026-12-10_pg-host-lane.md`、`internal/pitfalls/2026-12-10_pg18-exact-version.md`。

## 下一步（PG 车道）

- **M1**：PG tenant bridge（`PgControlStore` 映射 + identity membership + `PgSessionAuthority`）→ `require_ready` 的 PG 分支 → 第二监听端口，`/health`、`/ready`、登录、tenant 列表。
- **M2**：PG 频道表面（channels / threads / messages / members，人类）。
- **M3**：agent/会话、Super Agent、worker/Node 投递的 PG 路径。
- **M4**：SQLite → PG 数据迁移与切换，保留 SQLite 回滚镜像。

## 主线其余步骤（不变）

逐目标状态 → 防循环 → 三目标端到端 → SA 记忆/计划 → Web 目视 → opencode → 收尾发版。

## 已知坑

- PostgreSQL 必须精确 **18.7**（`server_version_num=180007`）；16.x 直接 `UnsupportedSchema`，且 `init-pg` 把原因折叠成一句话。
- 本机构建 host 需要 `LIBRARY_PATH=/opt/homebrew/opt/icu4c/lib`，运行需要 `DYLD_LIBRARY_PATH` 同路径。
- 工作区两份 v10/v4 DDL 仍未完成：`measured_pg` 哈希与实测 catalog 未更新，不能用于 provision。
- CI 复现编译：`RUST_ICU_MAJOR_VERSION_NUMBER=72 cargo check -p pharos-server-host --features worker`。
- 部署中的 Server 仍 SQLite（`/srv/pharos/data/.../collaboration.sqlite3`），PG 迁移 runbook 目前只对 PG 实例有效。

## 尚未完成

- business v9→v10 + superagent v3→v4 迁移（卡在实测 catalog 测量）。
- 多 agent 定向投递：逐目标状态、防循环、三目标端到端。
- SA 记忆/计划（SQLite 两张表 + 四个工具）。
- Web 待办面板目视；opencode 接入。
