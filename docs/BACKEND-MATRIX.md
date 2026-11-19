---
summary: Provider 能力以分项证据为准；协作命名迁移不改变原生 Session 协议，Channel 与 Thread 的新验收独立记录。
---

# Pharos Backend Integration Matrix

## Provider support snapshot — 2026-11-19

This snapshot describes the backend on the current branch. “Live” below means the
specific real-provider scenario and CLI version recorded in the linked evidence,
not every feature or every newer version of that provider. Older tables below
are dated historical records. Session delivery, HITL, Queue/Steer/recovery,
Channel/child-Thread collaboration, context summaries and machine inventory/quota
are tracked separately.

For the full cell-by-cell provenance audit (11 Provider/Transport entries × 6
capability dimensions, exact source paths, offline tests, installed CLI version
drift, and unreachable historical evidence paths), see the generated
[Provider Support & Evidence Audit](providers/SUPPORT-AUDIT.md) driven by
[regression-matrix.json](providers/regression-matrix.json) and the
[Provider Regression Framework](providers/REGRESSION-FRAMEWORK.md)
(`Scripts/provider-regression.py`).

| Provider and transport | Implementation | Verified scope and remaining boundaries |
| --- | --- | --- |
| Codex app-server | [JSON-RPC adapter](../rust/crates/adapter-codex/src/codex.rs) | Offline recorded/unit/parts tests pass. Real local Session input, queue, steer and same-native-ID CLI recovery were observed on `0.167.0` (2026-11-16). Host CLI bumped to `0.169.0`; 2026-11-19 live probe was blocked by nested macOS `sandbox-exec` exit 71 during `thread/start`. Current child-Thread round trip remains unverified. Native discovery and quota passed locally and on mac-mini. |
| DSH | [Managed direct Host and HTTP adapter](../rust/crates/pharos-adapter-dsh/src/managed_host.rs), with event mux | Offline unit/mock/golden (`0.2.2-rc.1`) tests pass. Real Session approval, queue and same-native-ID Host recovery were observed on `0.2.2-rc.3` (2026-11-16). `dsh` CLI is not installed on this Mac for fresh live runs. Historical v0.1 group Thread reply passed; current 0.2.0 child-Thread contract and managed-path steer remain unverified. Native discovery read 3 local records; account quota not applicable. |
| Antigravity (AGY) | [ACP adapter](../rust/crates/pharos-adapter-agy/src/agy.rs) | Offline unit/steer-reject/config-option/resume tests pass. Real Session turn verified on current `1.5.12` (2026-11-19) with `gemini-3.8-flash-low` (default model remains quota-bounded). Four exact CLI permissions and two real child-Thread context/replies across whole-backend restart passed on `1.5.12`, preserving native Session. CLI/in-flight kill and queue evidence remains earlier `1.5.x`; question elicitation stays gated off. Native quota passed locally; remote AGY quota was unavailable on both tested Macs. |
| Cursor ACP | [ACP adapter](../rust/crates/pharos-adapter-cursor/src/acp.rs) | Offline unit/reconnect/HITL tests pass. Real local Session turn (`2026-11-19`) and child-Thread context fetch + CLI reply across whole backend/ACP restart (`2026-11-18`) passed on `2026.11.13-eacade1` keeping native Session ID. Active-turn steer is rejected. Cross-host and arbitrary-crash recovery remain separate. Native quota passed locally and on both tested Macs. |
| Cursor argv | [Separate CLI adapter](../rust/crates/pharos-adapter-cursor/src/cursor.rs) | Separate transport from ACP; offline manifest/steer-reject/rebind tests pass; no native interactive approval/question channel (all HITL flags false). Real `2026.11.13-eacade1` argv Session reply and persisted completed history pass after fixing 250ms polling deadlines that actively interrupted the CLI. Earlier cancelled probe retained; child-Thread and same-session exit recovery remain unverified. |
| Claude Code | [Native streaming CLI control adapter](../rust/crates/pharos-http/src/services/claude_adapter.rs) | Offline control-protocol/cancel/EOF tests pass. Prior real Sessions, approvals, queue and same-ID recovery passed on `2.1.319` (2026-11-16/17); after native login was restored, a fresh `2.1.328` real Session turn passed with matching persisted history and clean owned backend exit (2026-11-19). Exact tool allow/reject, queue and idle/question-interrupted CLI recovery also passed on `2.1.328` with native filesystem access; the earlier restricted recovery failure is retained. Local child-Thread context/replies across whole-backend restart also passed with the same native Session and four inspected native CLI calls; complete question-answer and cross-host coverage remain separate; native discovery read 87 records while native subscription quota remains blocked (`native_sign_in_unavailable`). |
| OpenCode | [Managed HTTP adapter](../rust/crates/pharos-http/src/services/opencode_http_adapter.rs); [optional ACP wiring](../rust/crates/pharos-http/src/services/real.rs) (`opencode-acp`); [library-only CLI adapter](../rust/crates/pharos-http/src/services/opencode_adapter.rs) | Offline v1/v2 version-gate, steer-reject, disconnect-unknown and stream-loss tests pass. Real HTTP/ACP Sessions, questions, approvals, queue and recovery passed on `1.14.19`/`2.2.4` (2026-11-16). Host CLI bumped to `v2.2.6` (`/Applications/OpenCode.app/Contents/Resources/opencode-cli`); managed HTTP server path remains blocked by process-identity `ps` EPERM in this environment. Independent CLI summary passed through OpenCode Go (`deepseek-v4.1-flash`, 2026-11-19) after using its Go endpoint and stable session header. Earlier pay-as-you-go HTTP 402 remains historical; this does not verify the managed Agent path. Native discovery read 1 local SQLite record; account quota not applicable. |
| Configured ACP v1 | [Instance routing](../rust/crates/pharos-http/src/services/multi_provider.rs) | Offline multi-instance isolation and typed-form tests pass. Real Cursor and OpenCode named instances were exercised (2026-11-16); this is not a guarantee for arbitrary ACP implementations or versions. |

The [Channel + Thread handoff](handoff-channels-threads.md) records the current
Cursor evidence and its exact scope. Thread history is fetched on demand via CLI;
it is not automatically injected. A real independent CLI summary now passes through OpenCode Go; cross-host Thread delivery remains separate.
See the latest [Provider handoff](handoff-provider-support.md) for the exact probe and boundaries. The [Machines handoff](handoff-machines.md)
records local and two-host quota evidence and unavailable states; the embedded
Magpie-derived readers do not require a separate Magpie installation. Machine
inventory does not by itself prove a provider can resume or complete a turn.

For exact question and approval flags, see the generated
[HITL capabilities](providers/CAPABILITIES.md). Its live-evidence sidecar is a
specific older test suite, not a comprehensive current-provider acceptance list;
its three 2026-11-12 external `pharos-msg-test` evidence paths are unreachable on
this Mac (explicitly audited in [SUPPORT-AUDIT.md](providers/SUPPORT-AUDIT.md)),
and it does not include newer Session evidence or OpenCode's managed path.

**2026-11-18 backend checkpoint:** The current WIP implements contract **0.2.0** with a Channel main stream and real child Threads, sharing one typed store and delivery engine. Canonical wire shapes are defined in [Rust chat DTOs](../rust/crates/pharos-api/src/chat.rs) and [ConversationRef](../rust/crates/pharos-protocol/src/chat.rs); the [design](2026-11-17_channel-thread-design.md) and [implementation plan](superpowers/plans/2026-11-17-channel-thread-implementation.md) remain authoritative. Root `/api/v1/threads` is retired with HTTP 410. The retired Rust group services, DTOs, events and title-routing adapters have been removed; this WIP is not an authorized live-data cutover. Older group-level Thread examples are historical v0.1 material, not the new child contract. Web and Swift UI work/acceptance are deferred tonight; provider and cross-host acceptance remain separate. Current artifacts and exact limits are in the [handoff](handoff-channels-threads.md).


- Authority & Design Reference: [RFC-006: Unified Client and Backend Integration](RFC-006-UNIFIED-CLIENT-AND-BACKEND-INTEGRATION.md)

This matrix preserves the 2026-11-05 research and planned capabilities. Its historical `supported` labels describe earlier research or fixtures and do **not** prove current desktop implementation or end-to-end behavior. The current evidence and open limitations are in [Codex](2026-11-07_codex-session-validation.md), [Antigravity](2026-11-07_antigravity-session-validation.md), [DSH](2026-11-07_dsh-session-validation.md), and the [cross-provider validation log](2026-11-07_session-surfaces.md). In particular, the desktop currently uses direct local processes and SSH for configured remote hosts; a uniform host-node Mesh session path is a design target, not the implemented route.

## Channel + Thread backend checkpoint — 2026-11-18

| 范围 | 当前证据与边界 |
| --- | --- |
| 共享 core / HTTP / CLI | `pharos-chat` 与 schema v3；父 Channel、真实子 Thread、显式 targets、同 Session FIFO、epoch/capability 校验与 unknown 不重放。Task9 全 workspace 测试855通过、0失败、15个明确环境过滤，严格 workspace/all-target Clippy 和 server/CLI 构建通过；见 handoff 的源代码和证据检查点。 |
| 真实本机 CLI/HTTP 与重启 | `task9-current-chat-owned/`：独立检查 SQLite、事件、幂等回复、已保存 read cursor、跨范围/撤销拒绝；主流/两个子流消息数 1/2/1。两个后端进程由父进程 Child handle 等待并记录退出。Sessions metadata 是模拟输入，不代表模型执行。 |
| 子 Thread 只读授权 | 显式申请的单子级授权独立于写凭据；不要求参与，也不新增参与、绑定、游标或唤醒。`task9-child-read-openapi-owned/` 实际 CLI/三个后端进程验证读取与撤销跨重启，独立 SQLite 检查通过；父进程观察到全部退出。 |
| 按需 Thread 上下文 | Task10 CLI recent/start/offset、完整快照读取和滚动 AI 概要已实现；不主动注入历史。`task10-context-owned/` 的真实 CLI/HTTP/SQLite 与模拟模型证明225条全文、追加排除、226条/90段概要请求和无写入副作用。独立配置的真实 OpenCode 模型对虚构讨论返回 HTTP402，未形成真实概要验收；不能据此断言 key 无效或具体余额原因。 |
| 整体 workspace / mesh | 四个进程身份测试受系统 `ps` 权限限制；三个测试已观察到 iroh netmon monitor 不可用。相同依赖的其他 mesh 测试不重复探测，逐项记为未验证，不能称为完整 workspace 或跨机验收通过。 |
| Provider 凭据与真实执行 | Cursor CLI `status --format json` 已确认认证；OpenCode 既有 registry 本地副本完整。凭据前提不等于模型调用成功，也不解除托管进程身份检查的系统限制。新契约下真实模型、原 native ID 恢复和跨机凭据传输分别验收。 |
| Web / Swift UI | 今晚按用户要求暂停实现与验收，保留既有 WIP 与历史证据。完整 SwiftPM/XCTest/Shell/渲染不视为通过，也不阻塞今晚独立 backend/core 工作。 |

下面标有早期日期的 Threads 表格保留历史 v0.1 实验记录；不能用旧 CLI、旧 token 或旧数据库命名驱动新子 Thread，也不能用旧结果宣布本轮验收通过。

## 0. 共享 Agent 接入层现状与目标

Sessions 和 Threads 使用同一个 Agent 接入层；ACP 与原生接口是该层不同的适配器。以下是当前代码结构及迁移目标，不代表迁移或真实验收已经完成。设计和验收详见[整体计划](superpowers/plans/2026-11-15-pharos-three-module-plan.md)。

| 职责 | 当前代码及证据 | 目标和兼容边界 |
| --- | --- | --- |
| 中立会话适配契约 | [pharos-agent-session](../rust/crates/pharos-agent-session/src/lib.rs) 持有共享 `SessionAdapter` 和错误类型；Codex、DSH、Cursor 和 AGY 使用同一契约 | 会话编排不依赖 Codex；具体厂商差异仍由各适配器处理，兼容路径保留类型重导出 |
| 原生/ACP Provider | Codex、DSH、AGY、Cursor 分别有适配器；可配置 ACP v1 复用现有传输；Claude/OpenCode 仍在 HTTP 服务目录 | 通用 ACP 支持多个命名实例；传输不是完整官方 ACP SDK，不宣称兼容所有厂商或 ACP v2 |
| 多 Provider 与实例 | [MultiProviderAdapter](../rust/crates/pharos-http/src/services/multi_provider.rs) 按公开 Session ID 路由并持久保存实例名 | Cursor 与 OpenCode 两个命名 ACP 实例在服务重启前后真实回复；同名原生 ID 隔离为单元测试 |
| 审批/能力 | 审批回复按目标 Session 所属实例路由；能力仍有合并 | 应继续完善逐实例能力展示，避免向不支持的 Agent 展示操作 |
| 生命周期、队列 | [pharos-session](../rust/crates/pharos-session/src/service.rs) 有同步会话服务及生命周期存储；[HTTP SessionService](../rust/crates/pharos-http/src/services/session.rs) 是另一层异步服务 | 保留会话编排、恢复及用户 Queue，HTTP 只映射与装配；区分客户端重连、原生进程退出、审批阻塞及未知结果 |
| Threads 与 CLI | [thread_delivery](../rust/crates/pharos-http/src/services/thread_delivery.rs) 经 `state.sessions` 投递正文；SQLite 统一绑定与投递，成员 hooks 与原 Session 恢复见 [2026-11-17 核心 API](2026-11-17_threads-core-api.md)。现有 CLI 普通成员走授权 HTTP 回复 | 群服务管理持久消息、目标和轮次；经统一 Session 能力投递正文；通用授权 CLI 负责入群/发言。适配器不持有群业务逻辑 |

迁移分阶段实施，先保障现有修复及可靠性；移动契约时检查依赖循环、扩展字段、会话存储与原有 API/CLI 的迁移，真实/模拟证据分别保存。现有 `agent-core` 是另一套请求/响应类型，不默认作为全部接入运行时。

## 0. Threads 直接投递兼容表（2026-11-15）

**目标契约：** 群消息及逐成员目标先持久保存；后台通过所属 Session 的 ACP 或厂商原生接口直接发送标明群、发送者和消息 ID 的**消息正文**；Agent 在群里发言时调用经授权的 `pharos` CLI。无需先通知 Agent 再由它读取群。空闲连接可直接投递，忙碌/审批先保留，连接失效或进程退出时按实际能力恢复原 Session。收到、理解和已回复不能从发送成功推断。

**状态说明：** 下表“路径存在”只表示找到 Session 接入代码，**不表示当前 Threads 正文投递、CLI 发言或恢复已端到端通过**。2026-11-16 Gates A–G 门禁验证与本地真实 CLI 探针结果见 [2026-11-16_gates_a_to_g_report.md](../internal/evidence/2026-11-16_gates_a_to_g_report.md)、[2026-11-16_gate_f_dsh_e2e.json](../internal/evidence/2026-11-16_gate_f_dsh_e2e.json) 与 [2026-11-16_gate_g_providers_e2e.json](../internal/evidence/2026-11-16_gate_g_providers_e2e.json)（保留历史 [2026-11-16_real_e2e_probe_v2.json](../internal/evidence/2026-11-16_real_e2e_probe_v2.json)）。**可信边界（v1 收敛决策）：** v1 面向个人可信本机单用户环境；`0600` 成员 token 文件（TTL `300s`，过期/撤销后明确拒绝 `401`/`403`）隔离其他 OS 用户并避免凭据进入 prompt/日志/消息，同 macOS `uid` 下进程级强隔离与远端 `host_id != "local"` 令牌通道（显式拒绝 `remote_host_token_channel_unsupported`）留待后续；长任务上下文压缩/重启后，关键群消息、投递状态、Kanban 进度与 `nativeId` 从 SQLite 持久记录找回，不承诺恢复原始推理（reasoning）。针对每一格记录版本、机器、协议/适配器、原生 Session ID、真实/模拟、证据路径及失败原因，不可把模拟标为真实通过。历史 Threads 行中的 `supported` 同样不代表这项新方案通过。

| Agent / 路径 | 后台投递正文的候选接入 | 正文/来源真实送入 | Agent 用 Pharos CLI 发言 | 忙碌/审批后补投 | CLI 退出恢复同一 Session | 当前结论 |
| --- | --- | --- | --- | --- | --- | --- |
| Codex app-server | 原生 `turn/start`；已接通直投正文 | 实测 `200`（`deliveries=in_flight`） | 集成测试通过；真实探针窗口内未自主调用 CLI | 模拟/持久测试通过；真实 `slow_turn` 超时、`observed_statuses=["idle"]` | `SIGKILL` 后复测超时（`status=0, timed out`） | `codex-cli 0.167.0` 基础会话/Queue 通过；群自主 CLI 与 `SIGKILL` 恢复待稳 |
| DSH Host | 原生 `session/prompt`；已接通直投正文 | **实测 `200`**（Gate F 直投正文） | **Gate F 实测通过**（`pharos thread reply` -> DB `consumed` + `replyTo` 关联） | 模拟/持久测试通过；真实 `slow_turn` 完成且 `queue=200/drain=200`，但运行中 `status` 仍报 `idle`（`steer` 诚实跳过） | 历史 Gate F 实测未通过（`SIGKILL` 后 `502`）；新托管路径的 Threads 恢复尚未重测 | `dsh 0.2.2-rc.3` 历史本机群直投 + 自主 CLI 回复闭环已验证；新托管路径的 Sessions 恢复通过，不能据此推断 Threads 通过 |
| AGY ACP | ACP `session/prompt`；已接通直投正文 | 实测 `200` -> `stored`（`body_delivered_to_provider_awaiting_reply_or_ack`，受账号配额提示影响） | 集成测试通过；受配额耗尽限制未能真实自主调 CLI | 模拟/持久测试通过；真实审批 `未验证` | **Gate G 实测通过**（`SIGKILL` 后自动重建 ACP 并恢复同 `nativeId`，返回 `200 completed`） | `agy 1.5.3` 死进程 `SIGKILL` 自动恢复通过；账号配额耗尽 |
| Cursor ACP | ACP `session/prompt`；已接通直投正文 | Gate G 携带 `provider="cursor-acp"` 建会话返回 `422`（历史探针 v2 曾建会话） | 集成测试通过；真实 Agent 自主调用 `未验证` | 模拟/持久测试通过；真实审批 `未验证` | 历史探针 v2 曾通过 `SIGKILL` 恢复；本轮 Gate G 建会话 `422` 未进入后续步骤 | `2026.11.10-731fb78` 需核对 `POST /api/v1/sessions` 的 `provider` 字段约定 |
| Cursor CLI argv | 独立 CLI 路径 | 实测 `200`（无头回合 `cancelled`） | `pharos thread reply` CLI 实测 `rc=0` -> `consumed` | 模拟/持久测试通过；真实审批 `未验证` | 每轮拉起新 CLI（回合 `cancelled`） | 活动回合 Steer 实测返回 `502 unsupported` |
| Claude CLI | 原生 stdio 控制协议 | Threads 未验证 | Threads 未验证 | Threads 未验证 | Threads 未验证 | mac-pro 的 Claude Code 2.1.319 已验证 Sessions；不据此宣称 Threads 通过 |
| OpenCode | 默认 Sessions 使用 1.14.19+ / 2.x HTTP；ACP 可选 | Threads 未验证 | 未验证 | 未验证 | Threads 恢复未验证 | Sessions 的真实测试不代表 Threads 通过 |
| 通用 ACP 长尾 Agent | 复用 Sessions 已配置的 ACP v1 实例 | Threads 未验证 | 未验证 | 未验证 | 未验证 | 配置路径存在；每个实例的群聊兼容与恢复分别验收 |
| 外部已运行 Agent | `/join` + `join-prompt`（`asMember` + `X-Pharos-Member-Token`） | 未验证 | `pharos thread join/reply` + Bearer/Member-Token 权限隔离测试通过 | 未验证 | 未验证 | 本地已实现 `0600` `--data-dir` token 文件带外传递；远端跨主机令牌通道未验证 |
| 内置 SuperAgent / Grok Bot | 目标发给真实已绑定管理员；群回复使用同一投递与轮次记录 | 核心模拟测试通过；真实管理员联动未验证 | 复用授权 CLI；本轮未改 CLI | 核心模拟测试通过 | 真实管理员未验证 | 生产 dispatch 返回消息 ID 与保存状态，不制造任务完成或总结；状态来自绑定与 Session |

**通用验收：** 人类/@目标与 Agent CLI 发言均经过同一持久路由及自动往返上限；正文包含可信来源标记但仍属于不可信内容，不作为系统指令。验证空闲直接收到、忙碌完成、审批允许/拒绝后补投、进程退出恢复、错误 Session/成员、远端离线、响应丢失、重复和未知状态。提供实际终端/事件与数据库证据，CLI 不可用或无法恢复须如实报告。现有 CLI 普通成员支持授权 HTTP 入群/回复；Grok Bot 的历史本地 SQLite fallback 和独立投递队列已移除；显式 `chat.reply` 进入所属 HTTP/core，并验证完整 conversation 与成员 capability。2026-11-17 core/API 验证及真实模型授权限制见 [Threads 交接](handoff-threads.md)，不能据此宣称所有真实 Agent 自主发言已通过。详见 [Threads 专项计划](superpowers/plans/2026-11-15-thread-wake-github.md)。

## 0. Session 接入与消息能力现状（2026-11-15）

本节是后续实施的工作矩阵；下面的 2026-11-05 历史表仍作研究记录，不覆盖本节的限制。2026-11-16 独立实测使用本机真实 CLI、独立数据目录及 Pharos HTTP 接口；只证明下表所述场景，不能推断群聊或所有故障场景通过。**代码存在、模拟测试通过、真实 Provider 测试通过是不同结论。**

记号：`代码` = 找到实现或分支，未据此宣称真实链路通过；`模拟` = 现有记录包含替身或模拟测试；`未知` = 未核实；`未实现` = 当前未找到通用接入；`拒绝` = 当前代码明确拒绝。历史证据只证明其日期、版本和记录范围，不自动证明当前新链路。

### 0.1 接入路径与消息行为

| Provider / 路径 | Sessions 接入及路由 | 普通输入 / 原进程等待 | Queue：排队来源 | Steer：运行中插话 | 原 Session 恢复 | 当前证据和风险 |
| --- | --- | --- | --- | --- | --- | --- |
| Codex app-server | `adapter-codex`，原生 JSON-RPC | 本机实测普通回合通过 | 本机实测忙碌入队，服务端无需客户端 drain 即自动发送并得到回复 | 本机实测 `turn/steer` 被接收并改变回复 | 本机实测杀 CLI 后重启，原 native ID 保持，收到新回复 | [独立证据](../internal/evidence/2026-11-16_sessions_independent_codex_reconnect.json)；审批、服务端整体重启、多 Provider 等场景未由该探针验证 |
| DSH Host | 按需启动的隔离直接子进程 HTTP；默认工作区权限 | 真实普通回合通过 | 真实审批期间入队，批准后自动发送并完成 | 历史 Host Steer 测试通过；新托管路径待测 | 真实测试 Pharos 和专属 Host 重启后保持 native ID | 真实审批前文件不存在、批准后出现并排空队列；凭据须经安全机制注入；`internal/evidence/2026-11-16_dsh_approval_final6.json`、`2026-11-16_dsh_direct_final5_lifecycle.json`；结果不代表 Threads 已通过 |
| AGY ACP | `pharos-adapter-agy` 使用中立接入契约；创建时可指定模型 | `gemini-3.8-flash-low` 真实回复，默认模型仍受额度限制 | 真实审批允许后工具执行、队列自动发送并回复 | 活动回合明确拒绝未验证的插话 | 服务重启、CLI 空闲及工具运行中被杀后真实恢复同 native ID；中断回合标为未知；回合 ID 独立于进程请求 ID | [审批及队列](../internal/evidence/2026-11-16_agy_flash_approval.json)、[CLI 恢复](../internal/evidence/2026-11-16_agy_cli_restart_final.json)、[运行中退出](../internal/evidence/2026-11-16_agy_inflight_recovery.json)、[服务恢复](../internal/evidence/2026-11-16_agy_service_restart.json) |
| Cursor ACP | `pharos-adapter-cursor` ACP 路径；创建接口使用独立 `cursor-acp` 标识 | 本机实测创建、普通输入通过 | 审批允许和拒绝后队列均实测自动发送并回复；真实回合超过 190 秒后队列仍正常发送 | 活动回合明确拒绝 Steer，避免覆盖旧回合；不宣称支持插话 | 空闲及批准后的活动回合中杀进程，均实测恢复同一会话并回复；中断回合的结果未知，未盲目重发 | [长回合](../internal/evidence/2026-11-16_cursor_long_turn.json)、[运行中退出恢复](../internal/evidence/2026-11-16_cursor_inflight_recovery_v2.json)、[批准](../internal/evidence/2026-11-16_sessions_cursor_approval.json)、[拒绝](../internal/evidence/2026-11-16_sessions_cursor_reject_retry.json) |
| Cursor CLI argv | 独立 argv 适配器，区别于 Cursor ACP | 代码：CLI 会话 | 上层队列后以 CLI 继续；端到端待验证 | 拒绝：明确返回不支持运行中 Steer | 代码：绑定原 chat ID；真实退出恢复待验证 | [适配器](../rust/crates/pharos-adapter-cursor/src/cursor.rs)；不可将 ACP 的能力套给 argv |
| Claude CLI | 原生 stdio 控制协议；每 Session 独立进程；适配器和发现列表共用 CLI 定位，Finder 下可发现 `~/.local/bin/claude` | mac-pro 2.1.319 真实双会话分别回复并保持各自上下文 | 真实同时提问期间分别入队，逆序回答后两边均自动发送并回复；真实工具审批批准、拒绝后队列均自动完成，无需客户端 drain | 明确拒绝未验证的 Steer；不覆盖活动回合 | 真实 Pharos 重启、CLI 空闲退出及提问期间退出后保持 native ID 和上下文；失效提问撤回，中断回合记为 unknown，未重发，队列在新输入恢复后完成 | [双会话及恢复](../internal/evidence/2026-11-16_continuation/claude-live-instrumented.json)、[并发问题与 Queue](../internal/evidence/2026-11-16_continuation/claude-queue-fair-mutex.json)、[工具审批](../internal/evidence/2026-11-17_claude-approval-live.json)、[CLI 退出恢复](../internal/evidence/2026-11-17_claude-exit-live-v2.json)、[Finder 发现](../internal/evidence/2026-11-17_claude-discovery-live.json)；审批决策由测试驱动提交，Threads 和原生界面待验 |
| OpenCode | `opencode` / Auto 默认使用 1.14.19+ / 2.x `opencode serve`，按需启动直接子进程；`opencode-acp` 保留原 ACP 接入；Auto 可配置命名实例 | 真实 1.14.19 / 2.2.4 测试普通消息、工具审批，以及单选提问和回答通过；自定义输入已真实通过；条件和隐藏字段已有协议及界面测试；2.x MCP 服务器级表单及外部链接已实测，多实例与多会话可并发回答 | 真实审批期间入队，批准后自动完成；真实崩溃期间尚未发送的队列保留，恢复新消息后完成 | Steer 暂不支持 | 真实测试 Pharos 重启重连及杀死专属 OpenCode 服务后使用同一 native ID 继续；真实审批中途服务退出后回合记为 unknown，失效审批撤回且恢复原会话 | 服务器级提问携带实例与目录，2 实例、4 会话逆序回答均正确；外链不持久化；原生问题使用共享规范化映射，HTTP 交互标记为 OpenCode / HTTP-SSE；隔离测试证据见 `internal/evidence/2026-11-16_opencode_http_approval.json`、`2026-11-16_opencode_http_question_v2.json`、`2026-11-16_managed_opencode_live.json` |
| 通用 ACP v1 | `--session-adapter acp` 的单实例方式保留；Auto 模式可用 `PHAROS_ACP_INSTANCES` 注册多个命名实例 | Cursor、OpenCode 分别真实回复；OpenCode 的表单提问可真实回答 | [OpenCode 真实审批](../internal/evidence/2026-11-16_opencode_acp_approval_final2.json)：审批前文件不存在、批准后存在，队列自动回复 | 活动回合明确拒绝，不声称协议通用 Steer | 两实例跨服务重启恢复同 native ID；OpenCode 提问期间服务重启或 CLI 退出后可撤销失效提问并自动补投 | [双实例](../internal/evidence/2026-11-16_acp_instances_final.json)、[回答提问](../internal/evidence/2026-11-16_opencode_question_answer.json)、[提问时退出](../internal/evidence/2026-11-16_opencode_question_cli_kill_final.json)、[ACP v1](https://agentclientprotocol.com/protocol/v1/overview) |

`Auto` 模式中，真实 DSH 和 Cursor 各自创建会话并返回预期回复，见[跨厂商记录](../internal/evidence/2026-11-16_sessions_auto_dsh.json)；真实 Cursor 专用与通用 ACP 两个进程分别产生原生请求 ID 0，均被独立呈现并送回正确进程，见[多进程审批记录](../internal/evidence/2026-11-16_sessions_multi_acp_final.json)。这不代表所有跨厂商组合或重启恢复均已通过。当前 [real.rs](../rust/crates/pharos-http/src/services/real.rs) 与 [multi_provider.rs](../rust/crates/pharos-http/src/services/multi_provider.rs) 为检查入口。

本轮对照 T3 Code `b0f0c44d228552eb1ce3d43f21b0272ce5fc985f` 的 [OpenCode adapter](https://github.com/pingdotgg/t3code/blob/b0f0c44d228552eb1ce3d43f21b0272ce5fc985f/packages/provider-opencode/src/server/adapter.ts)：事件订阅与问答回复独立于回合等待。Pharos 保留现有同步契约，用已在依赖树中的 `parking_lot::FairMutex` 避免两个等待回合饿死提问轮询；不引入自定义优先级调度层。真实 Claude 逆序回答均约 0.5 秒返回 HTTP 200。该修复不等于逐 Provider 的全部故障场景已验收。

命名 ACP 实例在 Auto 模式使用环境变量 `PHAROS_ACP_INSTANCES`，格式例如 `[{"id":"example","command":"/path/to/agent","args":["acp"]}]`。ID 使用小写字母、数字、`-` 或 `_`，不得重复；可执行文件与参数分别传入，不经过 shell。创建 Session 时传 `provider: "acp"` 和 `providerInstanceId: "example"`，也可通过 `GET /api/v1/agent-instances` 发现配置。实例命令必须是可信的本机程序，凭据通过现有安全凭据机制提供，不能写进配置参数。重启后保持实例 ID 与其命令的对应关系，才能恢复原 Session。

命名 OpenCode HTTP 实例在 Auto 模式使用 `PHAROS_OPENCODE_INSTANCES`，例如 `["one","two"]`；创建 Session 时传 `provider: "opencode"` 和对应 `providerInstanceId`。每个实例独立持有服务器和账本；真实两实例重启恢复证据在 `internal/evidence/2026-11-16_opencode_http_instances_direct.json`。实例 ID 只接受小写字母、数字、`-`、`_`，`default` 保留给默认实例。

2026-11-17 修正新建入口：保留发现接口的 `provider`，同名 ACP/OpenCode 实例分别发送正确的 `provider` 与 `providerInstanceId`。原生 App 已复用现有对话框，接通 ClientKit 的机器/Agent、目录、mkdir、worktree 和创建接口，五项请求边界测试通过（`internal/evidence/2026-11-17_native-creation-final.log`）。真实 CUA 选择 Claude、Safe 权限和测试目录后成功创建并发送；后端保存一轮完成回复 `PHAROS_NATIVE_CLAUDE_OK`，见 `internal/evidence/2026-11-17_native-ui-c7099add/after-ui-send.json`。中途的窗口读取故障经过准确进程路径核对、正常退出和按 bundle ID 重开解决。最终原生窗口已实际显示独立的 assistant 回复，且仍只有一轮；测试 App 和专属后端均确认退出。`observations-final.json` 记录观察，`screen-readback.ax.txt` 为最终 AX 输出的人工摘录。这只证明所述 Claude 主链，不代表所有原生审批/Queue/Provider 组合通过。

原生 HTTP 客户端现在加载同一后端上的 `workspace.html`，使 DSH 中间会话区使用正确 HTTP/WS 来源；导航和原生消息仍仅允许这个页面。此前 `file://` 页面能创建会话但无法连接中间区。另已修正 stock DSH 的 `{request:{sessionId,requestId,mode,content}}` 提交格式，保留请求 ID 与 Queue/Steer 模式，拒绝尚未支持的内容。此前错误路径 `/sessions/undefined/messages` 有回归复现。真实屏幕又复现了 thin adapter 只有 userText parts 时漏显 assistantText；现有回退已补齐并验证不重复 rich text。最后 181 项 WebCanvas 测试通过。

通用 ACP 表单支持字符串、单选、多选、整数、浮点数、布尔值及 ACP 标准的邮箱、URI、日期、日期时间格式，并根据提供方 JSON Schema 检查约束；空值和默认值保留各自语义。不支持的扩展字段和 URL 模式明确取消，不伪造答案。真实 OpenCode 验证了选择题；数字、布尔值和带标题的多选通过 [协议级 HTTP 集成测试](../internal/evidence/2026-11-16_acp_typed_http_probe_final.json)，不冒充真实 Agent 覆盖。协议细节参见 [OpenCode ACP 说明](https://opencode.ai/docs/cli/acp/)。

### 0.2 Queue / Steer / 恢复的分项验收

| 能力 | 期望与故障边界 | 当前结论及需要的证据 |
| --- | --- | --- |
| Queue 入队与顺序 | 按 Session 持久保存，FIFO；断线、进程退出及多客户端不丢失 | DSH 服务进程重启后自动继续队列并保留之前已完成历史；多客户端及多项真实 FIFO 仍需验证 |
| 编辑、排序、取消 | 尚未认领的条目可操作；认领后冲突不得静默覆盖 | UI/API 有相关代码；多客户端及在途竞争待测 |
| 单条在途和未知结果 | 事务性 claim；前项 in-flight/uncertain 时不越过；服务重启不盲目重发 | 数据库回归覆盖在途和未知项目禁止编辑、越过与普通删除；真实 Cursor 发送途中断线后保持 uncertain，分别实测[明确移除](../internal/evidence/2026-11-16_cursor_queue_reconcile.json)和[明确重试、重新审批后完成](../internal/evidence/2026-11-16_cursor_queue_retry.json) |
| 审批/人类提问 | 不自动批准；阻塞期间保存队列，处理后事件触发重新判断 | 真实 Cursor、Claude 允许/拒绝，AGY、DSH、OpenCode 默认入口允许后补投；Claude 与 OpenCode 提问可真实回答，退出后的失效问题不会继续有效。各 Provider 的其他取消场景分别待验 |
| Steer | 明确针对正在运行的 turn，只有真实支持时展示；失败不冒充已生效 | 每 Provider 分别观察 Agent 接收及行为；ACP prompt 不是通用 Steer 保证 |
| 已排队项转 Steer | 用户主动选择，避免重复发送、丢失和顺序混乱 | 待实现/待验证；队列项移除与结果不明必须可恢复 |
| 原生恢复 | 原 CLI 退出后恢复同一 native ID，历史和新回合正确；不支持则报告 | 分 Provider 测试存活空闲、杀进程、Host 重启、恢复失败及 ID 冲突；标版本和证据 |
| 附件及原生/Web 一致性 | 附件可持久化则恢复；否则入队前明确提示；原生桥与 Web 行为一致 | 原生创建、真实 Claude 文本输入、持久回复及重开后的窗口呈现均已验证。DSH 提交链路明确拒绝不支持的内容，不能静默丢失附件；各客户端完整附件/崩溃恢复仍待验证 |
| 展示与授权 | 只展示真实能力，凭据不进入日志/消息；Agent 自有审批仍须用户处理 | 具体审批能力以 [HITL 生成表](providers/CAPABILITIES.md) 为准，面板能力以 [Surface 生成表](providers/SURFACE-CAPABILITIES.md) 为准 |

更新每个单元格时记录：Provider 和版本、Pharos commit/工作区、机器、真实/模拟、复现步骤、实际事件和持久数据、证据路径、结果及限制。真实测试允许适当消耗 token；凭据不得写入记录。详见 [整体计划](superpowers/plans/2026-11-15-pharos-three-module-plan.md)。

---

## 1. Version Header & Research Provenance

All capability declarations and protocol mechanisms in this matrix are pinned to empirical reverse-engineering research conducted on `xiangs-mac-mini` (macOS 27.2 arm64) on **2026-11-05**:

| Backend / Component | Verified Version | Verified Executable / Bundle Location | Research Archive Path | Researched Date | Attachment Capability & Channel Type |
|---|---|---|---|---|---|
| **Codex CLI (`codex`)** | `codex-cli 0.166.0` | `/opt/homebrew/bin/codex`<br>`~/.codex/packages/app-server-daemon/releases/0.166.0-aarch64-apple-darwin` | `~/brainstorm/collections/research/codex/` | 2026-11-05 | Shared Daemon WebSocket-over-UDS (`~/.codex/app-server-control/app-server-control.sock`). Multi-client multiplexing via `thread/resume`. No tmux required. |
| **ChatGPT.app Codex Framework** | `156.0.8078.79`<br>(App `26.1029.61003`) | `/Applications/ChatGPT.app/Contents/Frameworks/Codex Framework.framework` | `~/brainstorm/collections/research/codex/2026-11-05_architecture.md` | 2026-11-05 | **NOT ATTACHABLE**. ChatGPT.app runs private stdio pipes (`codex app-server --listen stdio://`); exposes no local UDS or network listeners. `ipc.sock` is private desktop IPC. |
| **Antigravity CLI (`agy`)** | `1.5.1` | `/opt/homebrew/bin/agy` | `~/brainstorm/collections/research/antigravity-cli/` | 2026-11-05 | `agy acp` (ACP 1.5.0 stdio JSON-RPC long-running child held by headless Pharos daemon). Attached read-only via `presence/<id>.lock` flock + `transcript.jsonl` tailing. Tmux TUI fallback. |
| **DeepSeek Harness (`dsh`)** | `0.2.1-rc.5` | `/opt/homebrew/bin/dsh`<br>`dsh-plugin-pharos 0.2.0` | `~/brainstorm/collections/research/dsh-web/` | 2026-11-05 | **SESSION (historical 2026-11-05 design, superseded)**: Pharos-owned `dsh web` via HTTP/WS; the current target uses direct child ownership without tmux. In-memory token.<br>**THREAD**: In-process `dsh-plugin-pharos` delivery loop. |

---

## 2. Interaction Modes & Version-Drift Safety Rules

### 2.1 The Two Interaction Modes (RFC-006 §1 & GOAL.md 15:02)
Pharos strictly separates client-agent interactions into two distinct paths:
1. **SESSION (1:1 Direct Chat over Mesh)**:
   - In the universal session view, the human talks directly to one agent session over the mesh.
   - The client dispatches requests to the Pharos node on the host that owns the session. That host node drives the vendor service locally (Codex daemon UDS, dsh web Host HTTP/WS, agy ACP stdio) and streams canonical events back over the mesh to the client.
   - Local and remote hosts share the exact same execution path.
   - Operates under the **Canonical Rich Message & Event Model** (`docs/MESSAGE-MODEL.md`: turns, steps, thinking, typing deltas, tool execution cards, approval waterfalls).
2. **THREAD (Multi-Agent Group Conversation)**:
   - The human posts in a group conversation and addresses specific agents over the durable mesh mailbox (RFC-005 point-to-point delivery).
   - **Implicit Human Participant**: The human is an **implicit, invisible participant of every thread** by default. They are never listed in the roster, but can always post, receive all messages and replies, and serve as the default reply target. No join step is needed.
   - **Plain Chat Bubbles**: Threads do NOT use the rich hierarchical block model. Messages are simple chat bubbles (`ClientThreadMessage`: sender ID, avatar seed, text, timestamp, delivery receipts). An agent's thread reply is strictly its final text, with zero intermediate thinking, tool, or step events.

### 2.2 Version-Drift Safety & Degradation Rules

1. **Connect-Time Handshake**: Every adapter MUST verify the underlying CLI version during initialization before issuing operational commands:
   - `CodexAdapter`: Calls `codex app-server daemon version` (and JSON-RPC `initialize`). Verifies `appServerVersion >= 0.141.0`.
   - `AgyAdapter`: Inspects `agy --version` and ACP `initialize` response capabilities.
   - `DshAdapter`: Inspects `dsh --version` (or bundle ASAR `package.json`).
2. **Safe Degradation Protocol**:
   - If a backend version does not match the pinned version or falls below required capability thresholds:
     - The adapter emits a structured log warning: `[BackendMatrix] WARNING: <backend> version mismatch (detected <v>, pinned <v_pinned>). Degrading to safe fallback.`
     - Features flagged as requiring newer protocol extensions degrade to conservative fallbacks (e.g. streaming deltas degrade to turn completion polling; ACP model switching degrades to graceful restart).
3. **Immutability of the Matrix**: This matrix is the ground truth. Automated unit and integration tests validate adapter behavior against the declared row IDs below.

---

## 3. Comprehensive Feature Checklist Matrix

Status definitions:
- `supported`: Fully proven by research archive and verified runnable on the pinned version.
- `partial`: Supported with documented workaround or operational constraint.
- `unsupported`: Explicitly impossible or prohibited due to CLI defects/architecture.
- `untested`: Structurally designed and supported by protocol schema, awaiting M3 test execution.
- (All research archives finalized: Codex 0.166.0, Antigravity 1.5.1, DeepSeek Harness 0.2.1-rc.5).

**Rust plan (`planned-rust`):** Per [RFC-007](RFC-007-rust-backend.md), Session / Thread / HITL / Goal / Todo rows below that are currently implemented by Swift backend modules (`PharosMesh*`, `PharosRuntime`, Swift `pharos-mesh`) are annotated **planned-rust**. This tag does **not** change any Status cell; statuses flip only after Rust cutover evidence lands.

### 3.1 Codex CLI (`codex-cli 0.166.0`) — `planned-rust`

| Row ID | Backend | Path | Feature | Mechanism | Status | Researched Version | Evidence | Pharos Task ID | Test That Will Prove It |
|---|---|---|---|---|---|---|---|---|---|
| `CX-SES-01` | `codex` | `Session` | `discover/list` | `thread/loaded/list` (active daemon threads) + SQLite query on `state_5.sqlite` (`preview <> ''`) | `supported` | `0.166.0` | `codex/2026-11-05_storage.md §4` | Goal 2.1, Goal 4 | `LightInventoryTests.testCodexDaemonListMapping` |
| `CX-SES-02` | `codex` | `Session` | `live-status` | Subscribe `thread/status/changed`; inspect `thread/read` activeFlags (`waitingOnApproval`, `isBusy`) | `supported` | `0.166.0` | `codex/2026-11-05_sockets.md §3` | Goal 2.1, Goal 4 | `CodexDaemonWatcherTests.testWatcherPushesEventsAndUpdatesWatchFile` |
| `CX-SES-03` | `codex` | `Session` | `create` | `thread/start` with `cwd`, `approvalPolicy`, `sandbox` | `supported` | `0.166.0` | `codex/2026-11-05_protocol.md §4` | Goal 2.1, Goal 4 | `LiveAcceptanceTests.test03_CodexLiveSessionPathAcceptance` |
| `CX-SES-04` | `codex` | `Session` | `resume` | `thread/resume` after first prompt is persisted (requires rollout flush) | `supported` | `0.166.0` | `codex/2026-11-05_sockets.md §7.6` | Goal 2.1, Goal 4 | `TriBackendAdapterTests.testCodexBackendAdapterLifecycleAndStreaming` |
| `CX-SES-05` | `codex` | `Session` | `send` | `turn/start` with `input:[{type:"text", text:...}]` | `supported` | `0.166.0` | `codex/2026-11-05_protocol.md §5` | Goal 2.1, Goal 4 | `LiveAcceptanceTests.test03_CodexLiveSessionPathAcceptance` |
| `CX-SES-06` | `codex` | `Session` | `steer` | `turn/steer` with `expectedTurnId` or `turn/start` mid-turn | `supported` | `0.166.0` | `codex/2026-11-05_sockets.md §4.2` | Goal 2.1, Goal 4 | `LiveAcceptanceTests.test03_CodexLiveSessionPathAcceptance` |
| `CX-SES-07` | `codex` | `Session` | `streaming` | Real-time `item/agentMessage/delta` and `item/started|completed` WebSocket notifications | `supported` | `0.166.0` | `codex/2026-11-05_sockets.md §5` | Goal 2.1, Goal 4 | `LiveAcceptanceTests.test03_CodexLiveSessionPathAcceptance` |
| `CX-SES-08` | `codex` | `Session` | `readback` | Final text from `turn/completed` + completed agentMessage items | `supported` | `0.166.0` | `codex/2026-11-05_sockets.md §5.2` | Goal 2.1, Goal 4 | `LiveAcceptanceTests.test03_CodexLiveSessionPathAcceptance` |
| `CX-SES-09` | `codex` | `Session` | `interrupt` | `turn/interrupt` RPC | `supported` | `0.166.0` | `codex/2026-11-05_protocol-methods.json` | Goal 2.1, Goal 4 | `LiveAcceptanceTests.test03_CodexLiveSessionPathAcceptance` |
| `CX-SES-10` | `codex` | `Session` | `approvals` | Server request `item/commandExecution/requestApproval` -> JSON-RPC decision response (`ApprovalBroker`) | `supported` | `0.166.0` | `codex/2026-11-05_approvals.md §3` | Goal 2.1, Goal 4 | `SessionStreamingAndSteeringTests.testInteractiveApprovalWaterfall` |
| `CX-SES-11` | `codex` | `Session` | `model-select` | Graceful restart fallback (`/quit` -> wait -> `codex resume -m <model>`) | `partial` | `0.166.0` | `codex/PITFALLS.md P9` | Goal 2.1, Goal 7 | `ConversationDetailsTests.testModelMutationCommandGeneration` |
| `CX-SES-12` | `codex` | `Session` | `permission-mode` | Set `approvalPolicy: "never"` + `sandbox: "danger-full-access"` on thread launch/resume | `supported` | `0.166.0` | `codex/PITFALLS.md P12` | Goal 2.1, Goal 7 | `ConversationDetailsTests.testModeMutationCommandGenerationAndExecution` |
| `CX-SES-13` | `codex` | `Session` | `receipts` | Request ID correlation + `turn/started` notification confirmation | `supported` | `0.166.0` | `codex/2026-11-05_sockets.md §3` | Goal 2.1, Goal 4 | `LiveAcceptanceTests.test03_CodexLiveSessionPathAcceptance` |
| `CX-SES-14` | `codex` | `Session` | `history-backfill` | `thread/turns/list` + `thread/items/list` reconciling missing turns after reconnect | `untested` | `0.166.0` | `codex/2026-11-05_storage.md §4` | Goal 2.1, Goal 4 | `CodexDaemonClientTests.testReplyInTurns` |
| `CX-SES-15` | `codex` | `Session` | `cross-machine` | Client dispatches to session's host Pharos node over mesh; host node drives local Codex daemon via UDS and streams canonical events back (uniform path per RFC-006 §1) | `untested` | `0.166.0` | `codex/2026-11-05_pharos.md §3` | Goal 1, Goal 4 | `BackendIntegrationTests.testCodexRealDaemonIntegration` |
| `CX-SES-16` | `codex` | `Session` | `project-cwd` | Explicit `cwd` parameter on `thread/start` + project directory matching | `supported` | `0.166.0` | `codex/2026-11-05_protocol.md §4` | Goal 2.1, Goal 4 | `TriBackendAdapterTests.testCodexBackendAdapterLifecycleAndStreaming` |
| `CX-SES-17` | `codex` | `Session` | `avatars-identity` | Deterministic avatar seed computed from memberID + threadId; rendered in session row | `supported` | `0.166.0` | `GOAL.md Added 11:47` | Goal 6 | `AvatarTests.testDeterministicSeedGeneration` |
| `CX-SES-18` | `codex` | `Session` | `daemon-failure-recovery` | Surface explicit error to client on daemon unreachable / restart (never drop message); resume thread before re-delivery | `supported` | `0.166.0` | `GOAL.md Added 16:18` | Goal 1, Goal 2.1, Goal 4 | `LiveAcceptanceTests.test03_CodexLiveSessionPathAcceptance` |
| `CX-THD-01` | `codex` | `Thread` | `discover/list` | Pharos Mesh room member roster. Human is an implicit, invisible participant of every thread by default (RFC-006 §1; never in roster, always receives, default reply target) | `supported` | `0.166.0` | `Sources/PharosRuntime/MeshBroker.swift` | Goal 2.1, Goal 5 | `ThreadChatAndReceiptTests.testImplicitHumanParticipantInvariant` |
| `CX-THD-02` | `codex` | `Thread` | `live-status` | Member presence broadcast via broker mesh + daemon active status | `supported` | `0.166.0` | `codex/2026-11-05_sockets.md §3` | Goal 2.1, Goal 5 | `ThreadChatAndReceiptTests.testImplicitHumanParticipantInvariant` |
| `CX-THD-03` | `codex` | `Thread` | `create` | Pharos `thread create --members <list>` creates durable mesh room (human auto-participates implicitly without joining) | `supported` | `0.166.0` | `Sources/PharosRuntime/CLI.swift` | Goal 2.1, Goal 5 | `ThreadChatAndReceiptTests.testImplicitHumanParticipantInvariant` |
| `CX-THD-04` | `codex` | `Thread` | `resume` | Member rejoins mesh room on broker startup using stable member ID | `supported` | `0.166.0` | `Sources/PharosRuntime/MeshBroker.swift` | Goal 2.1, Goal 5 | `MemberModelTests.testSwitchModelLocal` |
| `CX-THD-05` | `codex` | `Thread` | `send` | Point-to-point and multi-member fan-out delivery via daemon `turn/start` supported by `CodexBackendAdapter` | `supported` | `0.166.0` | `codex/2026-11-05_pharos.md §3` | Goal 2.1, Goal 5 | `LiveAcceptanceTests.test04_CodexLiveThreadPathAcceptance` |
| `CX-THD-06` | `codex` | `Thread` | `steer` | N/A: Thread delivery queues next turn; mid-turn steering is not used in Thread roster | `unsupported` | `0.166.0` | `GOAL.md Added 13:36` | Goal 5 | `ThreadChatAndReceiptTests.testPlainChatBubbleInvariant` |
| `CX-THD-07` | `codex` | `Thread` | `streaming` | N/A: Thread roster delivers completed messages upon turn finish; token streaming not required | `unsupported` | `0.166.0` | `GOAL.md Added 13:36` | Goal 5 | `ThreadChatAndReceiptTests.testPlainChatBubbleInvariant` |
| `CX-THD-08` | `codex` | `Thread` | `readback` | Extracts final assistant message upon `turn/completed`; multi-member thread relay coordinator verified | `supported` | `0.166.0` | `codex/2026-11-05_sockets.md §5` | Goal 2.1, Goal 5 | `LiveAcceptanceTests.test04_CodexLiveThreadPathAcceptance` |
| `CX-THD-09` | `codex` | `Thread` | `interrupt` | `turn/interrupt` RPC sent to daemon thread associated with member | `supported` | `0.166.0` | `codex/2026-11-05_protocol-methods.json` | Goal 2.1, Goal 5 | `SessionStreamingAndSteeringTests.testInterruptActiveTurn` |
| `CX-THD-10` | `codex` | `Thread` | `approvals` | `needs_human` event broadcast to thread timeline; answered by operator | `supported` | `0.166.0` | `codex/2026-11-05_approvals.md §4` | Goal 2.1, Goal 5 | `SessionStreamingAndSteeringTests.testInteractiveApprovalWaterfall` |
| `CX-THD-11` | `codex` | `Thread` | `model-select` | Member config updated; next turn runs with specified model (or restart fallback) | `partial` | `0.166.0` | `codex/PITFALLS.md P9` | Goal 2.1, Goal 5 | `MemberModelTests.testSwitchModelLocal` |
| `CX-THD-12` | `codex` | `Thread` | `permission-mode` | Member mode tracked in LightRelay; applied to underlying member session | `supported` | `0.166.0` | `Sources/PharosRuntime/LightCommands.swift` | Goal 2.1, Goal 5 | `TriBackendAdapterTests.testCodexBackendAdapterLifecycleAndStreaming` |
| `CX-THD-13` | `codex` | `Thread` | `receipts` | 4-stage delivery receipt: `pending` -> `delivered` -> `consumed` -> `unverifiedFallback` (member & multi-agent fanout `.delivered` verified) | `supported` | `0.166.0` | `GOAL.md Added 13:36` | Goal 2.1, Goal 5 | `LiveAcceptanceTests.test04_CodexLiveThreadPathAcceptance` |
| `CX-THD-14` | `codex` | `Thread` | `history-backfill` | Mesh room durable mailbox log backfill on join/reconnect | `untested` | `0.166.0` | `Sources/PharosRuntime/MeshBroker.swift` | Goal 2.1, Goal 5 | `CodexDaemonClientTests.testReplyInTurns` |
| `CX-THD-15` | `codex` | `Thread` | `cross-machine` | Mesh packet sent to remote host Pharos node; remote node executes local daemon `turn/start` | `untested` | `0.166.0` | `GOAL.md Added 13:36` | Goal 5 | `BackendIntegrationTests.testCodexRealDaemonIntegration` |
| `CX-THD-16` | `codex` | `Thread` | `project-cwd` | Thread bound to registered project workspace path across all roster members | `supported` | `0.166.0` | `Sources/PharosRuntime/ProjectStore.swift` | Goal 5 | `TriBackendAdapterTests.testCodexBackendAdapterLifecycleAndStreaming` |
| `CX-THD-17` | `codex` | `Thread` | `avatars-identity` | Sender avatar seed + member name rendered in thread message bubble | `supported` | `0.166.0` | `GOAL.md Added 11:47` | Goal 5, Goal 6 | `ThreadChatAndReceiptTests.testPlainChatBubbleInvariant` |
| `CX-THD-18` | `codex` | `Thread` | `daemon-failure-recovery` | Emit explicit error receipt/notification to sender on daemon unreachable / restart (never drop message); resume thread before queued delivery | `supported` | `0.166.0` | `GOAL.md Added 16:18` | Goal 2.1, Goal 5 | `TriBackendAdapterTests.testCodexBackendAdapterDaemonUnreachableError` |

---

### 3.2 Antigravity CLI (`agy 1.5.1`) — `planned-rust`

| Row ID | Backend | Path | Feature | Mechanism | Status | Researched Version | Evidence | Pharos Task ID | Test That Will Prove It |
|---|---|---|---|---|---|---|---|---|---|
| `AG-SES-01` | `agy` | `Session` | `discover/list` | SQLite `conversation_summaries.db` + non-blocking `flock(LOCK_EX | LOCK_NB)` on `presence/<id>.lock` | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_integration-matrix.md §2` | Goal 2.2, Goal 4 | `LightInventoryTests.testACPSessionListParse` |
| `AG-SES-02` | `agy` | `Session` | `live-status` | ACP connection status + TUI footer check (`? for shortcuts` vs `esc to cancel`) | `supported` | `1.5.1` | `docs/PITFALLS.md` | Goal 2.2, Goal 4 | `AgyTranscriptTests.testPaneClassifyIdleAndBusy` |
| `AG-SES-03` | `agy` | `Session` | `create` | ACP `session/new` (or `session/load`) via long-running `agy acp` process | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_agy-channels.md §2` | Goal 2.2, Goal 4 | `TriBackendAdapterTests.testAgyBackendAdapterLifecycleAndApprovals` |
| `AG-SES-04` | `agy` | `Session` | `resume` | ACP `session/resume` with conversation ID (probed via presence flock) | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_integration-matrix.md §2` | Goal 2.2, Goal 4 | `TriBackendAdapterTests.testAgyBackendAdapterLifecycleAndApprovals` |
| `AG-SES-05` | `agy` | `Session` | `send` | ACP `session/prompt` with text string | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_agy-channels.md §2` | Goal 2.2, Goal 4 | `TriBackendAdapterTests.testAgyBackendAdapterLifecycleAndApprovals` |
| `AG-SES-06` | `agy` | `Session` | `steer` | ACP `session/prompt` submitted while turn is running (mid-turn append/steering) | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_integration-matrix.md §1` | Goal 2.2, Goal 4 | `SessionStreamingAndSteeringTests.testMidTurnSteeringDispatch` |
| `AG-SES-07` | `agy` | `Session` | `streaming` | Real-time `session/update` chunks emitting token and tool delta objects | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_agy-channels.md §2` | Goal 2.2, Goal 4 | `CanonicalMessageMappingTests.testAgyTranscriptLineDecoupledToolResultCorrelation_PIT_AG_07` |
| `AG-SES-08` | `agy` | `Session` | `readback` | ACP `session/prompt` stopReason result + completed planner response in `transcript.jsonl` | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_agy-transcript-and-state.md` | Goal 2.2, Goal 4 | `AgyTranscriptTests.testReplyAfterPicksFinalAnswerNotToolCall` |
| `AG-SES-09` | `agy` | `Session` | `interrupt` | Send SIGINT or cancel notification to ACP session | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_agy-channels.md §2` | Goal 2.2, Goal 4 | `SessionStreamingAndSteeringTests.testInterruptActiveTurn` |
| `AG-SES-10` | `agy` | `Session` | `approvals` | ACP `session/request_permission` notification forwarded to UI; decision returned | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_agy-sessions-permissions.md` | Goal 2.2, Goal 4 | `TriBackendAdapterTests.testAgyBackendAdapterLifecycleAndApprovals` |
| `AG-SES-11` | `agy` | `Session` | `model-select` | Dynamic in-session switch via ACP `session/set_config_option` (from `configOptions`) | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_integration-matrix.md §1` | Goal 2.2, Goal 7 | `ConversationDetailsTests.testModelMutationCommandGeneration` |
| `AG-SES-12` | `agy` | `Session` | `permission-mode` | ACP initialize configuration / `--dangerously-skip-permissions` flag on startup | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_agy-sessions-permissions.md` | Goal 2.2, Goal 7 | `ConversationDetailsTests.testModeMutationCommandGenerationAndExecution` |
| `AG-SES-13` | `agy` | `Session` | `receipts` | ACP `session/prompt` response acknowledgment + stopReason confirmation | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_integration-matrix.md §1` | Goal 2.2, Goal 4 | `TriBackendAdapterTests.testAgyBackendAdapterLifecycleAndApprovals` |
| `AG-SES-14` | `agy` | `Session` | `history-backfill` | Tail and parse `transcript.jsonl` from session directory upon reconnect | `untested` | `1.5.1` | `antigravity-cli/2026-11-05_agy-transcript-and-state.md` | Goal 2.2, Goal 4 | `AgyTranscriptTests.testTranscriptParseWithSkippedIndexAndTornLastLine` |
| `AG-SES-15` | `agy` | `Session` | `cross-machine` | Client dispatches to session's host Pharos node over mesh; host node drives local agy ACP stdio and streams canonical events back (uniform path per RFC-006 §1) | `untested` | `1.5.1` | `GOAL.md Added 13:36` | Goal 1, Goal 4 | `BackendIntegrationTests.testAgyRealAcpProcessIntegration` |
| `AG-SES-16` | `agy` | `Session` | `project-cwd` | Spawn `agy acp` with `currentDirectory` set to registered project path | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_agy-channels.md §2` | Goal 2.2, Goal 4 | `TriBackendAdapterTests.testAgyBackendAdapterLifecycleAndApprovals` |
| `AG-SES-17` | `agy` | `Session` | `avatars-identity` | Deterministic avatar seed computed from memberID + conversationId | `supported` | `1.5.1` | `GOAL.md Added 11:47` | Goal 6 | `AvatarTests.testDeterministicSeedGeneration` |
| `AG-THD-01` | `agy` | `Thread` | `discover/list` | Pharos Mesh room member roster. Human is an implicit, invisible participant of every thread by default (RFC-006 §1; never in roster, always receives, default reply target) | `supported` | `1.5.1` | `Sources/PharosRuntime/MeshBroker.swift` | Goal 2.2, Goal 5 | `ThreadChatAndReceiptTests.testImplicitHumanParticipantInvariant` |
| `AG-THD-02` | `agy` | `Thread` | `live-status` | Member presence broadcast via broker mesh + presence flock liveness | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_integration-matrix.md §2` | Goal 2.2, Goal 5 | `ThreadChatAndReceiptTests.testImplicitHumanParticipantInvariant` |
| `AG-THD-03` | `agy` | `Thread` | `create` | Pharos `thread create --members <list>` creates durable mesh room (human auto-participates implicitly without joining) | `supported` | `1.5.1` | `Sources/PharosRuntime/CLI.swift` | Goal 2.2, Goal 5 | `ThreadChatAndReceiptTests.testImplicitHumanParticipantInvariant` |
| `AG-THD-04` | `agy` | `Thread` | `resume` | Member rejoins mesh room on broker startup using conversation ID | `supported` | `1.5.1` | `Sources/PharosRuntime/MeshBroker.swift` | Goal 2.2, Goal 5 | `MemberModelTests.testSwitchModelLocal` |
| `AG-THD-05` | `agy` | `Thread` | `send` | Durable mailbox dispatches message via ACP `session/prompt` (tmux fallback) | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_integration-matrix.md §3` | Goal 2.2, Goal 5 | `ThreadChatAndReceiptTests.testPlainChatBubbleInvariant` |
| `AG-THD-06` | `agy` | `Thread` | `steer` | N/A: Thread delivery queues next prompt; mid-turn steering is not used in Thread roster | `unsupported` | `1.5.1` | `GOAL.md Added 13:36` | Goal 5 | `ThreadChatAndReceiptTests.testPlainChatBubbleInvariant` |
| `AG-THD-07` | `agy` | `Thread` | `streaming` | N/A: Thread roster delivers completed messages upon turn finish; token streaming not required | `unsupported` | `1.5.1` | `GOAL.md Added 13:36` | Goal 5 | `ThreadChatAndReceiptTests.testPlainChatBubbleInvariant` |
| `AG-THD-08` | `agy` | `Thread` | `readback` | Extracts final assistant response upon ACP stopReason / transcript write; posts to thread | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_integration-matrix.md §3` | Goal 2.2, Goal 5 | `ThreadChatAndReceiptTests.testPlainChatBubbleInvariant` |
| `AG-THD-09` | `agy` | `Thread` | `interrupt` | Cancel signal dispatched to member's ACP session | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_agy-channels.md §2` | Goal 2.2, Goal 5 | `SessionStreamingAndSteeringTests.testInterruptActiveTurn` |
| `AG-THD-10` | `agy` | `Thread` | `approvals` | `needs_human` event forwarded from ACP permission request into thread timeline | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_integration-matrix.md §3` | Goal 2.2, Goal 5 | `SessionStreamingAndSteeringTests.testInteractiveApprovalWaterfall` |
| `AG-THD-11` | `agy` | `Thread` | `model-select` | Dynamic model switch applied via ACP `session/set_config_option` | `supported` | `1.5.1` | `antigravity-cli/2026-11-05_integration-matrix.md §1` | Goal 2.2, Goal 5 | `TriBackendAdapterTests.testCapabilityRegistryRetrievalAndDegradation` |
| `AG-THD-12` | `agy` | `Thread` | `permission-mode` | Member mode tracked in LightRelay; applied to underlying member session | `supported` | `1.5.1` | `Sources/PharosRuntime/LightCommands.swift` | Goal 2.2, Goal 5 | `TriBackendAdapterTests.testAgyBackendAdapterLifecycleAndApprovals` |
| `AG-THD-13` | `agy` | `Thread` | `receipts` | 4-stage delivery receipt: `pending` -> `delivered` -> `consumed` -> `unverifiedFallback` | `supported` | `1.5.1` | `GOAL.md Added 13:36` | Goal 2.2, Goal 5 | `ThreadChatAndReceiptTests.testMultiAgentDeliveryReceiptStateTransitions` |
| `AG-THD-14` | `agy` | `Thread` | `history-backfill` | Mesh room durable mailbox log backfill on join/reconnect | `untested` | `1.5.1` | `Sources/PharosRuntime/MeshBroker.swift` | Goal 2.2, Goal 5 | `AgyTranscriptTests.testTranscriptParseWithSkippedIndexAndTornLastLine` |
| `AG-THD-15` | `agy` | `Thread` | `cross-machine` | Mesh packet sent to remote host Pharos node; remote node executes ACP `session/prompt` | `untested` | `1.5.1` | `GOAL.md Added 13:36` | Goal 5 | `BackendIntegrationTests.testAgyRealAcpProcessIntegration` |
| `AG-THD-16` | `agy` | `Thread` | `project-cwd` | Thread bound to registered project workspace path across all roster members | `supported` | `1.5.1` | `Sources/PharosRuntime/ProjectStore.swift` | Goal 5 | `TriBackendAdapterTests.testAgyBackendAdapterLifecycleAndApprovals` |
| `AG-THD-17` | `agy` | `Thread` | `avatars-identity` | Sender avatar seed + member name rendered in thread message bubble | `supported` | `1.5.1` | `GOAL.md Added 11:47` | Goal 5, Goal 6 | `ThreadChatAndReceiptTests.testPlainChatBubbleInvariant` |

---

### 3.3 DeepSeek Harness (`dsh 0.2.1-rc.5`) — `planned-rust`

| Row ID | Backend | Path | Feature | Mechanism | Status | Researched Version | Evidence | Pharos Task ID | Test That Will Prove It |
|---|---|---|---|---|---|---|---|---|---|
| `DS-SES-01` | `dsh` | `Session` | `discover/list` | Uncompressed projection cache `*.json` or web `POST /api/session/list` | `untested` | `0.2.1-rc.5` | `dsh-web/2026-11-05_pharos-mapping.md §1.1, §2` | Goal 2.3, Goal 4 | `TriBackendAdapterTests.testDshBackendAdapterStartupParsingAndLifecycle` |
| `DS-SES-02` | `dsh` | `Session` | `live-status` | `session/list` row `.running`, `turn/start`/`end` in `session/follow`, or `$events` `api-session/status` | `supported` | `0.2.1-rc.5` | `dsh-web/2026-11-05_pharos-mapping.md §1.1, §2` | Goal 2.3, Goal 4 | `TriBackendAdapterTests.testDshBackendAdapterStartupParsingAndLifecycle` |
| `DS-SES-03` | `dsh` | `Session` | `create` | Spawns `dsh --profile web --no-open --port 0 --host 127.0.0.1` in tmux; parses stdout URL token; `/connect` cookie; `POST /api/session/create` | `supported` | `0.2.1-rc.5` | `dsh-web/2026-11-05_lifecycle-auth.md §1-2` | Goal 2.3, Goal 4 | `LiveAcceptanceTests.test01_DshLiveSessionPathAcceptance` |
| `DS-SES-04` | `dsh` | `Session` | `resume` | Re-attaches to persistent web Host in tmux via `session/follow` or `session/prompt` (single flock per session) | `supported` | `0.2.1-rc.5` | `dsh-web/2026-11-05_pharos-mapping.md §1.1` | Goal 2.3, Goal 4 | `TriBackendAdapterTests.testDshBackendAdapterStartupParsingAndLifecycle` |
| `DS-SES-05` | `dsh` | `Session` | `send` | `POST /api/session/prompt` (`mode: "queue"`) carrying authority-bound session cookie | `supported` | `0.2.1-rc.5` | `dsh-web/2026-11-05_rpc-methods.md §3` | Goal 2.3, Goal 4 | `LiveAcceptanceTests.test01_DshLiveSessionPathAcceptance` |
| `DS-SES-06` | `dsh` | `Session` | `steer` | `POST /api/session/prompt` (`mode: "steer"`) injects mid-turn steering message consumed at next turn step | `supported` | `0.2.1-rc.5` | `dsh-web/2026-11-05_rpc-methods.md §3` | Goal 2.3, Goal 4 | `LiveAcceptanceTests.test01_DshLiveSessionPathAcceptance` |
| `DS-SES-07` | `dsh` | `Session` | `streaming` | Real-time WebSocket mux stream on `/api/remote.mux` (`session/follow` with `assistantStream: true`) | `supported` | `0.2.1-rc.5` | `dsh-web/2026-11-05_mux-protocol.md §3` | Goal 2.3, Goal 4 | `LiveAcceptanceTests.test01_DshLiveSessionPathAcceptance` |
| `DS-SES-08` | `dsh` | `Session` | `readback` | Durable turn reply read back from `session/follow` event (`assistant/message`) or `turn/end` | `supported` | `0.2.1-rc.5` | `dsh-web/2026-11-05_pharos-mapping.md §1.2` | Goal 2.3, Goal 4 | `LiveAcceptanceTests.test01_DshLiveSessionPathAcceptance` |
| `DS-SES-09` | `dsh` | `Session` | `interrupt` | `POST /api/session/cancel` with `{sessionId}` (`session/control` is a read-only projection stream) | `supported` | `0.2.1-rc.5` | `dsh-web/2026-11-05_pharos-mapping.md §1.7, §2` | Goal 2.3, Goal 4 | `LiveAcceptanceTests.test01_DshLiveSessionPathAcceptance` |
| `DS-SES-10` | `dsh` | `Session` | `approvals` | `$events` mux stream receives `approval/request` waterfall; answered via `POST /api/$events/result` | `supported` | `0.2.1-rc.5` | `dsh-web/2026-11-05_pharos-mapping.md §1.4, §2` | Goal 2.3, Goal 4 | `CanonicalMessageMappingTests.testDshApprovalRequestQuestionnaireAndPermission` |
| `DS-SES-11` | `dsh` | `Session` | `model-select` | `POST /api/session/selectModel` with `{sessionId, provider, model}`; durable audit in `model/selection` | `supported` | `0.2.1-rc.5` | `dsh-web/2026-11-05_pharos-mapping.md §1.6, §2` | Goal 2.3, Goal 7 | `ConversationDetailsTests.testModelMutationCommandGeneration` |
| `DS-SES-12` | `dsh` | `Session` | `permission-mode` | `POST /api/commands/execute` with `line: "/permission <preset>"` or profile config patch | `supported` | `0.2.1-rc.5` | `dsh-web/2026-11-05_pharos-mapping.md §1.6` | Goal 2.3, Goal 7 | `ConversationDetailsTests.testModeMutationCommandGenerationAndExecution` |
| `DS-SES-13` | `dsh` | `Session` | `receipts` | Admission receipt via `session/prompt` response `{accepted: true, requestId}`; durable via `user/message.source.rpcId` | `supported` | `0.2.1-rc.5` | `dsh-web/2026-11-05_pharos-mapping.md §1.2, §1.7` | Goal 2.3, Goal 4 | `LiveAcceptanceTests.test01_DshLiveSessionPathAcceptance` |
| `DS-SES-14` | `dsh` | `Session` | `history-backfill` | `session/follow` snapshot (last 50 messages) + gap backfill via `POST /api/session/page` + projection cache `*.json` | `untested` | `0.2.1-rc.5` | `dsh-web/2026-11-05_pharos-mapping.md §1.2, §3.4` | Goal 2.3, Goal 4 | `TriBackendAdapterTests.testDshBackendAdapterStartupParsingAndLifecycle` |
| `DS-SES-15` | `dsh` | `Session` | `cross-machine` | Client dispatches to session's host Pharos node over mesh; host node drives local dsh web Host via HTTP/WS and streams canonical events back (uniform path per RFC-006 §1) | `untested` | `0.2.1-rc.5` | `GOAL.md Added 13:36` | Goal 1, Goal 4 | `BackendIntegrationTests.testDshRealWebHostIntegration` |
| `DS-SES-16` | `dsh` | `Session` | `project-cwd` | Single-writer `workspace.json` registered via `workspace/create` + `workspace/follow` baseline frame | `supported` | `0.2.1-rc.5` | `dsh-web/2026-11-05_pharos-mapping.md §2` | Goal 2.3, Goal 4 | `TriBackendAdapterTests.testDshBackendAdapterStartupParsingAndLifecycle` |
| `DS-SES-17` | `dsh` | `Session` | `avatars-identity` | Deterministic avatar seed computed from memberID + dsh `agent.session.id` | `supported` | `0.2.1-rc.5` | `GOAL.md Added 11:47` | Goal 6 | `AvatarTests.testDeterministicSeedGeneration` |
| `DS-SES-18` | `dsh` | `Session` | `daemon-failure-recovery` | Surface explicit `backendUnreachable` when web Host HTTP/WS unreachable; never silently drop | `supported` | `0.2.1-rc.5` | `GOAL.md Added 16:18` | Goal 2.3, Goal 4 | `LiveAcceptanceTests.test01_DshLiveSessionPathAcceptance` |
| `DS-THD-01` | `dsh` | `Thread` | `discover/list` | Pharos Mesh room member roster. Human is an implicit, invisible participant of every thread by default (RFC-006 §1; never in roster, always receives, default reply target) | `supported` | `0.2.1-rc.5` | `Sources/PharosRuntime/MeshBroker.swift` | Goal 2.3, Goal 5 | `ThreadChatAndReceiptTests.testImplicitHumanParticipantInvariant` |
| `DS-THD-02` | `dsh` | `Thread` | `live-status` | Member presence broadcast via broker mesh + Runtime driver registration | `supported` | `0.2.1-rc.5` | `antigravity-cli/2026-11-05_dsh-plugin-adapter.md §2` | Goal 2.3, Goal 5 | `ThreadChatAndReceiptTests.testImplicitHumanParticipantInvariant` |
| `DS-THD-03` | `dsh` | `Thread` | `create` | Pharos `thread create --members <list>` creates durable mesh room (human auto-participates implicitly without joining) | `supported` | `0.2.1-rc.5` | `Sources/PharosRuntime/CLI.swift` | Goal 2.3, Goal 5 | `ThreadChatAndReceiptTests.testImplicitHumanParticipantInvariant` |
| `DS-THD-04` | `dsh` | `Thread` | `resume` | `dsh-plugin-pharos` reconnects to Runtime socket and re-registers session binding | `supported` | `0.2.1-rc.5` | `antigravity-cli/2026-11-05_dsh-plugin-adapter.md §2` | Goal 2.3, Goal 5 | `AgentAdapterTests.testHostRuntimeRoutesGenericAdapterMethodsOverPrivateSocket` |
| `DS-THD-05` | `dsh` | `Thread` | `send` | `dsh-plugin-pharos` executes closed `delivery.poll -> agent.followup() -> delivery.ack` loop (PIT-DS-05) | `supported` | `0.2.1-rc.5` | `antigravity-cli/2026-11-05_dsh-plugin-adapter.md §3` | Goal 2.3, Goal 5 | `LiveAcceptanceTests.test02_DshLiveThreadPathAcceptance` |
| `DS-THD-06` | `dsh` | `Thread` | `steer` | N/A: Thread delivery queues prompt; mid-turn steering is not used in Thread roster | `unsupported` | `0.2.1-rc.5` | `GOAL.md Added 13:36` | Goal 5 | `ThreadChatAndReceiptTests.testPlainChatBubbleInvariant` |
| `DS-THD-07` | `dsh` | `Thread` | `streaming` | N/A: Thread roster delivers completed messages upon turn finish; token streaming not required | `unsupported` | `0.2.1-rc.5` | `GOAL.md Added 13:36` | Goal 5 | `ThreadChatAndReceiptTests.testPlainChatBubbleInvariant` |
| `DS-THD-08` | `dsh` | `Thread` | `readback` | Plugin `handleDeliveryPoll` injects thread message into agent conversation and acknowledges consumption | `supported` | `0.2.1-rc.5` | `antigravity-cli/2026-11-05_dsh-plugin-adapter.md §2` | Goal 2.3, Goal 5 | `LiveAcceptanceTests.test02_DshLiveThreadPathAcceptance` |
| `DS-THD-09` | `dsh` | `Thread` | `interrupt` | Cancel/abort via Cordis container lifecycle event | `supported` | `0.2.1-rc.5` | `antigravity-cli/2026-11-05_dsh-runtime.md` | Goal 2.3, Goal 5 | `SessionStreamingAndSteeringTests.testInterruptActiveTurn` |
| `DS-THD-10` | `dsh` | `Thread` | `approvals` | Plugin listens to `approval/asked`, handoff via `achat hook dsh` -> `needs_human` thread event | `supported` | `0.2.1-rc.5` | `antigravity-cli/2026-11-05_dsh-plugin-adapter.md §2` | Goal 2.3, Goal 5 | `SessionStreamingAndSteeringTests.testInteractiveApprovalWaterfall` |
| `DS-THD-11` | `dsh` | `Thread` | `model-select` | Applied via Cordis agent configuration | `partial` | `0.2.1-rc.5` | `antigravity-cli/2026-11-05_dsh-runtime.md` | Goal 2.3, Goal 5 | `TriBackendAdapterTests.testCapabilityRegistryRetrievalAndDegradation` |
| `DS-THD-12` | `dsh` | `Thread` | `permission-mode` | Member mode tracked in LightRelay; applied to member context | `supported` | `0.2.1-rc.5` | `Sources/PharosRuntime/LightCommands.swift` | Goal 2.3, Goal 5 | `TriBackendAdapterTests.testDshBackendAdapterStartupParsingAndLifecycle` |
| `DS-THD-13` | `dsh` | `Thread` | `receipts` | 4-phase `delivery.ack` loop (`accepted` -> `injected` -> `consumed` -> `completed`) driven by `dsh-plugin-pharos` | `supported` | `0.2.1-rc.5` | `antigravity-cli/2026-11-05_dsh-plugin-adapter.md §3` | Goal 2.3, Goal 5 | `LiveAcceptanceTests.test02_DshLiveThreadPathAcceptance` |
| `DS-THD-14` | `dsh` | `Thread` | `history-backfill` | Mesh room durable mailbox log backfill on join/reconnect | `untested` | `0.2.1-rc.5` | `Sources/PharosRuntime/MeshBroker.swift` | Goal 2.3, Goal 5 | `TriBackendAdapterTests.testDshBackendAdapterStartupParsingAndLifecycle` |
| `DS-THD-15` | `dsh` | `Thread` | `cross-machine` | Mesh packet sent to remote host Pharos node; remote node delivers to local dsh plugin | `untested` | `0.2.1-rc.5` | `GOAL.md Added 13:36` | Goal 5 | `BackendIntegrationTests.testDshRealWebHostIntegration` |
| `DS-THD-16` | `dsh` | `Thread` | `project-cwd` | Single-writer `workspace.json` registered via host node | `supported` | `0.2.1-rc.5` | `antigravity-cli/2026-11-05_integration-matrix.md §4` | Goal 5 | `TriBackendAdapterTests.testDshBackendAdapterStartupParsingAndLifecycle` |
| `DS-THD-17` | `dsh` | `Thread` | `avatars-identity` | Sender avatar seed + member name rendered in thread message bubble | `supported` | `0.2.1-rc.5` | `GOAL.md Added 11:47` | Goal 5, Goal 6 | `ThreadChatAndReceiptTests.testPlainChatBubbleInvariant` |

### 3.4 Grokbot webhook member (`grokbot` / nick `Pharos`) — `planned-rust`

| Row ID | Backend | Path | Feature | Mechanism | Status | Researched Version | Evidence | Pharos Task ID | Test That Will Prove It |
|---|---|---|---|---|---|---|---|---|---|
| `GB-THD-01` | `grokbot` | `Thread` | `send` | Directed `@Pharos`/`grokbot` → Runtime `delivery.submit-member` → `GrokbotThreadBridge` | `supported` | `2026-11-10` | `internal/evidence/2026-11-10_grokbot-member-summary.md` | Goal 5 | `GrokbotThreadBridgeTests.testWebhookSuccessIsInjectedNotReplied` |
| `GB-THD-02` | `grokbot` | `Thread` | `wake` | POST ID-only `thread-mention` to human-proxy webhook (`Authorization: Bearer`) | `supported` | `2026-11-10` | `internal/evidence/2026-11-10_grokbot-member-e2e.log` | Goal 5 | `GrokbotMemberLiveTests.testRealGrokbotThreadMentionReplyWhenEnabled` |
| `GB-THD-03` | `grokbot` | `Thread` | `receipts` | Honest states: webhook 2xx=`injected`; `thread reply`/`replyOnce`=`completed`; 45m=`failed` | `supported` | `2026-11-10` | `internal/evidence/2026-11-10_grokbot-unit.log` | Goal 5 | `GrokbotThreadBridgeTests.testWebhookSuccessIsInjectedNotReplied` |
| `GB-THD-04` | `grokbot` | `Thread` | `readback` | `pharos-mesh thread read --thread` JSON context for SSH proxy | `supported` | `2026-11-10` | `docs/agents/grokbot/threads/2026-11-10_protocol.md` | Goal 5 | `GrokbotMemberLiveTests.testRealGrokbotThreadMentionReplyWhenEnabled` |
| `GB-THD-05` | `grokbot` | `Thread` | `reply` | `pharos-mesh thread reply --as grokbot --text-file` → product `replyOnce` | `supported` | `2026-11-10` | `internal/evidence/2026-11-10_grokbot-member-e2e.log` | Goal 5 | `GrokbotMemberLiveTests.testRealGrokbotThreadMentionReplyWhenEnabled` |

---

## 4. Consolidated Pitfalls Cross-Reference

Every pitfall uncovered in the three research archives is indexed below and mapped to the affected checklist rows. All entries are deduplicated and synchronized with `docs/PITFALLS.md`:

| Pitfall ID | CLI & Version | Title / Symptom | Affected Matrix Rows | Workaround / Mitigation in Pharos |
|---|---|---|---|---|
| `PIT-CX-01` | `codex-cli 0.166.0` | In-session model switch unsupported | `CX-SES-11`, `CX-THD-11` | Graceful restart fallback: sends `/quit`, awaits process termination, revives session via `codex resume <id> -m <model>`. |
| `PIT-CX-02` | `codex-cli 0.166.0` | Rollout creation deferred until first prompt in standalone TUI | `CX-SES-04` | Launch sends opening handshake message to trigger rollout creation, then resolves session ID. |
| `PIT-CX-03` | `codex-cli 0.166.0` | WebSocket-over-UDS framing requirement (raw JSONL fails) | `CX-SES-01`–`16`, `CX-THD-05` | Direct WebSocket-over-UDS connection (`WebSocketUDS`) with HTTP/1.1 Upgrade and RFC 6455 masking. |
| `PIT-CX-04` | `codex-cli 0.166.0` | Multi-client subscription isolation on `thread/start` | `CX-SES-02`, `CX-SES-07` | Secondary clients explicitly call `thread/resume` to register their connection ID into `ThreadManager` subscriber set. |
| `PIT-CX-05` | `codex-cli 0.166.0` | Immediate `thread/resume` failure on empty threads | `CX-SES-04` | Defer secondary attachment until first turn completes and rollout record flushes to disk. |
| `PIT-CX-06` | `codex-cli 0.166.0` | First-response-wins approval race across multiple subscribers | `CX-SES-10`, `CX-THD-10` | Pharos acts as single-lease `ApprovalBroker` per thread; secondary clients observe read-only. |
| `PIT-CX-07` | `codex-cli 0.166.0` | Memory-only approval state (`waitingOnApproval`) | `CX-SES-02`, `CX-SES-10` | Track approval state via live daemon subscription (`thread/status/changed`), never filesystem polling. |
| `PIT-CX-08` | `codex-cli 0.166.0` | Lack of monotonic notification sequences or replay | `CX-SES-07`, `CX-SES-14` | On reconnect, reconcile durable state via `thread/turns/list` and `thread/items/list`. |
| `PIT-CX-09` | `codex-cli 0.166.0` | ChatGPT.app uses private stdio; no attachable socket | All Codex rows | Do not attempt to attach to ChatGPT.app. Connect solely to shared daemon control socket. |
| `PIT-CX-10` | `codex-cli 0.166.0` | `thread/list` filters empty threads without preview | `CX-SES-01` | Use `thread/loaded/list` for active threads; populate list locally after `thread/start`. |
| `PIT-CX-11` | `codex-cli 0.166.0` | `thread/shellCommand` runs unsandboxed without approvals | `CX-SES-10`, `CX-SES-12` | Never expose `thread/shellCommand` as generic command channel; use standard `turn/start`. |
| `PIT-CX-12` | `codex-cli 0.166.0` | `ipc.sock` is private desktop IPC, not app-server | All Codex rows | Never send JSON-RPC to `~/.codex/ipc/ipc.sock`. |
| `PIT-CX-13` | `codex-cli 0.166.0` | Multi-process writer lock collision on same `CODEX_HOME` | `CX-SES-03`, `CX-SES-04` | All Pharos clients share single app-server daemon connection rather than launching multiple app-servers. |
| `PIT-AG-01` | `agy 1.5.1` | No local injection channel for active TUI sessions | `AG-SES-05`, `AG-SES-06` | Primary path is `agy acp` (stdio JSON-RPC); TUI is read-only Attached; tmux keystrokes are external fallback. |
| `PIT-AG-02` | `agy 1.5.1` | Stale presence locks persist after process crash | `AG-SES-01`, `AG-THD-02` | Test liveness using non-blocking `flock(LOCK_EX | LOCK_NB)`: `BlockingIOError` = alive; success = stale. |
| `PIT-AG-03` | `agy 1.5.1` | Headless print mode auto-denies permissioned tools | `AG-SES-10`, `AG-SES-12` | Headless modes are OUT of M3. Interactive sessions use `agy acp` with `session/request_permission`. |
| `PIT-AG-04` | `agy 1.5.1` | Flag parsing: `-p` consumes next argument if paired improperly | All agy rows | Format CLI flags as `--print=""` and pair `--input-format` with `--output-format`. |
| `PIT-AG-05` | `agy 1.5.1` | Transcript `created_at` records write time, not turn start | `AG-SES-08`, `AG-THD-08` | Infer turn start from `USER_INPUT`; infer completion from final `PLANNER_RESPONSE` without tool calls. |
| `PIT-AG-06` | `agy 1.5.1` | TUI footer prompt classification (`>` is echoed) | `AG-SES-02` | Check for active footer `? for shortcuts` (idle) vs `esc to cancel` (busy). |
| `PIT-DS-01` | `dsh 0.2.1-rc.5` | Exclusive session writer lock (`session.lock`) | `DS-SES-04` | Never spawn secondary headless process to attach to active session; use in-process plugin or web API. |
| `PIT-DS-02` | `dsh 0.2.1-rc.5` | Headless `--json` is commit-point projection with truncations | All dsh rows | Headless modes are OUT of M3. UI chat uses web API follow stream; Threads uses in-process plugin. |
| `PIT-DS-03` | `dsh 0.2.1-rc.5` | Web API startup token printed once to stdout, not on disk | `DS-SES-03`, `DS-SES-05` | Pharos spawns `dsh web --no-open` in tmux; captures token into volatile memory only (never logged). |
| `PIT-DS-04` | `dsh 0.2.1-rc.5` | `dsh <profile> --help` writes `cordis.yml` to profile root | All dsh rows | Avoid running `--help` in sandboxes; inspect bundled manifests directly. |
| `PIT-DS-05` | `dsh 0.2.1-rc.5` | `pollIntervalMs: 0` disables proactive idle followup | `DS-THD-05` | Thread delivery loop driven by Runtime socket `delivery.poll` -> `agent.followup()` -> `delivery.ack`. |
| `PIT-DS-06` | `dsh 0.2.1-rc.5` | Compressed session logs (`*.v4.jsonl.zstd`) cannot be tailed | `DS-SES-01`, `DS-SES-14` | Read session list and metadata from uncompressed projection cache (`*.json`). |
| `PIT-DS-07` | `dsh 0.2.1-rc.5` | API cookie and mux socket coupled lifecycle (socket close immediately invalidates cookie with 401) | `DS-SES-03`, `DS-SES-04`, `DS-SES-05`, `DS-SES-07` | Retain token in volatile memory; discard expired cookie and perform fresh `GET /connect` to obtain new cookie and spawn new socket. |
| `PIT-DS-08` | `dsh 0.2.1-rc.5` | `interactions=none` hangs approval requests indefinitely without timeout | `DS-SES-10` | Connect with `interactions=answer` and maintain `$events` stream; answer or reject pending requests. |
| `PIT-DS-09` | `dsh 0.2.1-rc.5` | Approvals use `$events` waterfall and `POST /api/$events/result` (not `approval/*` or `userQuestions/answer`) | `DS-SES-10` | Route approvals through `$events` waterfall and resolve via `POST /api/$events/result`. |
| `PIT-DS-10` | `dsh 0.2.1-rc.5` | `session/control` is a read-only projection stream (not interrupt/model-switch) | `DS-SES-09`, `DS-SES-11` | Interruption uses `POST /api/session/cancel`; model switching uses `POST /api/session/selectModel`. |
| `PIT-DS-11` | `dsh 0.2.1-rc.5` | `session/follow` lacks resume cursor (reconnection requires new snapshot and `session/page`) | `DS-SES-07`, `DS-SES-14` | Track highest durable `seq`; on reconnect consume snapshot and backfill missing sequence gaps with `session/page`. |
| `PIT-DS-12` | `dsh 0.2.1-rc.5` | Duplicate `streamId` closes entire mux WebSocket (code 1008) | `DS-SES-07` | Generate UUIDs for stream IDs; track active stream IDs and cancel old stream before re-opening. |
| `PIT-DS-13` | `dsh 0.2.1-rc.5` | `printUrl:false` makes web Host unattachable with no CLI override | `DS-SES-03` | Enforce `printUrl:true` in Pharos-managed profile configuration; verify stdout URL line. |
| `PIT-DS-14` | `dsh 0.2.1-rc.5` | `--port 0` assigns OS port discoverable only in stdout URL line | `DS-SES-03` | Parse dynamically bound port from `dsh web: http://127.0.0.1:<port>/?token=...` on startup. |
| `PIT-DS-15` | `dsh 0.2.1-rc.5` | `SIGINT` exits with code 130 instead of graceful shutdown | `DS-SES-03`, `DS-SES-04` | Always terminate Host using `SIGTERM` (exit 0) and avoid `C-c` in tmux pane. |
| `PIT-CX-14` | `codex-cli 0.166.0` | Commentary phase and reasoning items omitted from SQLite preview index | `CX-SES-08`, `CX-SES-14` | Translate full rollout event stream rather than SQLite preview summaries; raw flags preserved in `rawVendorPayload`. |
| `PIT-AG-07` | `agy 1.5.1` | Tool results decoupled from tool calls across separate transcript journal steps | `AG-SES-08`, `AG-THD-08` | Adapter maintains in-flight tool correlation map by `tool_call_id` to assemble complete `CanonicalToolResult`. |
| `PIT-DS-16` | `dsh 0.2.1-rc.5` | `tool/call` arguments encoded as JSON-stringified payloads rather than structured objects | `DS-SES-08`, `DS-SES-10` | Adapter performs secondary JSON decoding on `arguments`, preserving raw unparsed string in `CanonicalToolCall.rawArguments`. |

---

## 5. Message Model Translation & Semantic Loss Matrix

> [!NOTE]
> Per user decision (Added 2026-11-05 15:00), the Rich Canonical Message Model (`CanonicalTurn`, `CanonicalStep`, `CanonicalBlock`) applies **EXCLUSIVELY to SESSIONS (1:1 direct chat)**.
> In **THREADS (Group Chat Roster)**, messages route directly over the mesh mailbox as plain chat bubbles (`ClientThreadMessage`); agents return only their final committed text with zero intermediate thinking, tool, or step events.

The table below specifies how each backend's wire objects translate into the Pharos Canonical Session Message Model (`docs/MESSAGE-MODEL.md`), detailing fidelity, semantic loss, unmapped gaps, and preservation mechanisms.

| Backend & Version | Wire Entity | Canonical Target Entity | Translation Mechanism | Fidelity | Loss / Unmapped Gaps | Workaround & Preservation |
|---|---|---|---|---|---|---|
| **dsh 0.2.1-rc.5** | `turn/start` / `turn/end` | `CanonicalTurn` | Maps turn number and termination reason (`reason.kind`) | 100% | None | Raw `reason` object preserved in `CanonicalTurn.rawVendorPayload`. |
| **dsh 0.2.1-rc.5** | `step/start` / `step/end` | `CanonicalStep` | Direct mapping of step sequence | 100% | None | Preserved in `CanonicalStep`. |
| **dsh 0.2.1-rc.5** | `assistant-stream` `text-delta` | `CanonicalStreamingDelta` (`.textDelta`) | Real-time token streaming to chat bubble | 100% | None | Ephemeral streaming presentation. |
| **dsh 0.2.1-rc.5** | `assistant-stream` `reasoning-delta` | `CanonicalStreamingDelta` (`.reasoningDelta`) | Real-time reasoning animation | 100% | None | Ephemeral streaming presentation. |
| **dsh 0.2.1-rc.5** | `assistant/message.content[text]` | `CanonicalBlock.assistantText` | Committed text block | 100% | None | Canonical committed text block. |
| **dsh 0.2.1-rc.5** | `assistant/message.content[reasoning]` | `CanonicalBlock.reasoning` | Committed thought block | 100% | None | Canonical committed reasoning block. |
| **dsh 0.2.1-rc.5** | `tool/call` + `tool/result` | `CanonicalBlock.toolCall` + `toolResult` | Correlated via `callId` | 99% | Arguments transmitted as stringified JSON | Secondary JSON parse into `[String: JSONValue]`; raw string in `rawArguments` (PIT-DS-16). |
| **dsh 0.2.1-rc.5** | `$events` `approval/request` | `CanonicalApprovalRequest` (`.toolPermission`) | Waterfall event mapped to modal approval | 100% | None | Resolved via `POST /api/$events/result`. |
| **dsh 0.2.1-rc.5** | `$events` `user-questions/request` | `CanonicalApprovalRequest` (`.structuredQuestionnaire`) | Multi-select questions mapped to interactive form | 100% | None | `intent` (e.g. `plan-review`) directly mapped. |
| **dsh 0.2.1-rc.5** | `projections.values` | `ClientSessionSummary` | Session title, cwd, model metadata | 98% | Custom projections unmapped in UI | Preserved in `ClientSessionSummary.rawVendorPayload`. |
| **Codex 0.166.0** | `turn/started` / `turn/completed` | `CanonicalTurn` | Maps turn ID and completion status | 100% | None | Failure details mapped to `CanonicalError`. |
| **Codex 0.166.0** | `item/agentMessage/delta` | `CanonicalStreamingDelta` (`.textDelta`) | Live text delta stream | 100% | None | Live bubble stream. |
| **Codex 0.166.0** | `item/reasoning/*Delta` | `CanonicalStreamingDelta` (`.reasoningDelta`) | Live reasoning delta stream | 100% | None | Live reasoning stream. |
| **Codex 0.166.0** | `item/completed` (`agentMessage`) | `CanonicalBlock.assistantText` | Committed text block | 98% | `phase` flag (`commentary` vs `final_answer`) | Phase flag preserved in `rawVendorPayload` (PIT-CX-14). |
| **Codex 0.166.0** | `item/completed` (`reasoning`) | `CanonicalBlock.reasoning` | Maps `content` and `summary` | 100% | None | `summary` mapped to optional reasoning header. |
| **Codex 0.166.0** | `item/completed` (`commandExecution`) | `CanonicalBlock.terminalCommand` | Maps command, cwd, exit code, stdout/stderr | 100% | None | Complete terminal card presentation. |
| **Codex 0.166.0** | `item/completed` (`fileChange`) | `CanonicalBlock.filePatch` | Maps file path, patch kind, and diff | 100% | None | Integrated diff presentation. |
| **Codex 0.166.0** | `thread/status/changed` (`waitingOnApproval`) | `CanonicalApprovalRequest` | Approval activeFlag generates modal request | 95% | Memory-only; lacks wire sequence number | Synthetic ID generated; bound to single `ApprovalBroker` lease. |
| **agy 1.5.1** | `session/prompt` (ACP) | `CanonicalTurn` | Prompt lifecycle maps to turn bounds | 100% | None | Turn status resolved via prompt stopReason. |
| **agy 1.5.1** | `session/update` (ACP) | `CanonicalStreamingDelta` | Streaming progress and content chunk | 100% | None | Ephemeral streaming presentation. |
| **agy 1.5.1** | `transcript.jsonl` (`USER_INPUT`) | `CanonicalBlock.userText` | Raw user prompt string | 100% | None | Canonical user block. |
| **agy 1.5.1** | `transcript.jsonl` (`PLANNER_RESPONSE`) | `CanonicalBlock.assistantText` + `reasoning` | Separates `content` from `thinking` | 100% | None | Distinct text and reasoning blocks. |
| **agy 1.5.1** | `transcript.jsonl` (`tool_calls[]`) | `CanonicalBlock.toolCall` + `toolResult` | Correlates tool call with subsequent observation | 95% | Tool results decouple across transcript lines | Adapter tracks in-flight call IDs to merge results into complete block (PIT-AG-07). |
| **agy 1.5.1** | `session/request_permission` | `CanonicalApprovalRequest` (`.toolPermission`) | ACP permission request mapped to modal | 100% | None | Decision returned via ACP JSON-RPC response. |
