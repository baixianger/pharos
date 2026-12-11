---
summary: PG Host 的切换就绪清单（2026-12-11）：身份/租户/频道/线程/消息/成员/任务/人机请求/agent 注册与发言/projects/directory/SPA/Super Agent 全表面/model keys/worker/Node 投递/webhooks（含签名投递→run）均已实测；connections 正向 create 需真实 token、CLI session.send 执行与会话绑定仍缺，切换仍 No-go。
---

# PG 切换就绪清单（2026-12-10）

范围为测试服 `nearto-staging` 上的并行 PG Host（`pharos-server-pg-host-1`，回环 18792）。所有“已验证”项都有真实 PostgreSQL 18.7 与实际 HTTP 请求证据，存放在 `internal/evidence/2026-12-10_pg-provision/`。

## 已实现并验证

| 能力 | 证据 |
| --- | --- |
| 身份：登录、`/me`、tenant 列表 | `pg-host-verify-vps.json` |
| 频道/线程/频道消息/线程消息/成员（人类） | `pg-channels-vps.json`、重启后 `pg-channels-vps-after-restart.json` |
| 成员包含已入频道 agent（kind/actorId/memberId/displayName） | `pg-members-with-agent-vps.json` |
| 人机请求（创建/列表/决策） | `pg-human-vps.json` |
| agent 注册/列表/撤销（一次性 `pha1_` token） | `pg-agents-vps.json` |
| agent 以自身身份发言；移出/撤销后 403 | `pg-agent-post-vps.json` |
| projects（列表/创建/挂载 location） | `pg-projects-vps.json` |
| directory（nodes/sessions） | `pg-directory-vps.json` |
| Super Agent 订阅签发/撤销（owner 会话 + installed profile） | `pg-superagent-owner-vps.json`、`pg-superagent-subscription-db.txt` |
| Super Agent 上下文设置（`user_setting`） | `pg-superagent-settings-vps.json`、`pg-superagent-settings-db.txt` |
| Super Agent 直接对话发送/读取（direct run + source_intent/consent） | `pg-superagent-direct-vps.json`、`pg-superagent-direct-db.txt` |
| Coordinator human 创建/view/decide 端到端（direct run） | `pg-coordinator-human-live.json`、`pg-coordinator-human-e2e.txt` |
| direct run 的固定工具（create_thread 实测；request_human_input 实测） | `pg-coordinator-human-e2e.txt` |
| 频道 memory 工具（remember/recall 落 v4 memory） | `pg-memory-live.json`、`pg-memory-tools.txt` |
| Super Agent 清单/单频道读取（availability 诚实为 unknown） | `pg-superagent-list-vps.json` |
| Worker 前置：agent token 私有文件交付（摘要与 DB 一致） | `pg-superagent-token-delivery.txt` |
| Worker 循环启动 + 凭据缺失时 fail-closed（不消费 run） | `pg-worker-loop-failclosed.txt` |
| Worker token 认证、过期 run 清理、按 requestKey 恢复 | `pg-worker-auth-expiry.txt`、`pg-superagent-recovery-vps.json` |
| 真实模型回合：direct run 完成并返回 assistant 文本 | `pg-worker-live.json`、`pg-worker-live-plain.txt` |
| 租户 model keys（加密存储/列表/撤销/用量/提供商） | `pg-model-keys-vps.json`、`pg-model-keys-delete.json` |
| Worker 按租户 key 解密并完成真实回合；turns 用量写回 | `pg-worker-tenant-key.txt`、`pg-model-usage.txt` |
| Node 注册/目录/流：enrollment、presence、session、生命周期、会话恢复、握手、在线 hub、帧投递、worker grant 签发 | `pg-node-enrollment*.txt`、`pg-project-session.txt`、`pg-node-lifecycle.txt`、`pg-node-session-recovery.txt`、`pg-node-stream-slice1.txt`、`pg-node-stream-online.txt` |
| 签名 webhook 投递 → Super Agent run（source_kind=webhook）→ worker 完成；重放去重；无 worker 的频道保持 `admission_pending` | `pg-webhook-run.txt`、`pg-webhook-run.json`、`pg-webhook-run-rotated.json` |
| cron routines：owner CRUD、IANA 时区 next-fire、worker 按槽位唤醒 run 并推进下一次、校验/禁用/删除 | `pg-routines.txt`、`pg-routines.json`、`pg-routines-final.json` |
| superagent v5：direct consent 允许 dispatch_task（实测 202/400/四动作 + 工具真实派发）；failed 派发结算为 tool 错误 | `pg-consent-v5.txt`、`pg-consent-v5.json`、`pg-consent-dispatch.json` |
| 不支持的固定工具调用不再卡住频道：pending 工具落 `terminal` 错误结果、模型继续；过期 running lease 在无外部副作用时自动 `expired` 并释放 fence | `pg-tool-settle.txt`、`pg-tool-settle.json`、`pg-tool-wedge-repair.txt` |
| grant.session_ref ↔ 目录 session：dispatch 时在任务事务内重验；session 撤下后 dispatch 403 且任务不变；重新发布后可派发；租约过期重连 claim 拿到新 epoch、同一 sessionRef；started 后不再被重 claim | `pg-session-binding.txt`、`pg-session-binding.json` |
| 真实 CLI `session.send` 执行：dispatch → WS Dispatch（已连接也可即时收到）→ journal → 本地 owner daemon（codex 适配器）真实回合 → started/completed 回执 → task completed，结果为模型回答 | `pg-cli-exec.txt`、`pg-cli-exec-journal.json` |
| SPA 与 API 404 分离；`/ready` 覆盖七个 store | 端点盘点 `pg-host-endpoint-sweep.json` |
| 离线迁移：身份 → 租户 → 频道/成员/线程/消息/任务 | 测试服真实数据演练 `pg-switch-rehearsal-20261210.json`（4 频道/20 线程/30 消息/15 任务逐项一致） |

## 未实现（切换前必须选择）

| 缺什么 | 需要什么 | 粗估 |
| --- | --- | --- |
| Super Agent 运行面：用量与 dispatch_task | 订阅、settings、direct、run/inbox、note/memory、coordinator human、worker 消费与租户 key 路径已就绪；仍需 model-key 用量记录与 dispatch_task consent 取舍 | 数周 |
| ~~webhooks routines（cron 触发器）~~ | 已完成（2026-12-11）：CRUD + 时区 next-fire + worker 唤醒；cron 复用 `source_kind=webhook`（schema CHECK 限制），provenance 在 `delivery.event='cron'` | — |
| ~~connections（4 条）~~ | 已完成（2026-12-11）：store/加密/list/revoke + 正向 create（真实 GitHub token，201；撤销后密文清空）。证据 `pg-connections-create.txt`、`pg-connections-create.json` | — |
| model keys（1 条 + 用量） | 租户密钥 store + worker tenant-key 路径 | 数天 |
| ~~worker/Node 投递~~ | 已完成（2026-12-11）：真实 CLI `session.send` 执行、回执与任务完成见 `pg-cli-exec.txt` | — |
| 会话绑定/恢复 | 目录 session 发布/恢复与 grant.session_ref 已通；仍缺 grant.session_ref 在 agent 执行上下文中的使用与断线恢复验证 | 数天 |

## 切换时的一次性动作

- agent 需重新登记（token 是哈希，不可迁移）并重新入频道；
- Node 需重新注册（28 条旧凭证不可迁移）；
- 所有客户端重新登录（session/deviceCode 不迁移）；
- tenant id 会变化，客户端从 `/api/v1/tenants` 重新获取。

## 路线（owner 已选：完全等价切换）

2026-12-10 owner 选择**路线 1：先补齐全部能力，再切换**。按依赖顺序执行：

1. **superagent v3→v4（门禁已打开，2026-12-10）**：v4 DDL（`memory` / `run_plan` / `user_setting`）在真实 PG 18.7 上测量通过——19 表、154 列、90 约束、28 索引，`safe=true`。关键是 catalog 里的两个固定计数（触发器 84、NOT NULL 约束 140）与列级 UPDATE 白名单必须随 v4 一起更新。`init-pg` 已在全新库上验证：manifest 4、19 表、三张新表均存在。**迁移已完成并验证（2026-12-10）**：`migrate-superagent-v4` 在手工构造的 v3 库上跑通——锁表、身份/manifest 校验、建三张新表、版本 3→4、列级授权、v4 catalog 校验、原子提交；结果为 manifest 4、19 表、预置的 channel 行保留、catalog 与参考完全一致（safe=true），重复执行被拒绝。此前把失败定位到事务体内的 `ORDER BY 1 COLLATE`（PG 不认）与 v3 初始授权缺失两处，均已修正。**测试服已升级（2026-12-10）**：先 `pg_dump -n pharos_superagent` 备份到 `/srv/pharos/pg/backups/sa-v3-20261210.dump`（047 KB，0600），再用镜像 `5f2c2c9e…` 执行 `migrate-superagent-v4`：manifest 4、19 表、`memory`/`run_plan`/`user_setting` 均存在，`/ready` 200。
2. **Super Agent 运行面**：订阅签发/撤销、settings、direct 发送与 run/消息读取均已挂载并实测；下一步做 note/memory 工具与 PG worker 循环，并解除 `pg_coordinator_human` 的硬门禁。
3. **worker/Node 投递**：PG worker（V4）挂载、Node 流与任务执行闭环、grant/attempt/review 的迁移与恢复。
4. **webhooks / connections / model keys**：各自 schema + 加密（沿用 host secret 派生）+ 投递/刷新/用量。
5. **会话绑定/恢复**：让目录里的会话真正参与投递与恢复。
6. **切换**：新空库重跑迁移 → agents 重登记 → 停旧 writers → 切流量 → 保留 SQLite 回滚。

每一步都以测试服真实 PG 与实际请求验证后才算完成。

## 切换结论（2026-12-11）

**切换就绪度：五步全部有真实证据，且最后一个产品等价性决策（direct consent 的 dispatch_task）已按 owner 选择完成 v5 测量迁移。** 当前镜像 `sha256:aec07d35…`（`b5a91316`）在测试服通过：

- 签名 webhook 202 → run `source_kind=webhook` → worker 完成（pre/post 密码轮换各一次）；重放同 delivery 不产生第二个 run；无 worker 的频道保持 `accepted/admission_pending`。
- cron routine 创建后由 worker 在槽位唤醒 run 并完成，下一槽位自动推进；PATCH/禁用/时区重置/删除均实测。
- 模型调用本表面不支持的只读工具时，工具被记为 terminal 错误、run 继续并完成；过期的 running run 自动 `expired` 并释放频道 fence。
- 会话绑定：dispatch 重验目录 session（撤下 → 403 且任务不变）；leased 断开后重连拿到 epoch 2 且 sessionRef 不变；started 后不可重 claim。
- 真实 CLI 执行：Node 侧 owner daemon（codex 适配器）+ repo CLI 通过隧道连 PG Server，dispatch 后由 WS 送达、执行真实回合并回执，task 结果为模型回答。
- SA direct run `completed`；节点自持 session 3 条；connections 列表 200；worker grant → dispatch → claim → receipt（HTTP 与 WS）已通。
- 仍缺：CLI `session.send` 执行（需 journal + 本地 owner API）；grant.session_ref 在 agent 执行上下文的绑定验证；connections 正向 create 未用真实 token 验证。
- 2026-12-11 又发生一次配置 URL 误打印，两个 PG 角色密码已再次轮换（`pg-password-rotation-2.txt`）。

切换动作按约定由 owner 决定，本轮不切流量。
