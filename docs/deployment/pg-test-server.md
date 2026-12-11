---
summary: 测试服上的 PostgreSQL 18.7 只监听回环、独立于产品 compose；用 `pharos-server-host init-pg` 初始化 store，PG Host 已挂身份/频道/agent/projects/directory/Super Agent 订阅签发，产品目前仍由 SQLite 提供服务。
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

## 并行 PG Host（M1，已上线）

- 容器 `pharos-server-pg-host-1`，镜像 `ghcr.io/baixianger/pharos-server@sha256:22bbebd438cc214c01bd1ad7b6979ed7414524d08d51571dd1af39762b34d174`，以 uid `10001` 只读运行，只监听 `127.0.0.1:18792`。
- 提供 `/health`、`/ready`、`/auth`、`/api/v1/me`、`/api/v1/tenants`；不服务 SPA，不接管产品流量。
- 首个 owner 由 `bootstrap-pg` 建立在已初始化的 PG 上：合成账号 `pgtest-owner@pharos.local`，密码在 `/srv/pharos/pg/config/owner-password`（0400 属 10001）。
- 启动方式（与现网 stack 相同的 frozen compose + operations overrides）：

```sh
sudo docker compose --env-file /dev/null \
  -f /opt/pharos/releases/review-fixes-5fee2610/source/Deploy/pharos-server/compose.yaml \
  -f /opt/pharos/operations/production/compose.all-images-locked.yaml \
  -f /opt/pharos/operations/production/compose.backend-fixes-worker.yaml \
  -f /opt/pharos/operations/production/compose.server-20261210-recipients.yaml \
  -f /opt/pharos/operations/production/compose.pg-host.yaml \
  up -d --no-build --pull never pg-host
```

`compose.pg-host.yaml` 的仓库版本在 `Deploy/pharos-server/compose.pg-host.yaml`；测试服上的实际文件是带 digest pin 的 operations override。

- 实测（2026-12-10）：`/health`、`/ready` 均 200；用 owner 密码登录 200（`__Secure-better-auth.session_token`）；`/api/v1/me` 返回 PG 身份；`/api/v1/tenants` 返回 `tenant-e8a10f8e…`；无 cookie 401。证据 `internal/evidence/2026-12-10_pg-provision/pg-host-verify-vps.json`、`pg-host-vps-container.txt`。
- 回滚：`sudo docker compose ... stop pg-host` 后 `rm -f`；PG 数据与产品 stack 不受影响。

## 人机请求（M3 第一步）

- `pharos_human_thread`（generic human）此前被 `cfg!(test)` 关闭。已在真实 PostgreSQL 18.7 上测量其物理 catalog，结果与仓库内的 `generic_human_catalog_v1.json` **逐字节语义相等**，门禁改为按源码哈希校验。
- `init-pg` 现在一并创建该 schema；已有库用 `pharos-server-host init-pg-component PRIVATE_CONFIG generic-human` 补建（仍拒绝已存在的 namespace）。
- PG Host 挂载 `POST/GET /api/v1/tenants/{t}/channels/{c}/threads/{th}/human-requests` 与 `/channels/{c}/human-requests[/{id}/decisions]`。
- 实测（2026-12-10，测试服）：创建 200、列表 200、决策 200（revision 1，answer.optionId）。证据 `internal/evidence/2026-12-10_pg-provision/pg-human-vps.json`。

## Agent 注册（M3 第二步）

- `pharos_agent_registry` 的物理 catalog 也已在真实 PG18.7 上测量并与仓库参考逐项相等，门禁改为源码哈希。
- `init-pg` 一并创建；已有库用 `init-pg-component PRIVATE_CONFIG generic-agent` 补建。
- PG Host 挂载：`GET/POST /api/v1/tenants/{t}/agents`、`POST /api/v1/tenants/{t}/agents/{id}/revoke`（写请求需 Origin；创建返回一次性 `pha1_` token，之后不再返回）。
- 实测（2026-12-10，测试服）：创建 201（token 前缀 `pha1_`）、列表 200、撤销 200，列表回读 `revoked:true`；错误 Origin 403。证据 `internal/evidence/2026-12-10_pg-provision/pg-agents-vps.json`。
- 边界：agent 现在能**被登记和撤销**，但还不能以 agent 身份发消息——PG 业务层仍只接受人类 actor，`channel_members` 也按 identity membership 约束。

## Agent 发言（M3 第三步）

- 频道消息的 `Authorization: Bearer pha1_…` 分支按 Agent 凭证处理，绝不当作人类会话；人类 cookie 路径不变。
- 一个事务内重验：凭证 digest、`channel.post` capability、该 agent 在当前频道的 active membership、tenant lifecycle `ready`；写入的 `author_kind='agent'`，`author_principal/author_membership` 记所有者，`author_actor_id` 记 agent。
- 所有者用 `PUT/DELETE /api/v1/tenants/{t}/channels/{c}/agents/{agent}`（body `{"role":"member"}`）把 agent 加入/移出频道。
- 实测（2026-12-10，测试服）：注册 201 → 入频道 200 → agent 带 bearer 发言 200（读回 `author.kind=agent`）→ 移出后 403 → 撤销后 403。证据 `internal/evidence/2026-12-10_pg-provision/pg-agent-post-vps.json`。

## 身份迁移（M4 第一步）

- `pharos-server-host migrate-sqlite-identity PRIVATE_CONFIG SQLITE_IDENTITY --old-writers-stopped`：把 SQLite 身份库 v2 的 `user / account / organization / member / team / teamMember` 逐行复制进**空的** PG identity store，保留 id 与密码哈希；目标已有任何用户则拒绝。
- **不迁移** `session` 与 `deviceCode`：切换后所有客户端需重新登录/重新配设备。
- 实测（2026-12-10，本机 PG18.7）：复制 1/1/1/1/1/1 行；用迁移后的账号在 PG Host 登录 200，`/api/v1/me` 返回同一 user id 与显示名；`/api/v1/tenants` 为空（控制映射与租户 lifecycle 尚未迁移，是 M4 下一步）。证据 `internal/evidence/2026-12-10_pg-provision/pg-identity-migration-verify.json`。

## 租户映射迁移（M4 第二步）

- `migrate-sqlite-tenant PRIVATE_CONFIG SQLITE_ROOT --old-writers-stopped`：从 `mapping.sqlite` 取唯一 ready 映射的组织，从 `identity.sqlite` 取 owner/admin，用 `reserve_org` 幂等预留 PG 租户，再在单个事务里写入 `tenant_lifecycle(state='ready')`（要求当前存在 owner/admin 成员），最后以 owner 身份回读 ready 租户。
- **不保留原 tenant id**：PG 侧会分配新的 `tenant-…`；后续业务数据迁移按新 id 重写。客户端从 `/api/v1/tenants` 重新获取即可。
- 实测（2026-12-10，本机 PG18.7）：迁移账号登录 200，`/api/v1/tenants` 返回 `tenant-79ee0435…`。证据 `internal/evidence/2026-12-10_pg-provision/pg-tenant-migration-verify.json`。

## 业务数据迁移（M4 第三步）

- `migrate-sqlite-collaboration PRIVATE_CONFIG SQLITE_ROOT --old-writers-stopped`：把一个租户的 SQLite collaboration 复制进**空**的 ready PG 租户——channels、channel memberships（经 `hosted_actors`/`hosted_roles` 解析出 principal/membership/role）、threads、messages（作者身份、回复链、按频道递增的 commit_cursor）。源库只读打开，先重验 identity/catalog；目标已有频道即拒绝。
- 任务随后一并迁移：`hosted_tasks → pharos_business.tasks`（state 白名单、review_policy、按频道 created_cursor）。outbox/receipts/grants/attempts/reviews 仍未迁移。
- 本机演练（2026-12-10，PG18.7）：先在合成 SQLite Host 建 1 频道 + 1 线程 + 3 条消息，迁移后计数 1/1/1/3；PG Host 读回频道、线程、频道消息与线程消息全部 200，作者 id 正确。后续在新库 `pharos8` 上完整链演练：identity → tenant → collaboration（含 1 个任务），PG Host 读回任务列表与单任务均 200。证据 `internal/evidence/2026-12-10_pg-provision/pg-collab-migration-verify.json`。

## 测试服切换演练（2026-12-10，真实数据）

在测试服上新建空库 `pharos_switch`，用已发布镜像的离线迁移命令，从**只读副本**（`/srv/pharos/switch-src`，演练后已删除）迁移真实数据：

| 步骤 | 结果 |
| --- | --- |
| `init-pg` | 七套 store 初始化通过 |
| `migrate-sqlite-identity` | user 1 / account 1 / organization 1 / member 1 / team 1 / teamMember 1 |
| `migrate-sqlite-tenant` | `tenant-e191fee3…`，lifecycle ready |
| `migrate-sqlite-collaboration` | channels 4 / members 4 / threads 20 / messages 30 / tasks 15 |

与 SQLite 底数逐项一致（channels/threads/messages/tasks）；差异只有两处且都是设计内的：
- `channel_memberships` 6 → `channel_members` 4：两个 agent 成员与人类 owner 共享同一 principal/membership，在 PG 主键上去重；agent 不迁移（token 是哈希，需切换后重新登记）。
- `agents` 0：同上；但有 9 条 agent 作者的消息按 `author_kind='agent'` 保留。

任务状态分布 `ready 3 / completed 6 / cancelled 3 / cancel_requested 1 / failed 1 / uncertain 1` 全部合法。证据 `internal/evidence/2026-12-10_pg-provision/pg-switch-rehearsal-20261210.json`。现网全程只读副本、无写入。

## Super Agent 订阅签发（M3 第四步）

- `serve-pg` 现在接受与 `serve` 相同的可选第五个参数 `WORKER_CONFIG_FILE`：bindings 经 `worker::pg_install_profiles` 成为 Host 唯一可用的模型 profile，并挂载 `PUT/DELETE /api/v1/tenants/{t}/channels/{c}/superagent/subscriptions/{id}/{version}`（`pg_superagent_owner`）。
- 没有 worker 配置时该表面不挂载（API 404），启动日志为 `superagent owner disabled: worker configuration missing`；有配置时为 `superagent owner profiles enabled`。
- profile id 是对 `[tenant,channel,principal,memberInstance,agent,modelRef]` 的紧凑 JSON 取 SHA-256；请求体的 `modelRef` 必须是 `opencode-go`（代码固定），`budgetMs` 必须等于 binding 的 `budgetMs`，`agent`/`agentPrincipal`/`agentMembership`/`bindingRevision` 必须与该 agent 的凭证和 binding 一致。
- `provision-sa-agent` 的 `MODEL` 参数会原样写进 binding 的 `model_ref`；用 `test-model` 建出的身份无法签发订阅，必须用 `opencode-go`。
- 测试服配置 `/srv/pharos/pg/config/worker.json`（0400、uid 10001）绑定 agent `a4ac49c9-87b4-467d-b5c7-1689a8318946`，profile `af5159e5…`；compose override 额外挂载 `/run/pharos/worker.json` 并把它作为第五个参数。
- 实测（2026-12-10，测试服）：登录 200；PUT 204；重复 PUT 409 `conflict`；未知 profile 403；缺 Origin 403；带 `Bearer pha1_` 401；DELETE 204，重复 DELETE 204（幂等）。DB 行 `state=revoked`，`maxSteps=3`、`maxTools=1`、`budgetMs=60000`、`configRevision=1`。证据 `internal/evidence/2026-12-10_pg-provision/pg-superagent-owner-vps.json`、`pg-superagent-subscription-db.txt`。
- 边界：只签发/撤销订阅。SA 的 run/inbox/direct/note/settings 表面与 PG worker 循环仍未挂载。

## 租户 model keys（M3 第十步）

- 新组件 `pharos_model_keys`：`manifest`、`keys`、`usage`、`plans` 四张表；`init-pg` 与 `init-pg-component … model-keys` 可创建，`/ready` 也检查它的 manifest。
- 路由：`GET/POST /api/v1/tenants/{t}/model-keys`、`DELETE …/model-keys/{id}`、`GET …/model-usage`、`GET /api/v1/model-providers`；写请求要单 Origin，创建/列表/撤销要求 owner/admin。
- 密钥用 AES-256-GCM 加密，AAD 带后端域标签（PG 与 SQLite 的密文不可互换）；撤销时把 ciphertext 覆盖为空，不留隐藏密文；每租户最多 10 个 active key。
- 实测（2026-12-10，测试服）：创建 201、列表 200、usage 200（free/2026-12）、providers 200、缺 Origin 403、非法 provider 400、agent bearer 401；DB 里 nonce 12 字节、ciphertext 38 字节且不等于明文；撤销 204 后 ciphertext 长度 0、revoked=true。证据 `pg-model-keys-vps.json`、`pg-model-keys-delete.json`。
- 边界：worker 目前仍用 host 级文件密钥 `/run/sa/opencode-key`，还没有按租户 key 取密钥；tenant-key 的 worker 路径是后续步骤。

## 频道 memory 工具（M3 第十一步）

- PG profile 可选开启 `remember` / `recall` 两个模型工具（`ModelConfig.memory_tools`），落在 v4 的 `memory` 表；SQLite 路径的工具契约不变。
- `remember` 按 `(tenant,channel,key)` upsert，`updated_by` 记 agent；`recall` 读同频道的值，缺失返回 null。两者都是固定工具，走 parse → advance 白名单 → execute 的完整链路。
- 实测（2026-12-10，测试服）：第一轮 `remember deploy_color=teal` → run completed、助手 “done”；第二轮 `recall deploy_color` → 助手 “teal”；`memory` 行 `deploy_color|teal|75a56833…`，两个 `model_tools` 均 `terminal`。证据 `pg-memory-live.json`、`pg-memory-tools.txt`。
- 注意：开启 `memory_tools` 会改变 profile digest，必须重新签发订阅；新增工具时 advance 白名单也要同步（见 `internal/pitfalls/2026-12-10_fixed-tool-triple-wiring.md`）。

## Worker 租户密钥（M3 第十二步）

- PG profile 现在接受 `modelSecret.kind=tenantKey`：worker 每个 tick 从 `pharos_model_keys` 解密该租户的 key，把明文只交给本次回合的 `ConfiguredModel`，不进入配置文件或日志。
- profile digest 的 `credentialRef` 记 `{kind:tenantKey,keyId}`：同一 keyId 轮换值不需要重签订阅；换到新 keyId 才需要改 worker 配置并重签。
- 实测（2026-12-10，测试服）：用 host 级 key 文件创建租户 key `mk_1cd3f302…`（ciphertext 67 字节、active），worker 启动后 `idle`（说明解密成功），订阅重签到 `sa-worker` v4，direct run `e07d32aa…` completed。证据 `pg-worker-tenant-key.txt`。
- 用量：worker 每完成一个模型回合就给当前租户当月 `turns` +1（runs/tokens 在 provider 未上报前保持 0）；实测 `turns` 0 → 1。证据 `pg-model-usage.txt`。

## Node 注册入口（M3 第十三步）

- 真实 enrollment（2026-12-10）：绕过 CLI 的 origin 限制，用原生 HTTP + Ed25519 完成——owner 登录 → challenge → 构造 `EnrollmentProof`（canonical bytes 按协议）→ 签名 → `POST /nodes/enrollments` 200，得到 `ed25519:119d6d46…` 与一次性 `phn1_` token；device/node 身份保存在 `/srv/pharos/pg/node-test/`（0600）。
- 目录发布：`PUT /nodes/me/presence` 200（presence=recent）；`PUT /nodes/me/sessions/pg-test-session` 200，owner 的 `/nodes` 与 `/sessions` 都能看到该节点和 session（含频道 e5a1d384…）。
- projectRef session（2026-12-10）：`directory_pg` 的硬门禁改为与项目 CRUD 相同的 `measured_pg::projects()`；创建项目 201、发布带 projectRef 的 session 200、owner 列表可见 projectRef、项目 attach 200（两个 location）。证据 `pg-project-session.txt`。
- 一个 ACL 坑：原先发布/attach 用 `SELECT … FOR SHARE` 检查项目，而 app 角色只有 projects 表的 SELECT/INSERT、没有 UPDATE，`FOR SHARE` 直接 `permission denied`，映射成 503；改成普通 SELECT 后正常。
- 生命周期（2026-12-10）：`GET /nodes/me` 200、`/nodes/me/peers` 200；owner `DELETE /nodes/{id}` 200 后旧 token 的 presence 401、`/nodes` 变为空；用同一 Ed25519 身份重新 enrollment 200，presence/session 发布恢复，之前发布的 session 重新可见（fresh presence）。证据 `pg-node-lifecycle.txt`。
- 会话恢复：`GET /nodes/me/sessions` 用节点自身 token 返回它发布过的 session（含 projectRef 与频道）；无 token 401。心跳后同一列表的 presence 变为 `recent`，可作为重连后的恢复原语。证据 `pg-node-session-recovery.txt`。
- Node 命令流第 1 片（2026-12-10）：`GET /api/v1/tenants/{t}/nodes/me/stream` 已挂载 WebSocket。握手校验 Bearer `phn1_`、tenant 与精确 Origin；客户端 Hello（protocolVersion=2、nodeId 匹配）后返回 `welcome{heartbeatIntervalMs:30000}`，服务端每 30s 发 `ping`，断线记录 connected/disconnected。坏 token 在握手阶段 401。证据 `pg-node-stream-slice1.txt`。
- 在线 hub（2026-12-10）：每个认证连接在进程内注册；owner `GET /nodes/online` 返回在线 node id。实测连接前空、连接后包含 `ed25519:119d6d46…`、断开后恢复空。证据 `pg-node-stream-online.txt`。
- 服务器 → 节点帧投递（2026-12-10）：hub 为每个连接保留 sender；owner `POST /nodes/{node}/stream/ping` 返回 `{"sent":1}`，节点实际收到 `{"type":"ping","ts":…}`；断开后 `{"sent":0}`。证据 `pg-node-stream-ping.txt`。
- Worker grant（2026-12-11）：`PUT /api/v1/tenants/{t}/channels/{c}/worker-grants/{grant}` 由频道 owner 签发，必须绑定活跃节点凭证与已发布的目录 session（可带 projectRef）。实测：创建 200、同 revision 幂等 200、同 revision 换 session 409、revision 2 200、未知 session 400、agent bearer 401、缺 Origin 403；DB 行 `g1` revision 2。证据 `pg-worker-grants.txt`。
- Worker 闭环（2026-12-11）：owner `POST /tasks/{thread}/dispatch` 200（operation `f9372b8d…`），节点 `POST /nodes/me/commands/claim` 200 拿到 command（leaseEpoch 1），再 claim 为 null；`receipt started/completed` 均 200 且 completed 重放幂等；最终 task `completed` revision 4、attempt `completed` with result。证据 `pg-worker-dispatch-loop.txt`。
- WS dispatch（2026-12-11）：WS Hello 后服务端 claim 并把同一 command 作为 `Dispatch` 帧发出；节点回 `CommandRequest{action:'receipt'}`，started/completed 都收到 `CommandResult{ok:true}`，最终 task `completed` revision 4、attempt `completed`。证据 `pg-ws-dispatch-loop.txt`。
- 真实 CLI（2026-12-11）：`pharos node connect` 经隧道连上 PG stream（服务端 Welcome→CLI Hello），并 claim 了队列中的 command（attempt `leased` epoch 1）；但 CLI 没有发 started/completed receipt，说明 `session.send` 执行还需要 Node 侧 session mapping/grant/journal。握手顺序坑：服务端必须先发 Welcome（见 `internal/pitfalls/2026-12-11_node-stream-welcome-order.md`）。证据 `pg-cli-handshake-claim.txt`。
- 租约恢复（2026-12-11）：CLI 遗弃的 attempt 在租约过期后被重新 claim（`leaseEpoch` 1→2）；从 `leased` 直接发 `failed` 会 409，必须先 `started` 再 `failed`；最终 task `failed` revision 4、attempt `failed` epoch 2。证据 `pg-worker-lease-recovery.txt`。
- connections schema（2026-12-11）：`init-pg-component connections` 已建 `pharos_connections`（manifest v1 + connections 表，provider 限 github/linear，nonce/ciphertext 约束）；app 角色有 SELECT/INSERT 和 `revoked_at,nonce,ciphertext` 的列级 UPDATE。加密 store、list/revoke 路由与 provider 校验的 create 还未实现。证据 `pg-connections-schema.txt`。
- 改动后回归（2026-12-11）：grant 续到 revision 4，dispatch/claim/started/completed 全部 200，task `completed` revision 4；connections schema 的加入没有破坏 worker 闭环。证据 `pg-post-connections-loop.txt`。
- connections store（2026-12-11）：AES-256-GCM（host secret 派生 key；AAD 只绑 tenant/id/provider）已能读回 active 行；`GET /connections` 200、`DELETE` 200、列表显示 revoked。证据 `pg-connections-store.txt`。AAD 坑见 `internal/pitfalls/2026-12-11_jsonb-identity-aad.md`。
- connections create（2026-12-11）：已移植 GitHub/Linear token 校验；坏 token 502 `providerVerificationFailed`、缺字段 400、缺 Origin 403、未知 provider 502，均不落库。正向 201 需要真实 token，尚未实测。证据 `pg-connections-create.txt`。
- webhooks schema（2026-12-11）：`init-pg-component webhooks` 已建 `pharos_webhooks`（manifest + channel_webhooks/usage/audit/events/routines）；app 角色有 SELECT/INSERT、撤销/状态/调度的列级 UPDATE、routines DELETE 与 audit 序列 USAGE。证据 `pg-webhooks-schema.txt`。序列名坑：`seq BIGSERIAL` 生成的是 `webhook_audit_seq_seq`。
- webhooks CRUD（2026-12-11）：`POST /channels/{c}/webhooks` 201 返回一次性 `phw1_` secret（封存后只留密文，DB 85 字节）；`GET` 200 不回传 secret；坏 authMode 400；`DELETE` 200 后 enabled=false、revokedAt 有值。证据 `pg-webhooks-crud.txt`。
- webhook 接收（2026-12-11）：`POST /webhooks/generic/{hook}` 校验 HMAC（t/v1、5 分钟窗口）或 header secret，按 hook 限制 body/分钟/日额度；签名正确 202 并写 events+audit，坏签名 401、超大 413、超频 429、撤销后 404。**边界**：还没有从事件创建 SA run，也没有投递 worker 与 routines。证据 `pg-webhooks-receive.txt`。
- 边界：CLI 的 `node connect` 首次 enrollment 仍受 base==origin 与交互式 TTY 限制，但 HTTP 路径已验证。证据 `pg-node-enrollment-live.txt`。


- `pg_nodes_router` 已挂到 PG Host：`POST /api/v1/tenants/{t}/nodes/challenges`、`/nodes/enrollments`、`GET /nodes/me`、`/nodes/me/peers`、`DELETE /nodes/{id}`，与目录的 `GET /nodes`、presence/session 路由共用同一 checked authority 与 Origin。
- 实测（2026-12-10）：owner 会话创建 challenge 200；缺 Origin 403；agent bearer 401；伪造 enrollment 400；`GET /nodes` 200 空列表。证据 `pg-node-enrollment.json`。
- 边界：还没有用真实 Node CLI 完成签名 enrollment（需要 owner 登录态与 Ed25519 proof），也没有 Node 命令流/任务投递；这些是 Node 投递的后续步骤。

## PG worker 循环（M3 第九步）

- `serve-pg` 为每个 worker binding 启动一个循环：先解析 `agentSecret` 与 `modelSecret`，两者都可用才打开 `PgSuperAgentService` 并调用 `pg_run_ready_once`；任一缺失只记录一次状态、不取 run，避免把频道锁在 `active_run`。任务进入 Host 生命周期，随 `worker_cancelled` 退出并被 drain。
- 测试服 worker 绑定 agent `75a56833…`（token 文件 `/run/sa/agent-token`），订阅切到 `sa-worker`；`sa-direct` / `sa-owner-http` 已撤销。
- 实测（2026-12-10）：上线后日志 `pg worker loop started…`；下一轮 `pg worker: authenticated…`（token 文件有效）；随后 `model credential unavailable`。轮询多个周期后 run `f40a00c3…` 从 `ready` 被过期清理为 `expired`（`steps=0`、`active_run=none`、`model_turns=0`）。证据 `pg-worker-loop-failclosed.txt`、`pg-worker-auth-expiry.txt`。
- 过期清理：循环在每次 tick 用 agent proof 调 `expire_ready`，清掉超过 deadline 的 `ready` run；没有模型密钥时它仍会工作，避免陈旧 run 永久可认领。
- 恢复：`GET /api/v1/tenants/{t}/channels/{c}/superagent/requests/{requestKey}` 从 `source_intent` 找回第一次提交的 run。实测：发送 202 → request/run 均 `accepted`；70 秒后 run 与 request 均 `failed`；未知 key 404；agent bearer 401。证据 `pg-superagent-recovery-vps.json`。
- 注意：没有模型凭据时，direct send 的 run 会在 `budgetMs`（测试绑定 60 秒）后被过期清理，UI 显示 failed；这是当前 fail-closed 的预期表现。拿到 key 之后不再走这条路径。
- 真实模型回合（2026-12-10）：host 级 opencode-go key 以 0400 文件 `/srv/pharos/pg/sa/opencode-key` 挂载，`worker.json` 的 model 为 `glm-5.3-flash`、modelSecret 为该文件；重新签发 `sa-worker` v2（profile id 不变、digest 更新）。发送 direct 后 run `accepted → running → completed`（约 9 秒），`steps=1`、`model_turns=1`，assistant 文本落库并经 `/messages` 返回（只返回可见答案，不含 rig envelope）。证据 `pg-worker-live.json`、`pg-worker-live-logs.txt`、`pg-worker-live-plain.txt`。
- 边界：模型凭据就绪前不会消费任何 run；产品 worker 的 `tenantKey`（`mk_…`）仍被 PG profile 路径拒绝，需要 host 级 env/file 密钥或 PG model keys。

## Super Agent token 私有交付（worker 前置）

- `provision-sa-agent … --token-file PATH` 在事务提交后把一次性 token 写进**新建的**私有文件：绝对路径、`create_new`、`O_NOFOLLOW`、0600、属主为进程 euid；配置读取或 provisioning 失败会删除空文件。输出只含 `agent`、token 前缀/长度和文件路径。
- 测试服：`/srv/pharos/pg/sa/agent-token`（0600、uid 10001、69 字节、`pha1_` 前缀），其 SHA-256 与 `pharos_agents.credentials.digest` 一致；agent 为 `75a56833…`。
- `/srv/pharos/pg/config/worker.json` 已指向该 agent，`agentSecret` 改为 file `/run/sa/agent-token`，compose override 挂了只读卷；`/ready` 仍 200。
- 边界：worker 循环还没启动；active 订阅仍是旧 agent `a4ac49c9…` 的 `sa-direct`，新 profile 要等新订阅签发后才会被使用。
- 证据 `internal/evidence/2026-12-10_pg-provision/pg-superagent-token-delivery.txt`。

## Super Agent 清单（M3 第八步）

- `GET /api/v1/tenants/{t}/superagents` 与 `GET /api/v1/tenants/{t}/channels/{c}/superagent` 由 active 订阅 + 当前频道成员关系生成 Web 的 `ServerSuperAgent` 形状。
- `availability` 固定 `unknown`、`schedulerHealth.progress` 也 `unknown`：PG 还没有 worker 循环上报健康；这不是假装 ready。
- 实测（2026-12-10，测试服）：清单 200 返回 `sa-direct` 的 channel/agent；单频道 200；未知频道 `{"superagent":null}`；无 cookie / agent bearer 401。证据 `internal/evidence/2026-12-10_pg-provision/pg-superagent-list-vps.json`。

## Coordinator human 组件（M3 第七步）

- `pharos_human`（coordinator-origin 人机请求的 store）此前被 `human_component_measured() == false` 永久关闭；现在改为按源码哈希校验（`human_schema.sql` / `human_catalog.rs` / `human_catalog_v1.json`，并同步 `control/initializer.rs` 的 `initializer()` 哈希）。
- `init-pg` 现在一并创建它；已有库用 `init-pg-component PRIVATE_CONFIG human` 补建（仍拒绝已存在的 namespace）。
- 实测（2026-12-10，测试服真实 PG18.7）：`init-pg-component … human` 成功（manifest 1、5 张表、app 角色 `pharos_pg_app`），重复执行被拒绝；`GET /api/v1/tenants/{t}/channels/{c}/superagent-human-requests` 用 owner 会话返回 200 `{"requests":[]}`，无 cookie / agent bearer 均 401。
- 端到端实测（2026-12-10，镜像 `212edb0f…`）：direct run 的模型调用 `request_human_input`，run `accepted → running → waiting → running → completed`；列表看到 `sourceKind=coordinator` 的请求（revision 1），`view` 200、`decisions` 200；DB 里 request `decided/revision 2`、decision 1 条、outbox `request_created` + `decision_recorded`；助手回复 “Yes — the PG coordinator probe is approved.”。证据 `pg-coordinator-human-live.json`、`pg-coordinator-human-e2e.txt`。
- direct 直接工具也已打通：同一镜像下 `create_thread` 工具 `terminal`、`run_thread` 绑定到新线程、business thread “PG bound thread” open。关键契约：`direct_consent` 必须写 `consentId` 和 `version`（写成 `consentVersion` 会静默 Denied）。
- 早期用 direct run 探针时确实撞过 `authorize_persisted_run()` 的无条件 source 拒绝；已改为 `authorize_checked_run()`，direct/channel_main 的 source admission 与 consent 校验都会执行。
- 证据 `internal/evidence/2026-12-10_pg-provision/pg-coordinator-human-init.txt`、`pg-coordinator-human-vps.json`。

## Super Agent 直接对话（M3 第六步）

- `POST/GET /api/v1/tenants/{t}/channels/{c}/superagent/messages` 与 `GET .../runs/{id}` 已按 v4 的 direct 表工作：一次发送在一个事务里写 `source_consent`、`source_intent`、`run`（`source_kind='direct'`）、`run_source`、`inbox`、`message`。
- `Idempotency-Key` 就是 `source_intent.id`：同 key 同 body 重放返回第一次的 run；同 key 不同 body 返回 409；同 key 不同 consent 也是 409。
- 列表游标是 run 创建时刻的微秒（正整数、排他）；`window=latest` 返回 `previousCursor`，缺省模式返回 `nextCursor`。消息体取 `inbox.body`（用户原文），不要把 `message` 里的 rig envelope 直接展示。
- 实测（2026-12-10，测试服）：发送 202、重放同 run 202、改 body 409、`dispatch_task` consent 400、缺 Origin 403、agent bearer 401、run 状态 `accepted`、坏游标 400、latest/before/default 三种取页均 200。DB 两条 direct run 与 intent/consent/run_source/inbox 一一对应。证据 `internal/evidence/2026-12-10_pg-provision/pg-superagent-direct-vps.json`、`pg-superagent-direct-db.txt`。
- 边界：`source_consent.actions` 的 CHECK 不含 `dispatch_task`，Web 客户端带它会 400（要么前端收窄，要么 v5 迁移）。PG 还没有 worker 循环，run 会停在 `ready`/`accepted`，直到 worker 消费。

## Super Agent 上下文设置（M3 第五步）

- `GET/PATCH /api/v1/tenants/{t}/superagents/settings` 现在按真实 PG 的 `pharos_superagent.user_setting` 工作；值为 1–100，`null` 复位。
- 复位写空值（app 角色没有 DELETE 授权），读取时空值视为未设置。
- 实测（2026-12-10，测试服）：GET null、PATCH 42、读回 42、PATCH null、读回 null；0/101 → 400；缺 Origin → 403；agent bearer → 401。证据 `internal/evidence/2026-12-10_pg-provision/pg-superagent-settings-vps.json`、`pg-superagent-settings-db.txt`。
- 边界：direct 发送、run/inbox 读、note/memory 仍未挂载；设计与表映射见 `internal/design/2026-12-10_pg-sa-surface.md`。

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

## PG Host 的频道表面（M2）

`serve-pg` 现在挂载：

- `GET/POST /api/v1/tenants/{t}/channels`（列表/创建，写需 Origin + Idempotency-Key）
- `GET/POST /api/v1/tenants/{t}/channels/{c}/threads`（列表/创建）
- `GET/POST /api/v1/tenants/{t}/threads/{th}/messages`（Thread 消息）
- `GET/POST /api/v1/tenants/{t}/channels/{c}/messages`（频道主消息，读/发）
- `GET /api/v1/tenants/{t}/channels/{c}/members`（活动成员，带 `memberId` 与 `displayName`）
- `GET/POST /api/v1/tenants/{t}/channels/{c}/tasks` 与 `/tasks/{th}`（任务）

写请求要求单个精确 Origin 与 `Idempotency-Key`；读请求目前只要求会话 cookie，没有 Origin 前置。

实测（2026-12-10，测试服）：建频道 200、列频道 200、成员 200（含 `memberId`/`displayName`）、频道发消息 200、读回 200、建 Thread 200、Thread 消息 200；错误 Origin 403、缺 `Idempotency-Key` 400。重启 `pg-host` 后同一频道与消息仍可读回。证据 `internal/evidence/2026-12-10_pg-provision/pg-channels-vps.json`、`pg-channels-vps-after-restart.json`。
