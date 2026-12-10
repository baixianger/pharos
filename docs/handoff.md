---
summary: 2026-12-10 收尾：PG Host 已挂 Super Agent 订阅、设置、直接对话与 coordinator human 组件，并在测试服实测；下一步是 note/memory 工具与 PG worker 循环，随后 webhooks/connections/model keys、会话绑定，最后切换。
---

# Handoff — 2026-12-10（PG Host 车道，第二轮）

## 位置

- `origin/main` 含本轮提交；测试服 `pharos-server-pg-host-1` 镜像 `sha256:9eb8a5b7c870…`（`ff7b1683`），命令第五个参数为 `/run/pharos/worker.json`，只监听 `127.0.0.1:18792`，`/ready` 200。worker 绑定 agent `75a56833…`、token 文件 `/run/sa/agent-token`；active 订阅是 `sa-worker`，旧订阅已撤销。
- `pharos-pg`（postgres:18.7）与产品 SQLite stack 未动，产品仍由 SQLite 服务。
- 工作分支 `fix/tui-review-execution-20261207`，其 HEAD 与 `origin/main` 同源；提交后用 `git push origin HEAD:main` 触发 Server Image 构建。
- 备份 `/srv/pharos/pg/backups/sa-v3-20261210.dump`；清单 `docs/deployment/pg-switch-readiness.md`；runbook `docs/deployment/pg-switch-runbook.md`；PG 运维 `docs/deployment/pg-test-server.md`。
- 证据 `internal/evidence/2026-12-10_pg-provision/`：新增 `pg-superagent-owner-vps.json`、`pg-superagent-subscription-db.txt`、`pg-host-owner-deploy.txt`。

## 本轮完成并实测

1. 部署 `b55e25f5`：`/ready` 把 `pharos_superagent.manifest` 纳入严格检查。
2. `serve-pg` 接受与 `serve` 相同的可选第五参数 `WORKER_CONFIG_FILE`：bindings 经 `worker::pg_install_profiles` 成为 Host profiles，并挂载 `pg_superagent_owner` 的订阅 `PUT/DELETE`。无配置时表面不挂载（API 404），日志 `superagent owner disabled: worker configuration missing`；有配置时 `superagent owner profiles enabled`。
3. 测试服 worker 配置 `/srv/pharos/pg/config/worker.json`（0400、uid 10001）绑定 agent `a4ac49c9-87b4-467d-b5c7-1689a8318946`（`provision-sa-agent … opencode-go`），profile `af5159e5…`。
4. 实测（`https://pgtest.constpi.com` origin、真实 PG18.7）：登录 200；PUT 204；重复 PUT 409 `conflict`；未知 profile 403；缺 Origin 403；`Bearer pha1_` 401；DELETE 204；重复 DELETE 204（幂等）。DB 行 `state=revoked`、`model_ref=opencode-go`、`max_steps=3`、`max_tools=1`、`budget_ms=60000`、`config_revision=1`。
5. `GET/PATCH /api/v1/tenants/{t}/superagents/settings` 读写 v4 `user_setting`：GET null → PATCH 42 → 读回 42 → PATCH null → 读回 null；0/101 → 400，缺 Origin → 403，agent bearer → 401；复位写空值（无 DELETE 授权）。证据 `pg-superagent-settings-vps.json`、`pg-superagent-settings-db.txt`。
6. direct 对话：`POST/GET .../superagent/messages`、`GET .../runs/{id}` 落到 `source_consent`/`source_intent`/`run`/`run_source`/`inbox`/`message`。发送 202、同 key 同 body 重放同 run、同 key 改 body 409、`dispatch_task` 400、缺 Origin 403、agent bearer 401、run `accepted`；latest/before/default 取页与坏游标 400 均实测。消息体取 `inbox.body`（原文），不是 `message` 的 rig envelope。证据 `pg-superagent-direct-vps.json`、`pg-superagent-direct-db.txt`。
7. coordinator human：`pharos_human` 组件改为按源码哈希门禁，`init-pg` / `init-pg-component human` 可创建；测试服初始化成功（manifest 1、5 表、重复初始化被拒），`superagent-human-requests` 列表 200 空、无 cookie/agent bearer 401。view/decide 仍要真实 coordinator 请求（依赖 worker）。证据 `pg-coordinator-human-init.txt`、`pg-coordinator-human-vps.json`。
8. Super Agent 清单：`GET /superagents`、`GET .../channels/{c}/superagent` 返回 active 订阅的 channel/agent；availability 与 schedulerHealth 诚实为 `unknown`。实测 200 / `{"superagent":null}` / 401。证据 `pg-superagent-list-vps.json`。
9. worker 前置：`provision-sa-agent --token-file` 把一次性 token 写成 0600 私有文件；测试服 `/srv/pharos/pg/sa/agent-token` 的 SHA-256 与 `pharos_agents.credentials.digest` 一致（agent `75a56833…`），worker 配置已指向它。证据 `pg-superagent-token-delivery.txt`。
10. worker 循环：每个 binding 一个循环，先解析 agent token 与模型密钥；缺失时只记录状态、不取 run。上线后日志显示 `model credential unavailable`，run `f40a00c3…` 在多个轮询周期后仍是 `ready`/`steps=0`/`active_run=none`。订阅已切到 `sa-worker`（agent `75a56833…`），旧订阅撤销。证据 `pg-worker-loop-failclosed.txt`。
11. worker 认证与清理：循环用文件 token 成功 `authenticated`，并在每个 tick 过期清理超过 deadline 的 `ready` run（`f40a00c3…` → `expired`）；新增 `GET .../superagent/requests/{requestKey}` 恢复：发送 202 → request/run `accepted`，70 秒后均 `failed`，未知 key 404。证据 `pg-worker-auth-expiry.txt`、`pg-superagent-recovery-vps.json`。

## 下一步（按序）

1. **SA 运行面（剩余）**：note/memory 工具（`memory` 表已有授权，但入口是模型工具，会牵动 `CHANNEL_TOOL_POLICY_VERSION` 与两条路径的测试）；PG worker 循环（`worker::pg_run_ready_once` 尚未在 `pg_host` 启动，direct run 会停在 `ready`/`accepted`）。另需决定 `dispatch_task`：PG `source_consent` CHECK 不含它，Web 客户端会发，当前返回 400——前端收窄还是走 v5 迁移。设计与表映射见 `internal/design/2026-12-10_pg-sa-surface.md`。
2. ~~解 `pg_coordinator_human`~~：已完成（2026-12-10）。`pharos_human` 组件已测量并初始化，列表读取实测 200；view/decide 要等 worker 产生真实的 coordinator 请求后再验证。
3. **worker/Node 投递**：循环与订阅切换已完成（fail-closed 已验证）；下一步是让 run 真正被消费。模型凭据是硬前提：产品 worker 用 `tenantKey`（`mk_…`），PG profile 路径明确拒绝；需要 host 级 env/file 密钥或先做 PG model keys（见第 4 项）。拿到凭据后：注入 env/file → 重启 → 发一条 direct → 观察 run `ready→running→completed` 与 assistant 消息落库。
4. **webhooks / connections / model keys**：schema + 加密（host secret 派生）+ 投递/刷新/用量。
5. **会话绑定/恢复**。
6. **切换**：按 runbook 新空库重跑迁移 → agents 重登记 → 停旧 writers → 切流量 → 保留 SQLite 回滚。

## 重新部署

```sh
# 推送后由 .github/workflows/server-image.yml 构建 linux/amd64
ssh nearto-staging 'sudo docker pull ghcr.io/baixianger/pharos-server:sha-<12位提交>'
# 在 /opt/pharos/operations/production/compose.pg-host.yaml 里换成新 digest，然后：
sudo docker compose --env-file /dev/null \
  -f /opt/pharos/releases/review-fixes-5fee2610/source/Deploy/pharos-server/compose.yaml \
  -f /opt/pharos/operations/production/compose.all-images-locked.yaml \
  -f /opt/pharos/operations/production/compose.backend-fixes-worker.yaml \
  -f /opt/pharos/operations/production/compose.server-20261210-recipients.yaml \
  -f /opt/pharos/operations/production/compose.pg-host.yaml \
  up -d --no-build --pull never pg-host
```

## 已知坑

- PG 必须精确 **18.7**（`server_version_num=180007`）。
- 本机构建/测试 host 需 `RUST_ICU_MAJOR_VERSION_NUMBER=79`、`LIBRARY_PATH=/opt/homebrew/opt/icu4c@79/lib`，`PATH` 加 `/opt/homebrew/opt/icu4c@79/bin`，否则 `rust_icu_sys` 编译失败；运行再加 `DYLD_FALLBACK_LIBRARY_PATH`。
- `measured_pg` 哈希覆盖 `initializer.rs` 与各 schema/catalog：改这些文件必须同步哈希，否则能力静默变 `MissingCapability`。
- PG 里 `ORDER BY 1 COLLATE "C"` 非法。
- `pharos-server-http` 里任何用 `pharos-server` 的模块都要 `#[cfg(feature = "server-identity")]`。
- 新增 member crate 依赖必须同时提交 `Cargo.lock`。
- 授权形状是门禁的一部分：目录/超代理的 SAFETY 检查要求“表级 SELECT+INSERT、列级 UPDATE、指定表才 DELETE”，过宽会被判不安全。
- 测试服上验证时 `/srv/pharos` 属 10001，读取需 `sudo`；SQLite 只读副本要用 `immutable=1`。
- **SA 订阅**：`provision-sa-agent` 的 `MODEL` 原样写进 binding 的 `model_ref`；签发固定要求 `opencode-go`，用别的名字建的 identity 永远 403。profile id 是 `[tenant,channel,principal,memberInstance,agent,modelRef]` 紧凑 JSON 的 SHA-256；worker 配置的 `budgetMs` 必须等于请求的 `budgetMs`。
- worker 配置必须绝对路径、0400、属 uid 10001、非符号链接；容器以 uid 10001 只读运行。细节见 `internal/pitfalls/2026-12-10_pg-superagent-profile-scope.md`。
- `cargo test -p pharos-server-host --features worker --lib` 有 2 个既存失败（`PHAROS_SYNTHETIC_NODE_BINARY` 未设置，product feedback fullchain）；与本车道无关，不要据此改代码。
