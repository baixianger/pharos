---
summary: Super Agent 按 Channel 实例跟踪 context 用量（与成员 session 同一套 percent/环）；一键 Compact（确认）把旧轮次压成持久摘要并保留全文 transcript；可选自动阈值（默认关）；成员 session 在厂商支持时转发 compact，不支持则隐藏。为提议，尚无实现；UI 延后。
---

# Super Agent context tracking and compaction

状态：**部分落地（Partial）** — `pharos-server-http::superagent_context` 提供 in-memory status / compact / auto-compact（默认关）与厂商能力位；尚未接 PG Super Agent 实例与 Node 厂商 compact 转发。扩展 [ADR-0017](0017-super-agent.md) 与状态/用量面（[ADR-0016](0016-agent-status-via-hooks.md)）。**Web 展示延后。**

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

## 需要做的事（Server/Node）

- Super Agent 实例绑定 usage 观测与 coalesce（对齐 0016 percent-only）。
- Compact worker：摘要模型调用、transcript 水位、事件写入。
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
- 无实现则不得声称 Compact 已可用。
