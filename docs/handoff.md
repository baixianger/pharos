---
summary: 2026-12-10 收尾：PG Host 的协作面、projects/directory、迁移工具与 superagent v4 均已在测试服验证；剩余为 SA 运行面、worker、webhooks/connections/model keys 与会话绑定，随后才是切换。
---

# Handoff — 2026-12-10（PG Host 车道）

## 位置

- `origin/main` = `299df455`。产品 Server 镜像 `sha-5d86bef5e6b6`（SQLite），`/ready` 200，**未切换**。
- PG：容器 `pharos-pg`（`postgres:18.7`，回环）；库 `pharos` 已有 identity/control/business/agents/superagent(v4)/nodes/projects/directory/generic-human/generic-agent。
- PG Host：容器 `pharos-server-pg-host-1`（镜像 `3241db28…`），只监听 `127.0.0.1:18792`，`/ready` 200；`serve-pg` 现在同时服务 SPA。
- 备份：`/srv/pharos/pg/backups/sa-v3-20261210.dump`（superagent v3 升级前）。
- 就绪清单：`docs/deployment/pg-switch-readiness.md`；切换步骤：`docs/deployment/pg-switch-runbook.md`；PG 实例运维：`docs/deployment/pg-test-server.md`。

## 已在测试服验证（真 PG 18.7 + 实际请求）

身份/登录、tenants、channels、threads、频道与线程消息、members（含 agent 成员）、tasks、人机请求、agents 注册/撤销、agent 发言（移出/撤销即 403）、projects、directory（nodes/sessions）、SPA 与 API 404 分离、八 store `/ready`（含 superagent）。证据在 `internal/evidence/2026-12-10_pg-provision/`。

迁移（离线）：`migrate-sqlite-identity` → `migrate-sqlite-tenant` → `migrate-sqlite-collaboration`（频道/成员/线程/消息/任务）；测试服真实数据演练 4 频道/20 线程/30 消息/15 任务逐项一致。

superagent：v4 schema（memory/run_plan/user_setting）catalog 已测量（19 表/154 列/90 约束/28 索引，safe=true）；`migrate-superagent-v4` 已在手工 v3 库验证并**在测试服执行成功**（manifest 4、19 表）。

## 本轮新增

- `provision-sa-agent PRIVATE_CONFIG TENANT CHANNEL MODEL`：在 `pharos_agents` 建一条凭证（32 字节 token 哈希、一次性 `pha1_`）与一条 active binding（owner 成员、revision 1）。**已部署并在测试服执行**（镜像 `76d3a45b…`）：agent `3e19342f…`、owner `o1FVbQuS…`、频道 `e5a1d384…`、`test-model`、revision 1、active。

## 下一步（按序）

1. 部署新镜像，在测试服 `provision-sa-agent` 建一个 SA 身份。
2. `serve-pg` 加载 SA profiles（`worker::pg_install_profiles`），挂载 `pg_superagent_owner`；验证第一条订阅 issue/revoke。
3. SA 读写面：direct/note/settings 落到 v4 表；`pg_coordinator_human` 目前仍被硬门禁挡住。
4. worker/Node 投递（PG worker 挂载、任务闭环、grant/attempt/review 迁移）。
5. webhooks / connections / model keys：schema + 加密 + 投递/刷新/用量。
6. 会话绑定/恢复；最后按 runbook 切换（新空库重跑迁移 → agents 重登记 → 停旧 writers → 切流量 → 保留 SQLite 回滚）。

## 已知坑

- PG 必须精确 **18.7**（`server_version_num=180007`）。
- 本机构建 host：`LIBRARY_PATH=/opt/homebrew/opt/icu4c/lib`（运行再加 `DYLD_LIBRARY_PATH`）。
- `measured_pg` 哈希覆盖 `initializer.rs` 与各 schema/catalog：改这些文件必须同步哈希，否则所有能力静默变 `MissingCapability`。
- PG 里 `ORDER BY 1 COLLATE "C"` 非法（序号不能带 COLLATE）；已踩两次。
- `pharos-server-http` 里任何用 `pharos-server` 的模块都要 `#[cfg(feature = "server-identity")]`。
- 新增 member crate 依赖必须同时提交 `Cargo.lock`（CI `--locked`）。
- **授权形状是门禁的一部分**：目录/超代理的 SAFETY 检查要求“表级 SELECT+INSERT、列级 UPDATE、指定表才 DELETE”，过宽会被判不安全。
- 测试服上验证时：`/srv/pharos` 属 10001，读取需 `sudo`；SQLite 只读副本要用 `immutable=1`。
