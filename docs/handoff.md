---
summary: 2026-12-10：M1–M3 前三步已在测试服实测通过；M4 已在测试服用真实数据演练——身份/租户/频道/线程/消息/任务逐项一致；剩下 agents 重登记、grants/attempts/reviews/outbox 与缺失的 SA/webhook/连接器 store。
---

# Handoff — 2026-12-10

## 当前位置

- `origin/main` = `001df493`；工作区分支等同 origin/main。
- 产品 Server：镜像 `sha-5d86bef5e6b6`，SQLite（`/srv/pharos/data`），`/ready` 200；客户端 2.0.27 在 mini 与 Pro。
- **PG Host（M1）**：测试服容器 `pharos-server-pg-host-1`，镜像 `@sha256:22bbebd4…`，只监听 `127.0.0.1:18792`，只提供 identity/tenants 表面。
- **PG 存储**：容器 `pharos-pg`（postgres:18.7，回环），五套 store 已由 `init-pg` 建立，owner 由 `bootstrap-pg` 建成（合成账号 `pgtest-owner@pharos.local`，密码在 `/srv/pharos/pg/config/owner-password`）。

## 本轮完成并验证

1. `init-pg`：五套 store 一次性初始化并重开验证；本机与测试服各跑通。
2. `bootstrap-pg`：sign-up → 组织 → 会话绑定 provision → 注销 → 回读 ready tenant；测试服 ready。
3. M1：`serve-pg` 挂 PG tenant bridge，登录、`/api/v1/me`、`/api/v1/tenants` 按 PG 工作。
4. M2：频道创建/列表、频道消息收发、Thread 创建/消息、成员列表（memberId + displayName）在测试服实测通过；错误 Origin 403、缺幂等键 400；重启后读回一致。
5. M3 第一步：在真实 PG18.7 上测量 generic human catalog 并与仓库参考比对相等，门禁改为源码哈希；测试服人机请求创建/列表/决策全部 200。
6. M3 第二步：同样测量并启用 generic agent registry；测试服 agent 注册（201 + 一次性 `pha1_` token）、列表、撤销均 200，错误 Origin 403。
7. M3 第三步：agent 入频道后带 `pha1_` bearer 发言，事务内重验凭证/能力/频道成员/租户 ready；读回 `author.kind=agent`；移出频道或撤销后 403。
8. M4 第一步：`migrate-sqlite-identity` 把 SQLite v2 身份的六张表复制进空 PG identity；本机验证迁移账号登录 PG Host 成功、id 不变。
9. M4 第二步：`migrate-sqlite-tenant` 预留 PG 租户并写 ready lifecycle；本机验证迁移账号的 `/api/v1/tenants` 返回新租户。
10. M4 第三步：`migrate-sqlite-collaboration` 复制频道/成员/线程/消息/任务；新库完整链演练，PG Host 读回全部 200。
11. M4 测试服演练：新库 `pharos_switch` 上迁移真实数据，channels 4 / threads 20 / messages 30 / tasks 15 与 SQLite 逐项一致；agent 成员按设计去重、agent 身份待重登记。
5. 测试服 PG 实例只回环、独立 compose；产品 stack 与 SQLite 数据未动。证据 `internal/evidence/2026-12-10_pg-provision/`。

## 下一步（PG 车道）

- **2026-12-10 端点盘点（测试服，登录态）**：health/ready/me/tenants/channels/threads/频道消息/线程消息/members/tasks/人机请求/agents/projects/nodes/sessions 共 15 项全部 200；`/superagents/settings` 与 `/webhooks` 仍是 404（未实现）。
- **members 现在包含已入频道的 agent**：返回 `kind/actorId/memberId/role/displayName`，agent 用自身 id 作为 actorId、owner 仍是人类；测试服实测 1 人类 owner + 1 agent。证据 `internal/evidence/2026-12-10_pg-provision/pg-members-with-agent-vps.json`。证据 `internal/evidence/2026-12-10_pg-provision/pg-host-endpoint-sweep.json`。
- `/ready` 现在覆盖七个 store 的存在性（control/business/directory/agents/nodes/projects/human），缺一即 503；本机用「删 projects → 503 → 重建 → 200」验证过，测试服同样 200。
- **切换就绪清单**已整理成一页：`docs/deployment/pg-switch-readiness.md`（已验证项 + 四类缺失 store + 两条路线）。
- **SA 身份 provisioning 已落地（2026-12-10）**：`provision-sa-agent PRIVATE_CONFIG TENANT CHANNEL MODEL` 在 `pharos_agents` 里建一条凭证（32 字节 token 哈希、一次性 `pha1_` token）与一条 active binding（owner 成员、revision 1）；本机 PG18.7 实测行正确。测试服部署该命令后即可为 SA 订阅准备身份。
- **SA 运行面下一步（设计已定）**：① `serve-pg` 增加可选 SA profiles 文件（`{id, tenant, model, instructions, budgetMs, humanInput…, credentialRef}`），用 `worker::pg_install_profiles` 构造 `HostModelProfiles`；② SA 身份 provisioning：目前唯一会写 `pharos_agents.credentials/bindings` 的路径是 `worker_grant`（绑 Node），订阅签发需要的 agent+binding 复用它或新增一个专用 provisioning 命令；③ 挂载 `pg_superagent_owner`（worker feature），`pg_coordinator_human` 仍被硬门禁挡着；④ 之后才做 direct/note/settings 的 v4 读写。
- **M4 切前清单**：agents 重登记 + 频道重挂；grants/attempts/reviews/outbox/receipt 重建；SA/webhook/连接器/模型密钥四项取舍；然后停旧 writers → 切流量 → 保留 SQLite 回滚。
- **切换硬缺口（未完成）**：PG Host 已挂载身份/租户/频道/线程/消息/成员/任务/人机请求/agent 注册/projects 与 SPA；directory 已在测试服验证（`/nodes`、`/sessions` 200）；仍缺 sessions、settings、webhooks、connections、model keys 与 Super Agent 运行面。完整步骤与回滚见 [PG 切换 Runbook](deployment/pg-switch-runbook.md)。
- `serve-pg` 现在也服务 SPA（参数为 `WEB_ROOT SECRET LOOPBACK_ADDR PRIVATE_PG_CONFIG`；Web 目录在镜像内 `/opt/pharos/web`）；`/api` 未命中仍是 JSON 404。测试服已按新签名部署，`/` 与 `/ready` 均 200。
- `init-pg` 现在也建 `pharos_nodes`、`pharos_projects`、`pharos_directory`（`init-pg-component nodes|projects|directory` 可补建）。directory 曾卡在两个真实缺陷：SAFETY 查询对无列级授权的列 `aclexplode` 了零维空 ACL 数组（必然报错），以及 initializer 给了表级 UPDATE/DELETE（应为列级 UPDATE + 仅 sessions/session_channels 可 DELETE）。两处都已修，测试服 `/nodes`、`/sessions` 200。
- 部署新镜像前，若要用 projects 页面，先对目标库执行 `init-pg-component <config> projects`；否则该页 503（host 本身能启动）。
- 测试服演练：需要一个新的空 PG 库（现有 `pharos` 库已有合成 owner），并停掉旧 writers 再迁。
- 测试服上的 M4 演练需要一个**空的**新 PG 库（现有 `pharos` 库已有合成 owner，迁移会被拒绝），切换库名需与现网 stack 分离。
- **M3 续**：会话绑定/恢复、Super Agent 订阅与运行（SA 需要 `pharos_agents` + model profiles 的 provisioning 路径，目前只有 worker grant 会写）、worker/Node 投递。
- **M4 底数（已盘点，2026-12-10）**：见 `internal/design/2026-12-10_m4-migration-plan.md` 与 `internal/evidence/2026-12-10_pg-provision/sqlite-inventory-20261210.json`。身份/映射/频道/线程/消息/任务/agent 可脚本迁移；**SA direct/note/settings、webhook、connections、model_keys 在 PG 侧没有 store**，切换前必须补或明确舍弃。
- 决策点：SA/worker 身份走 AgentTx（`pharos_agents`）还是现在的 generic registry；这决定 M3 剩余项和 M4 的 agent 迁移形态。
- agent 发言已定模型：`pharos_agent_registry` 的能力 + 频道成员表，事务内与业务写入同权；`pharos_agents`（AgentTx）仍是 SA worker 的独立通道。
- `pg_superagent_owner` 需要 Host 的 model profile 注册表，而 `serve-pg` 还没加载 worker 配置。
- 在公开入口前补 Host/Origin 前置（读请求目前只校验会话）。
- **M4**：SQLite → PG 数据迁移与切换，保留 SQLite 回滚镜像。

## 主线其余步骤（不变）

定向投递逐目标状态 → 防循环 → 三目标端到端 → SA 记忆/计划（依赖 business v9→v10 + superagent v3→v4 迁移）→ Web 目视 → opencode → 收尾发版。

## 已知坑

- PostgreSQL 必须精确 **18.7**（`server_version_num=180007`）；16.x 直接 `UnsupportedSchema`。
- 本机构建 host：`LIBRARY_PATH=/opt/homebrew/opt/icu4c/lib`；运行再加 `DYLD_LIBRARY_PATH`。
- `serve-pg` 的 https origin 会下发 `__Secure-` cookie；用纯 HTTP 客户端验证时要手动带上该 cookie。
- `pharos-server-http` 里任何用到 `pharos-server` 的模块都必须加 `#[cfg(feature = "server-identity")]`，否则 CLI 构建失败（本轮踩过）。
- Cargo.lock 记录成员依赖，新增 crate 依赖必须同时提交 lock，否则 CI 的 `--locked` 构建失败。
- 工作区两份 v10/v4 DDL 仍未完成（哈希门禁与实测 catalog），不能用于 provision。
- macOS CI 的 `pairing_live` 失败是已知 mDNS 环境坑，不是代码回归。
