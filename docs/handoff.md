---
summary: 2026-12-10 收尾：PG Host 已挂 Super Agent 订阅签发与上下文设置，并在测试服实测（issue 204 / 重复 409 / 撤销 204 幂等；settings 读写/复位）；下一步是 run/inbox 读、direct 发送、note/memory 与 coordinator human 门禁，随后 worker/Node、webhooks/connections/model keys、会话绑定，最后切换。
---

# Handoff — 2026-12-10（PG Host 车道，第二轮）

## 位置

- `origin/main` 含本轮提交；测试服 `pharos-server-pg-host-1` 镜像 `sha256:227ed24cf0c1…`（`57ff26b6`），命令第五个参数为 `/run/pharos/worker.json`，只监听 `127.0.0.1:18792`，`/ready` 200。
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

## 下一步（按序）

1. **SA 读写面（settings 已完成）**：按 `internal/design/2026-12-10_pg-sa-surface.md` 推进——先做 run/inbox 读与 `GET .../runs/{id}`，再做 direct 发送（`source_consent`/`source_intent`/`run_source`，Idempotency-Key = `source_intent.id`），最后做 note/memory 工具。注意 `source_consent.actions` 不含 `dispatch_task`，Web 客户端目前会发它，需先决定收窄前端还是走 v5 迁移。SQLite 参考在 `rust/crates/pharos-server-http/src/superagent_surface.rs`，PG 内核在 `rust/crates/pharos-server/src/business/pg_superagent.rs`，新增 HTTP 适配器仿照 `pg_superagent_owner.rs`/`pg_superagent_settings.rs`。
2. **解 `pg_coordinator_human`**：`rust/crates/pharos-server/src/business/host_seam.rs` 的 `coordinator_human_catalog_measured()` 目前无条件返回 `MissingCapability`；需在真实 PG18.7 上测量 coordinator human catalog，补 schema/catalog/hash（参照 `generic_human` 的测量与 `measured_pg.rs`）。
3. **worker/Node 投递**：PG worker 挂载、任务闭环、grant/attempt/review 迁移。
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
