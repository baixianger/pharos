---
summary: PG Host 的切换就绪清单（2026-12-10）：身份/租户/频道/线程/消息/成员/任务/人机请求/agent 注册与发言/projects/directory/SPA 均已实现并在测试服实测；SA 运行面、webhooks、connections、model keys、worker 投递仍缺，切换前必须在“补齐”与“明确降级”之间做选择。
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
| SPA 与 API 404 分离；`/ready` 覆盖七个 store | 端点盘点 `pg-host-endpoint-sweep.json` |
| 离线迁移：身份 → 租户 → 频道/成员/线程/消息/任务 | 测试服真实数据演练 `pg-switch-rehearsal-20261210.json`（4 频道/20 线程/30 消息/15 任务逐项一致） |

## 未实现（切换前必须选择）

| 缺什么 | 需要什么 | 粗估 |
| --- | --- | --- |
| Super Agent 运行面：run/inbox/direct/direct_message/note/settings/tool | 新 PG store（历史 1342 条 sa_message、83 run、54 note、58 direct）+ 订阅 provisioning（`pharos_agents` 路径）+ model profile 加载 | 数周 |
| webhooks（4 订阅、8 事件、23 审计） | `pharos_webhooks` schema（含加密密钥派生）+ 投递 worker | 数天–1 周 |
| connections（4 条） | 连接器 store + token 加密 + 刷新/撤销 | 数天 |
| model keys（1 条 + 用量） | 租户密钥 store + worker tenant-key 路径 | 数天 |
| worker/Node 投递 | PG worker（V4）挂载、Node 流、任务执行闭环 | 数周 |
| 会话绑定/恢复 | 会话模型（目录只覆盖 nodes/sessions 的发布与列表） | 数天 |

## 切换时的一次性动作

- agent 需重新登记（token 是哈希，不可迁移）并重新入频道；
- Node 需重新注册（28 条旧凭证不可迁移）；
- 所有客户端重新登录（session/deviceCode 不迁移）；
- tenant id 会变化，客户端从 `/api/v1/tenants` 重新获取。

## 路线（owner 已选：完全等价切换）

2026-12-10 owner 选择**路线 1：先补齐全部能力，再切换**。按依赖顺序执行：

1. **superagent v3→v4（门禁已打开，2026-12-10）**：v4 DDL（`memory` / `run_plan` / `user_setting`）在真实 PG 18.7 上测量通过——19 表、154 列、90 约束、28 索引，`safe=true`。关键是 catalog 里的两个固定计数（触发器 84、NOT NULL 约束 140）与列级 UPDATE 白名单必须随 v4 一起更新。`init-pg` 已在全新库上验证：manifest 4、19 表、三张新表均存在。**下一步**：v3→v4 离线迁移函数（租约/锁/回滚）与副本库演练。2026-12-10 已写出一版并在一台手工构造的 v3 库上试跑，但它返回拒绝且**没有任何分阶段诊断输出**（连入口处的 trace 都没有），说明失败发生在我假设的步骤之前；代码已回退，避免把未验证的迁移工具留在树里。2026-12-10 追加：用一个临时探针命令验证了前置链——`PgIdentityStore::open`、`checked_identity`、`control_connect`、`begin` 与 advisory lock 全部成功。因此失败发生在迁移事务**体内**（最可能是 `LOCK TABLE … NOWAIT` 或身份绑定查询），而不是连接层。探针已移除，不留在产品里。
2. **Super Agent 运行面**：`serve-pg` 加载 model profiles；`pharos_agents` 的 SA 身份 provisioning（订阅签发所需）；挂载 `pg_superagent_owner` 与 coordinator human 路由；把 direct/note/settings 的读写补齐到 v4。
3. **worker/Node 投递**：PG worker（V4）挂载、Node 流与任务执行闭环、grant/attempt/review 的迁移与恢复。
4. **webhooks / connections / model keys**：各自 schema + 加密（沿用 host secret 派生）+ 投递/刷新/用量。
5. **会话绑定/恢复**：让目录里的会话真正参与投递与恢复。
6. **切换**：新空库重跑迁移 → agents 重登记 → 停旧 writers → 切流量 → 保留 SQLite 回滚。

每一步都以测试服真实 PG 与实际请求验证后才算完成。
