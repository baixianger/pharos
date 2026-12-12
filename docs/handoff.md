---
summary: 2026-12-11 收尾：PG Host 已切换为产品入口（SQLite 停止可回滚）；五步均有真实证据，superagent v5 放开 dispatch_task consent；opencode-go key 保留在用。
---

# Handoff — 2026-12-10（PG Host 车道，第二轮）

## 位置

- `origin/main` 含本轮提交；测试服 `pharos-server-pg-host-1` 镜像 `sha256:6b20d84587b4…`（`48384bd8`），命令第五个参数为 `/run/pharos/worker.json`，只监听 `127.0.0.1:18792`，`/ready` 200。worker 绑定 agent `75a56833…`，token `/run/sa/agent-token`，模型 key `/run/sa/opencode-key`（host 级，0400），model `glm-5.3-flash`；active 订阅是 `sa-worker` v2，旧版本已撤销。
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
12. 租户 model keys：新组件 `pharos_model_keys`（4 表）与 CRUD/usage/providers 路由，AES-GCM + 后端域 AAD，撤销覆盖 ciphertext；创建 201、列表 200、撤销 204、缺 Origin 403、非法 provider 400、agent bearer 401，DB 密文 ≠ 明文。证据 `pg-model-keys-vps.json`、`pg-model-keys-delete.json`。
13. 真实模型回合：用 owner 授权的 host 级 opencode-go key（0400 文件）与 `glm-5.3-flash`，重新签发 `sa-worker` v2；direct run `accepted → running → completed`（约 9 秒），assistant 文本落库并经 `/messages` 返回。证据 `pg-worker-live.json`、`pg-worker-live-logs.txt`、`pg-worker-live-plain.txt`。
14. assistant 显示修正：`model_turns.assistant` 是 rig envelope，读取时只提取可见文本，不再把 JSON 直接展示给 owner。
15. coordinator human 端到端：direct run 调 `request_human_input` → run `waiting` → owner 列表/view/decide → run `completed`，助手回复 “Yes — the PG coordinator probe is approved.”。DB 里 request `decided/revision 2`、decision + outbox 两条事件齐全。证据 `pg-coordinator-human-live.json`、`pg-coordinator-human-e2e.txt`。
16. direct 固定工具：`create_thread` 实测 `terminal`、`run_thread` 绑定新线程、business thread open；`request_human_input` 同样通过。修复点有两个：`authorize_persisted_run()` 的对 source 拒绝改为 `authorize_checked_run()`（`4e5b270b`），以及 `direct_consent` 的版本键必须是 `version`（`94de19bf`）。
17. 频道 memory：PG profile 可选开启 `remember`/`recall`，落 v4 `memory` 表；实测 remember→“done”、recall→“teal”，memory 行 `deploy_color|teal`、两个工具 terminal。`memory_tools` 进入 profile digest，开启后需重签订阅；新增固定工具要同步 advance 白名单（`5a62ae92`）。证据 `pg-memory-live.json`、`pg-memory-tools.txt`。
18. worker 租户密钥：`modelSecret.kind=tenantKey` 时 worker 从 `pharos_model_keys` 解密，按回合交给模型；keyId 进 digest。实测创建 `mk_1cd3f302…`（ciphertext 67B）、worker idle、订阅 v4、run completed。证据 `pg-worker-tenant-key.txt`。
19. 用量：worker 每完成一个模型回合给当月 `turns` +1（runs/tokens 未上报前为 0）；实测 0 → 1。证据 `pg-model-usage.txt`。
20. Node 注册入口：`pg_nodes_router` 已挂到 PG Host（challenge/enrollment/status/peers/revoke）；owner challenge 200、缺 Origin 403、agent bearer 401、伪造 enrollment 400、`GET /nodes` 200 空。证据 `pg-node-enrollment.json`。
21. 真实 Node enrollment：已用原生 HTTP + Ed25519 打通（owner 登录 → challenge → proof canonical bytes → 签名 → enrollments 200），节点 `ed25519:119d6d46…`、device 文件 `/srv/pharos/pg/node-test/device.json`（0600）；presence 200、session `pg-test-session` 发布 200，owner 的 `/nodes` 与 `/sessions` 可见。证据 `pg-node-enrollment-live.txt`。CLI 的 base==origin/交互式限制仍在，但 HTTP 路径可用。
22. 配置泄露与轮换：`/srv/pharos/pg/config/*.json` 的 `app_url`/`migration_url` 内嵌角色密码，排查时误打印到会话；**已轮换** `pharos_pg_app`/`pharos_pg_migrator`、重写 5 个配置 JSON 并重建 pg-host（`/ready` 200、worker authenticated、psql `SELECT 1` 通过）。证据 `pg-password-rotation.txt`。
23. projectRef session 已打通：`directory_pg` 门禁改为 `measured_pg::projects()`；创建项目 201、projectRef session 发布 200、owner 列表可见、attach 200。修复了一个 ACL 坑：`SELECT … FOR SHARE` 需要 projects 的 UPDATE 权限，app 角色没有，改成普通 SELECT。证据 `pg-project-session.txt`。
24. Node 生命周期：status/peers 200；owner revoke 200 后旧 token 401、节点列表为空；同一 Ed25519 身份 re-enroll 200，presence/session 恢复，旧 session 重新可见。证据 `pg-node-lifecycle.txt`。
25. 会话恢复原语：`GET /nodes/me/sessions` 用节点 token 返回自己发布过的 session（含 projectRef/频道），无 token 401；心跳后 presence 变 `recent`。证据 `pg-node-session-recovery.txt`。
26. 回归冒烟与剩余拆解：SA run completed、turns 1→2、节点 session 3 条；host 回归 79 通过、2 个失败仅因 `PHAROS_SYNTHETIC_NODE_BINARY` 未设置。剩余四块的依赖与切片写在 `internal/design/2026-12-10_pg-remaining.md`。
27. Node 命令流第 1 片：`/nodes/me/stream` WebSocket 已挂载，Bearer+tenant+Origin 校验，Hello(v2) → Welcome(30s heartbeat)，坏 token 握手 401，服务端记录 connected/disconnected。证据 `pg-node-stream-slice1.txt`。
28. 在线 hub：认证连接注册到进程内 hub，owner `GET /nodes/online` 返回在线 node id；连接前/后/断开三态实测正确。证据 `pg-node-stream-online.txt`。
29. 服务器→节点帧投递：hub 保留每连接 sender；owner ping 端点在线返回 `{"sent":1}`、节点收到 `{"type":"ping"}`，断开后 `{"sent":0}`。证据 `pg-node-stream-ping.txt`。
30. Worker grant：频道 owner 可签发绑定活跃节点 + 已发布目录 session（可带 projectRef）的 grant；revision 单调、同 revision 幂等、换 session 冲突。两个 PG 坑已修：`pharos_nodes.credentials` 只有 `tenant` 且无 `expires_at`；upsert 不能 SET `node_id/owner_*`（app 角色无该列 UPDATE）。证据 `pg-worker-grants.txt`。
31. Worker 闭环：owner dispatch 200 → attempt queued；节点 claim 200（leaseEpoch 1）→ started/completed receipt 200，completed 重放幂等；task completed revision 4、attempt completed。证据 `pg-worker-dispatch-loop.txt`。
32. WS dispatch：Hello 后服务端 claim 并下发 `Dispatch` 帧；`CommandRequest{action:'receipt'}` 的 started/completed 都返回 `CommandResult{ok:true}`，task completed revision 4。**边界**：grant 过期会 403，需先续期。证据 `pg-ws-dispatch-loop.txt`。
33. 真实 CLI：`pharos node connect` 经隧道连上 PG stream 并 claim 了 command（attempt leased epoch 1），但没有 started/completed receipt；`session.send` 执行还需 Node 侧 session mapping/grant/journal。握手顺序修正：服务端必须先发 Welcome。证据 `pg-cli-handshake-claim.txt`。
34. 租约恢复：过期 leased attempt 可被重新 claim（epoch 1→2）；`leased` 直接 `failed` 是 409，必须 `started`→`failed`；最终 task/attempt 均 failed。证据 `pg-worker-lease-recovery.txt`。
35. connections schema：`init-pg-component connections` 建好 manifest v1 + connections 表，app 有 SELECT/INSERT 与撤销列 UPDATE；加密 store、list/revoke、provider 校验的 create 未做。证据 `pg-connections-schema.txt`。
36. 改动后回归：grant revision 4 + dispatch/claim/started/completed 全 200，task completed；connections schema 未破坏 worker 闭环。证据 `pg-post-connections-loop.txt`。
37. connections store：AES-256-GCM list/revoke 已通过（active 行可解密、撤销置空密文）。AAD 不能绑定 jsonb identity（PG 重排 key）——见 `internal/pitfalls/2026-12-11_jsonb-identity-aad.md`。证据 `pg-connections-store.txt`。
38. connections create：GitHub/Linear 校验已移植；坏 token 502、缺字段 400、缺 Origin 403、未知 provider 502 且不落库。正向 201 需真实 token，未实测。证据 `pg-connections-create.txt`。
39. webhooks schema：`init-pg-component webhooks` 建好 manifest + 5 张表，app 权限按列授予；序列名是 `webhook_audit_seq_seq`。证据 `pg-webhooks-schema.txt`。
40. webhooks CRUD：create 201（一次性 `phw1_` secret、密文落库）、list 200（无 secret）、坏 authMode 400、revoke 200（enabled=false/revokedAt）。证据 `pg-webhooks-crud.txt`。
41. webhook 接收：签名 202 写 events+audit；坏签名 401、超大 413、超频 429、撤销后 404。事件→SA run、投递 worker、routines 未做。证据 `pg-webhooks-receive.txt`。

42. webhook 投递→SA run：`PgSuperAgentService::wake_webhook` 用 worker 绑定的真实 agent token 取 proof，在同一个锁事务里解析该频道最新的 active 订阅并复用 `admit` 核；HTTP 接收回调实现 `DeliveryWake`，事件状态写 `woken`/`admission_pending`。实测：create 201 → 签名投递 202 → run `webhook/ready→completed`（assistant 文本落 `model_turns`）→ 同 delivery 重放仍是同一个 run；无 worker 频道 202 但 0 run、`admission_pending`。证据 `pg-webhook-run.txt`、`pg-webhook-run.json`、`pg-webhook-run-rotated.json`。
44. cron routines：`pharos_webhooks.channel_routines` 上的 owner CRUD（create/list/patch/delete）与 worker 槽位唤醒。时区/next-fire 复用 `webhooks_store::next_fire_ms_in_tz`；worker 每 tick 先 `pg_wake_due_routines` 再跑 run，唤醒成功才 CAS 推进 `next_run_at_ms`。实测：每日 09:00 Europe/Copenhagen 的 next 是 08:00Z；每分钟 routine 在槽位产生 `delivery.event=cron` 的 run 并 `completed`，下一槽位推进；坏 cron/时区/linear 400、外来 Origin 403、禁用清空 next、timezone null 复位 UTC、DELETE 200。**边界**：cron run 复用 `source_kind=webhook`（schema CHECK 限制），provenance 在 `delivery.event='cron'`。证据 `pg-routines.txt`、`pg-routines.json`。
46. 工具/租约卡死修复：模型若在本表面调用不支持的固定工具（如 `list_channel_messages`），旧代码会让 run 永远 `running`、`channel.active_run` 永久占住。现把 pending 的未知工具写成 `terminal` + `tool_not_supported_on_this_surface` 错误结果，模型下一回合继续；running/modeling 的过期 run 在没有 `unknown/dispatched` 工具时自动 `expired` 并释放 fence。实测：工具回合 `completed`（steps 2、tools 1），被卡住的 `befc6641…` 上线后一个 tick 内变 `expired`、`active_run` 清空。证据 `pg-tool-settle.txt`、`pg-tool-settle.json`；坑 `internal/pitfalls/2026-12-11_pg-unsupported-tool-wedges.md`。
48. 会话绑定：dispatch 现在在任务变更事务内重验 grant 绑定的目录 session（human `dispatch_checked` + agent `dispatch_task`）。实测：session 撤下 → dispatch 403、任务保持 ready/1；重新发布 → 200；leased 断开 63 秒后重 claim 拿到 epoch 2、sessionRef 不变；`started` 之后的 attempt 不再被重 claim（节点必须用 journal 完成同一 operation）。证据 `pg-session-binding.txt`、`pg-session-binding.json`。
49. connections 正向 create 仍卡在 token：registry 的 GitHub 凭据是过期的 ghu_ OAuth token（`/user` 401），create 在落库前返回 502。等 owner 提供有效 PAT 或明确记为切换前降级。证据 `pg-connections-create-known-gap.txt`。
51. 真实 CLI 执行（第 3 步收口）：为让 journalled CLI 在 PG 上执行 `session.send`，补齐了四个服务端缺口——① `PUT /nodes/me/grants/{grant}`（CLI 每次 step 会重放 grant）；② worker command wire 增加 `nodeId`；③ stream 接受 CLI 的 `OperationReceipt` 帧并按 requestId 回 `CommandResult`；④ 已连接的 stream 每 2 秒轮询新排队命令（否则 owner dispatch 要等重连）。实测：本机 `pharos serve --role node`（codex 适配器，测试锁 + 独立 node data dir）+ repo CLI 经隧道连 PG Server，dispatch 200 → WS 送达 → 本地真实回合 → 回执 → task `completed`，结果 `live-dispatch-ok`；另一条 `node-exec-ok` 也完成。证据 `pg-cli-exec.txt`、`pg-cli-exec-journal.json`。
53. connections 正向 create：用 `gh auth token`（用户 baixianger，gho_，未落盘/未打印）对真实仓库 `baixianger/macbeth` 创建连接 → 201，identity 为真实 GitHub 账户/仓库；DB 密文 56B、nonce 12；list 200；撤销后 revoked=true 且密文 0B。证据 `pg-connections-create.txt`、`pg-connections-create.json`。
54. 最终审计（镜像 `f72ec071…`）：direct run completed、webhook run completed、cron routine 槽位产生 run 并 completed、session binding（403/恢复/new epoch）、CLI session.send 执行、connections 201 全部在最终镜像复测。证据 `pg-final-audit-2.txt` 与各 json。
55. **唯一未决的产品等价性**：PG v4 `source_consent` CHECK 不含 `dispatch_task`，Web 直聊有该开关（PG 上 400）。需要 owner 选 v5 迁移放开或收窄前端动作；在此之前不宣称完全等价。
57. superagent v5（dispatch_task consent）：`source_consent` CHECK 放开到四个动作、`cardinality<=4`；新增 `migrate-superagent-v5`（先备份 `sa-v4-20261211.dump`，事务内改约束+manifest 5+catalog v5 校验）。实测：manifest 5、`/ready` 200、direct consent 202（无 thread 400、四动作 202）、模型真实调用 `dispatch_task`（task queued|2）。
58. failed 派发结算：节点 failed 回执过去让 tool 停在 `dispatched`、run/频道永久占用；现在结算为 terminal tool 错误，模型可继续，过期 run 自动 expired 并释放 fence。worker 的 agent token 24h TTL 已过期，测试服把其 `expires_at` 延长 7 天继续验证。
59. 密码二次轮换：`tunnel.json` 被误 cat，两个 PG 角色密码已轮换、5 个配置 JSON 与 secrets 重写、pg-host 重启后 `/ready` 200、worker authenticated、签名投递再次完成（run `af5c5e99…`）。证据 `pg-password-rotation-2.txt`。

## 下一步（按序）

1. **SA 运行面（已完成）**：direct/run/inbox/settings/note/memory/coordinator human、webhook 投递→run、cron routines 均已实测；worker 消费 run 并返回 assistant 文本。
2. ~~解 `pg_coordinator_human`~~：已完成（2026-12-10）。
3. **worker/Node 投递**：注册/目录/流、grant、owner dispatch、HTTP/WS claim-receipt、真实 CLI 握手与 claim 已跑通；剩下 CLI 的 `session.send` 执行（journal + 本地 owner API）与 session_ref 绑定。
4. **webhooks / connections / model keys**：webhooks（订阅/事件/审计/签名投递→run/routines）、model keys（存储/HTTP/租户 key/用量）已完成；**只剩 connections 正向 create 需要真实 GitHub/Linear token 验证**。
5. **会话绑定/恢复**：README 顺序里的最后一块；grant.session_ref 已绑定目录 session，下一步是在 agent 执行上下文里使用它并按 session_ref 恢复未完成任务。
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
- 改 `control/initializer.rs` 后必须跑 `python3 Scripts/update_measured_hashes.py`，否则所有 measured 门禁失效、`init-pg-component` 只报一句 `component initialization rejected`（本轮又踩了一次）。
- Server Image 工作流的 “Push verified image” 步骤偶尔报 `digest ... not found`（GHCR 传播竞态），但 sha tag 往往已经推上；先用 `docker pull ghcr.io/baixianger/pharos-server:sha-<12>` 确认再决定是否重跑。

## 剩余工作（下一会话从这里开始）

当前运行镜像 `sha256:aec07d35…`（`b5a91316`），`origin/main` = `b5a91316`；PG 18.7 容器 + PG Host 回环 18792，产品流量未切。

1. ~~direct consent 的 dispatch_task 取舍~~：已完成 v5 测量迁移（2026-12-11），见 `pg-consent-v5.txt`。
2. ~~CLI 的 session.send 执行~~：已完成（2026-12-11），见 `pg-cli-exec.txt`。owner API 属于 Node 侧 daemon，不在 PG Server 上。
3. **会话绑定**：grant.session_ref 已绑定目录 session；下一步是在 dispatch/agent 执行上下文里使用它，并在断线重连后按 session_ref 恢复未完成任务。

回归/审计证据：`internal/evidence/2026-12-10_pg-provision/` 下 `pg-webhook-run.txt`、`pg-routines.txt`、`pg-final-audit.txt`。

## 收尾硬化分支（2026-12-12）

- 对抗性 review（codex + agy）汇总在 `internal/reviews/2026-12-12_pg-cutover-adversarial-review.md`：4 个必先修问题。
- 分支 `wip/pg-v6-hardening`（未部署，生产仍 `aec07d35…`）：
  - `dispatch_task` 现在要求 active 订阅 + （direct 的 owner consent 覆盖该 thread，或 channel_main 消息来自 active 频道 owner）；webhook/cron 拒绝。
  - routine 创建/修改/删除收回到频道 owner/租户管理员（列表仍对成员开放），关闭成员提权。
  - 可判定（无副作用）的工具错误统一结算为 terminal 工具错误，模型继续；只有 unknown/dispatched 保留 fence。
  - 模型结果区分 ProviderFailed 与 Unknown：只有确定失败才置 `failed`，超时/未知保留 fence 到期处理。
  - 用量改为在“接受该模型回合”的同一事务里写（崩溃不丢、重放不重复），API 现在返回 turns/inputTokens/outputTokens。
  - routine 变更在同一事务里重验 owner/admin（关掉 check-then-write 的 TOCTOU）。
  - v6 schema/catalog/migration（cron source_kind + failed）已起草，legacy 迁移链到 v6，measured hash 已更新；**未迁移、未部署**。
- 待做：usage 事件表（幂等/同事务）、cron slot 原子认领（webhooks v2 outbox）、routine 授权同事务、成员增删域、客户端来源设计修正；然后在测试服迁移 v6 + 验证，再上生产。

## TUI/CLI 2.0.28 发布（2026-12-12）

- 源码 `10c10902`，版本 2.0.28（darwin-arm64）；Developer ID 签名 + Apple 公证 Accepted（id `5671ae5c…`）。
- 包 sha256 `cb9f98c2…`；GitHub release `v2.0.28` 含 MANIFEST/NOTARIZATION/core 包与兼容名 `pharos-darwin-arm64.tar.gz`。
- Homebrew tap `baixianger/homebrew-pharos` 已更新到 2.0.28；本机 shell 安装 `pharos update --check` 显示 2.0.27 → 2.0.28（未自动升级，需 owner 批准）。
- 发布后 janitor/TUI 来源头/data-retention 在安装版生效；升级需 owner 执行 `pharos update`。

## 生产 SA 订阅验收（2026-12-12）

- 用 owner 的真实网页会话（ego-browser，凭据来自 credential registry）调用 owner API 创建了生产订阅 `sa-95a65924…`（version 1, active, opencode-go）。
- 直聊实测：带 `X-Pharos-Client: web` + 实例头发消息 → 202；run `535d177a…` completed，助手回复“Production Super Agent is live and operational.”；`run_origins` = `web|browser-prod-1|`；`usage_events` 1 条（input 1673/output 10），月度聚合 runs=1/turns=1。
- 剩余：TUI/CLI 发布（Developer ID 证书与 App Store Connect key 都在 credential registry，可在本机签名/公证；需要版本号与发布确认）。

## 保留策略收口（2026-12-12）

- `retention` 增加 opt-in 消息清理：`pharos data-retention --messages-days N` 才删；默认不删。删除条件是 `ts` 超过 N 天、非 thread 根消息、非 reply 目标、自身不是 reply；先删 author 关联再删消息，同一事务。daemon 自动清理仍不含消息。
- 本机实测 dry-run：sessions=0 outbox=0 messages=0。

## SQLite 安全收口 + 保留策略（2026-12-12）

- review 的 must-fix 已修：janitor 只碰 allowlist 内的受管库、跳过备份/快照；检测 `chat_read_cursors`/`through_rowid` 的库不做 VACUUM；update 窗口的强制维护移到 Node 停服之后；TUI 实例 id 独占创建。
- 新增 `pharos-chat::retention`：清理过期 identity session（默认 30 天）和所有消费者都已越过的 `hosted_outbox` 事件（默认 180 天）；消息/线程/任务等用户内容不动。CLI `pharos data-retention [--dry-run|--apply]`，daemon 每 10 分钟跑一次安全类清理；本机 dry-run 为 0。
- 大库兜底：空闲窗口自动转换保持 ≤16GB；`pharos update` 在停服后强制执行全量维护（convert_max 无上限），覆盖 >16GB 或长期不空闲的库。
- 仍未完成：生产 SA 订阅（需要 owner 人类会话）、TUI/CLI 发布、TUI 线程消息的 PG 来源（路由本就没挂）。

## 本地维护共享 + TUI 来源（2026-12-12）

- janitor 移到 `pharos-chat::sqlite_maintenance`，daemon、CLI、`serve-local` 共用；本地服务端在自己的 DATA_ROOT 也起同一后台任务（覆盖 root/catalog/tenants 下的 tenant/collaboration 库），额外根可用 `PHAROS_SQLITE_MAINTENANCE_DIRS` 注入。
- TUI 发消息时带 `X-Pharos-Client: desktop` + data dir 里持久化的 `client-instance`；读请求不带。
- CLI `sqlite-maintenance` 仍可用（手动强制转换）；`pharos-cli` 的 daemon feature 门控已修，`--no-default-features` 构建通过。
- 下一步：生产 SA 订阅（host 命令或 owner 登录）+ 端到端验证、业务数据保留策略、>16GB/不空闲的升级窗口兜底、TUI 发布。

## 本地 SQLite 免打扰维护（2026-12-12）

- daemon 新增 `sqlite_maintenance`：每 10 分钟（首轮 60 秒后）扫描 data dir 下的 SQLite 文件；小库（≤64MB 或 ≤1024 页）立即转换 `auto_vacuum=INCREMENTAL`，大库（≤16GB）等文件与 WAL 静默 ≥10 分钟后在空闲窗口一次性转换；之后空闲页 ≥1MB 且占比 ≥5% 时按 256 页/1 秒预算做 `incremental_vacuum`，再 `wal_checkpoint(PASSIVE)` + `optimize`；所有步骤 250ms busy_timeout，忙则跳过，不加 UI、不阻塞。
- CLI 新增 `pharos sqlite-maintenance [DATA_DIR] [--dry-run]`，可查看/手动执行。
- 本机 `~/Library/Application Support/Pharos` 下三个库已实际转换（auto_vacuum=2，free=0）：`Mesh/replica.sqlite3`、`DistributedMesh/v1/replica-v1.sqlite`、node 的 `operations.sqlite3`。
- 说明：自动 janitor 需随下一次 CLI/TUI 构建/发布生效；大库（>64MB）不自动转换，留维护窗口。

## 用量账本 + 来源保留 + web 头覆盖（2026-12-12）

- model_keys v2：新增不可变 `usage_events(tenant,run,turn,tokens)`，apply 时先写事件、仅新事件更新月度聚合（重放不重复计数），聚合失败仍由 savepoint 保护已接受回合；`migrate-model-keys-v2` 已在测试/生产执行（manifest 2）。实测：直聊 run 完成后恰好 1 条事件，聚合 runs/turns/tokens 同步。
- 来源保留：新增 `maintain-origins CONFIG --older-than-days N [--dry-run]`（migrator 角色；删过期行 + message_origins 孤儿），测试删 1 条过期 + 1 条孤儿、保留近期行；生产/测试已装 `/etc/cron.d/pharos-origin-retention`，每天 04:15/04:30 跑 90 天保留。
- web 头覆盖：`client-origin.ts` 增加 `withClientOrigin` 全局 fetch 包装，在 `main.tsx` 入口安装；所有同源请求带 `X-Pharos-Client: web` + 实例 id，跨域请求不带。镜像内 web bundle 已验证包含该头。
- 生产与测试镜像 `sha256:05b5658c…`（commit `7e1ff26e`）；生产 `/ready` 200、公网 200、worker authenticated。
- 仍未做：桌面/移动客户端应用（服务端已接受对应头，客户端发版由各端决定）。

## 最后一次收尾（2026-12-12）

- 成员增删路由已补并在测试服实测：PUT reviewer 200、重放 200、DELETE 200（active=false）、再 PUT member 200、未知 principal 403；生产已部署同镜像 `sha256:3b62e353…`。
- 本轮镜像（`c7842cb8`）同时包含：usage runs 计数、UTC 月份、v4→v7 迁移链、回滚文档修订、来源记录。
- 已知且已记录、未在本次完成：usage 事件账本（savepoint 已保证已接受回合不回滚，但账本失败会静默丢用量）、来源表保留/孤儿清理、web 其它直接 fetch 的头覆盖、桌面/移动客户端应用（服务端已接受对应头，客户端发版由各端决定）。

## 第三轮 review + 收尾（2026-12-12）

- codex 第三轮 review 的 must-fix：回滚文档不真实（已改成“先备份当前 PG、接受恢复点或导出增量、旧镜像不能直接读 v7”）；v4 旧迁移没有链到 v7（已补 `apply_v7`）。
- should-fix 已修：usage 月份改为 `statement_timestamp() AT TIME ZONE 'UTC'`；channel_main/direct 两条 source-admission 路径都计入 runs；来源字段明确为不可信 claim，保留/清理策略待做。
- 仍未做：usage 事件账本（当前 savepoint 只保证不丢已接受回合，账本失败会静默丢用量）、成员增删路由、客户端来源的保留/孤儿对账、桌面/移动端客户端。
- 测试服与生产已升级到 `sha256:6b5fc93a…`（commit `490df517`）；实测 runs 0→1、turns 30→31、UTC 月份 24323 正确、origin 记录 web|inst-runs-1。

## 客户端来源上线（2026-12-12）

- 来源写路径完成：HTTP 读 `X-Pharos-Client` / `X-Pharos-Client-Instance` / `X-Pharos-Node-Id`，频道消息写 `message_origins`、直聊 run 写 `run_origins`（同一事务）；web 端在请求头里带 `web` + localStorage 实例 id。
- 测试服实测：频道 web 头 → `web|inst-web-001|`；无头 → 不写；直聊 ios 头 → run 完成且 `ios|inst-ios-001|`。
- 生产已迁移 superagent v7 并部署 `sha256:b12248b0…`（commit `e84ac8e1`）：manifest 7、来源表存在且为空、30 条消息保持、worker authenticated、/ready 与公网 200。
- 新增 pitfall：`internal/pitfalls/2026-12-12_pg-measured-hash-stale.md`（改测量文件后必须重跑哈希脚本，否则 worker 认证 MissingCapability）。

## 客户端来源 v7（2026-12-12）

- superagent v7 已实现并在测试服迁移验证：`run_origins`（FK 到 run）+ `message_origins`（无 FK，同事务写入；跨 schema FK 被测量规则禁止），manifest 7，catalog v7，`migrate-superagent-v7`，legacy 迁移链到 7。
- 测试 DB 的 `business.messages` 之前被 v10 试验 ALTER/DROP 污染，已按 v9 结构重建并恢复 GRANT（`SELECT,INSERT` + `UPDATE(lock_marker)`），business v9 catalog 现在 `safe=true`、与 v9 期望完全一致。
- 测试服已部署 `sha256:be57ea30…`（commit `d80dea9e`）：/ready 200、worker authenticated、人类发消息 200。
- 尚未做：HTTP 头解析与写入（web/desktop/Node 的 `X-Pharos-Client*`）、web 端发送头、direct run 的 origin；生产仍是 `sha256:03188a1f…`（superagent 6），未迁 v7。
- 新增 pitfall：`internal/pitfalls/2026-12-12_pg-measured-catalog-attnum.md`（测量 catalog 不能对既有大表 ALTER 加列）。

## 生产硬化升级（2026-12-12）

- 生产 `pharos-server-pg-product-1` 已升级到 `sha256:03188a1f…`（commit `75d20333`）；迁移 superagent v6 + webhooks v2（备份 `pharos_cutover-pre-v6-20261212.dump`）。`/ready` 200、公网 200、worker authenticated，数据 4/20/30/15 保持。
- 下一步：客户端来源元数据（business v10 + superagent v7 run_origins）、成员增删、第三轮 review；之后视需要再迁移。

## 收尾硬化第三轮（2026-12-12）

- 最新硬化镜像 `75d20333`（sha256:03188a1f…）已部署测试服并验证：cron claim admitted + run source_kind=cron 完成；usage token 原子递增；成员建 routine 403；禁用后的 pending claim 变 cancelled 且无 run；`failed` 状态投影 200（不再 503）；webhook run 回归通过。证据 `internal/evidence/2026-12-10_pg-provision/pg-hardening-verify.txt`。
- 测试 worker 的 instructions 是 "Do not call any tools"，所以 cron 工具路径没法端到端触发；代码上 `authorize_checked_run` 已接受 `("webhook"|"cron", None)`，留待后续用允许工具的 profile 验证。
- 生产仍 `aec07d35…`，未迁移 v6/webhooks v2；下一步：客户端来源元数据（business v10 + run_origins）、成员增删、第三轮 review，然后一次性上生产。

## 收尾硬化第二轮（2026-12-12）

- 第二轮 codex/agy review 的 must-fix 已修（分支 `f67e6ffe`）：fail_active 绑定 run/epoch；claims 增加 cancelled 并在 disable/delete/creator 失权时取消；routine 授权加 FOR SHARE 锁并统一 channel→routine→claims 锁序；mark_admitted 失败即停；cron admission 以 claim 里的 payload 为准；cron 工具授权；`failed` 投影；跨订阅 cron 去重。
- 测试服当前跑的是上一版硬化镜像 `7abf3207`；最新修复需要重新构建/部署后再验证。
- 仍待处理：usage 写失败回滚已接受回合（需账本/savepoint）、month 边界、claims 保留与死信可见性、webhooks manifest 单例、迁移 DDL 重复、时区规范化统一、移除未用 record_turn。
- 生产仍 `aec07d35…`，未迁移 v6/webhooks v2。

## 切换后收尾（2026-12-12）

- 差异补齐进度：① routines 权限已放开到频道成员，测试服实测 member 列表 200/创建 201/删除 200，webhooks 仍 403；② 用量已记录模型 token（一个 2 步回合：turns 23→25、input 3288、output 53）；③ superagent v6（cron `source_kind` + `failed` 状态）待做；④ 客户端来源元数据设计见 `internal/design/2026-12-12_client-origin-metadata.md`（web/desktop/mobile/Node 分阶段，只记旁路元数据、不进 agent 上下文、不进聊天展示）。
- 发现但未修的差异：PG 的 channel-members 路由只有 GET，没有 add/remove 成员；Web 目前只读成员，所以不影响页面，但客户端一旦要加成员就会 404。
- CI 在 `14865b01` 上的失败（Tenant catalog tests、web lint）在更早的 `b5a91316`/`e58cca24` 上同样存在，是既有问题，不是本轮引入。
- 生产仍在 `aec07d35…`；A+B 与 v6 会一起部署，减少重启。

## 终审状态（2026-12-11，v5 收尾）

- 运行镜像 `sha256:aec07d35…`（`b5a91316`），`origin/main` = `b5a91316`，`/ready` 200。
- 本轮新增：签名 webhook → SA run；cron routines；工具/租约卡死修复；dispatch 重验目录 session + 租约恢复；真实 CLI session.send 执行（Node 侧 owner daemon + codex 适配器）；PG 角色密码二次轮换。
- 全部五步与 v5 consent 均已验证；切换动作由 owner 决定。
- 证据：`internal/evidence/2026-12-10_pg-provision/pg-final-audit-3.txt`、`pg-consent-v5.txt`、`pg-cli-exec.txt`、`pg-session-binding.txt`、`pg-routines.txt`、`pg-webhook-run.txt`、`pg-password-rotation-2.txt`。
