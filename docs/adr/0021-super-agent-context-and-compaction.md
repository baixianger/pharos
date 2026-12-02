---
summary: Super Agent 已有持久用量、手动压缩和85%高上下文自动压缩路径；新增请求成分估算、压缩状态和授权摘要读取；可配置阈值仍未统一，原始账本保留，成员厂商 compact 转发未闭环。
---

# Super Agent context tracking and compaction

状态：**部分落地（Partial）**。2026-12-02核对当前源码：`superagent_surface` 已从持久 Coordinator 读取最近用量、模型窗口与压缩状态；手动压缩请求进入队列，由 worker 在安全点写入持久摘要和历史水位，原始 `sa_message` 保留。另有 `orchestration.rs::context_needs_compaction` 的85%高上下文自动路径，每次运行至多自动尝试一次；它没有读取下方可配置的开关。`superagent_context` 的可配置 in-memory auto-compact 仍是独立原型。不能将“可配置阈值未接通”误写为“没有任何自动压缩”。PG 路径和 Node 厂商 compact 转发不在本次源码核对的完成范围。扩展 [ADR-0017](0017-super-agent.md) 与状态/用量面（[ADR-0016](0016-agent-status-via-hooks.md)）。**Web 展示延后。**

当前手动入口返回 `202 {status: "queued"}`，空闲会话或重复排队返回409；它尚不等同于下方目标契约中的 `before/after` 响应。实现见 `rust/crates/pharos-server/src/superagent/compact.rs`、`rust/crates/pharos-server-http/src/superagent_surface.rs`；持久摘要恢复及保留原始账本的回归见 `rust/crates/pharos-server/tests/superagent.rs`。这里记录源码实现状态，不代替部署上的真实模型压缩验收。

**实现差异待统一：** 下方决定要求可选自动压缩默认关闭，但当前高上下文自动路径仍没有该开关。2026-12-02后续透明性实现让手动/自动压缩均记录元数据，状态接口优先展示最新记录；租约中断单列interrupted。上下文百分比与高水位改用最后请求的实际inputTokens，不用包含输出的totalTokens。实际Rig请求成分的字节数可统计，分项token仅显式估算；授权GET compact可读取最新成功摘要。接口与精确语义见[上下文接口](../api/superagent-context.md)。这些源码实现状态不代替部署验收；可配置开关未完成，不能称为已有设置控制。

Vendor compact/skills 能力于 **2026-11-28** 对照官方文档与 `docs/research/vendor-integration/` 核对（见 Sources）。实现前再核源码。

## 决定

### 1. Super Agent 自己的 context 跟踪

- 每个 Channel 的 Super Agent **实例**单独计量：`used_tokens` / `context_window` → `context_percent`（与成员 session、ADR-0016 出站字段同一口径）。
- Server 持久化最近观测；Node/托管 runner 上报。
- 展示面（实现 UI 时）：Super Agent 面板、`/superagent` desk、成员 Sheet 共用同一 context ring 组件契约——**本 ADR 不要求先做 UI**，但 API 必须能喂这些面。

### 2. 一键 Compact（Super Agent）

- **Compact** 操作：一次确认后执行。
- 行为：
  - 将较旧历史 **摘要** 为 durable summary（至少保留：决定、未完成任务、成员名册、待审批）。
  - 从 **live window** 去掉对应 raw turns。
  - **完整 transcript 仍存储**（可审计 / 回放）；compact 不删库。
  - 返回 **before/after percent**；在 Thread/log 写入 **compaction 事件**。
- 可选 **auto-compact 阈值**（例如 80%）：**默认关闭**；开启后由 Server/Node 在安全点触发，规则与手动 Compact 相同。

### 3. 成员 session 的 Compact

- 在厂商 **支持** 原生 compact 时，对 ephemeral/resident 成员暴露同等 Compact（经 Node 转发厂商命令/API）。
- **不支持** 则 API 声明 `compactionSupported=false`，UI 隐藏按钮（UI 延后，但能力位要有）。
- 厂商路径（2026-11-28）：

| Vendor | Compact support | Mechanism (official / research) |
| --- | --- | --- |
| Claude Code | Yes | `/compact`；context window 文档描述摘要保留规则 |
| Codex | Yes | CLI `/compact` |
| Cursor | Yes (manual summarize) | `/summarize`（`/compress` alias）；`preCompact` hook 仅观测 |
| OpenCode | Yes | `POST /api/session/{id}/compact`；文档默认 auto compact |
| DeepSeek Harness (dsh) | Partial / verify | 有 `compaction/*` 会话记录；实现前核是否有显式 compact RPC |
| Antigravity | Unknown / hide until verified | 研究笔记：ACP 尚无稳定 usage；无已核 compact 命令 |

## 协议草图（Server/Node）

- `GET …/channels/{id}/superagent/status` — 含 `contextPercent` / tokens / window（authz：Channel 成员可见用量；Compact 仅 admin/owner）。
- `POST …/channels/{id}/superagent/compact` — body 可选 `{ confirm: true }`；幂等键；响应 `{ before, after, summaryId, eventId }`。
- `POST …/tenants/{t}/nodes/{n}/sessions/{s}/compact` — Node 转发；`405`/`unsupported` 当厂商无能力。
- 设置：`autoCompactPercent: null | 1…99`（null = off）。

## 安全

- Compact **不**降低 HITL：摘要里的「待审批」仍须走既有审批面。
- 摘要与事件可含任务标题，**不得**写入密钥或 bridge token。
- 外部桥（[0020](0020-external-chat-bridges.md)）上的审批是否允许，仍属 0020 未决；本 ADR 不打开外部 Compact。

## 后续需要核对或完成的事（Server/Node）

- 已有持久 usage 观测、摘要模型调用与 transcript 水位；继续核对 PG 路径、事件写入及目标响应契约，不再按全新能力重复实现。
- 统一85%高上下文自动路径与可配置、默认关闭的目标契约，自动失败可观测已接入持久记录；不把内存原型测通过等同于持久执行链通过。
- Node：各厂商 compact 适配器 + `supported` 能力位；集成测本地 CLI（Claude/Codex/OpenCode 优先）。

## Sources（2026-11-28）

| Topic | Source |
| --- | --- |
| Claude skills / compact survival | https://code.claude.com/docs/en/skills , https://code.claude.com/docs/en/context-window |
| Codex `/compact` | https://learn.chatgpt.com/docs/developer-commands |
| Cursor `preCompact` / `/summarize` | https://cursor.com/docs/hooks , https://cursor.com/docs/cli/using |
| OpenCode compaction API | https://opencode.ai/docs/compaction/ |
| Pharos vendor notes | `docs/research/vendor-integration/{claude-code,codex,cursor,opencode,deepseek-harness}.md` |

## 代价与限制

- 摘要有损；durable summary 质量依赖模型与提示，需验收「决定/待办不丢」。
- Cursor 的 % 在两次 compact 之间可能陈旧（`preCompact` 快照）——展示须标明观测时刻。
- 已有实现的部分仍须按部署路径验收；未接通的自动阈值或厂商转发不得声称已可用。
