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

## 两条路线

1. **完全等价切换**：先补齐上表全部项，再按 [切换 Runbook](pg-switch-runbook.md) 执行；周期以周计。
2. **降级切换**：只带已验证的能力过去，SA 历史/webhook/连接器/模型密钥明确冻结为只读或下线；可在一两个维护窗口内完成，但会失去现有 SA 会话与集成能力。

选择哪条路线是 owner 的决定；在决定之前，继续补齐单点存储是安全的中间态。
