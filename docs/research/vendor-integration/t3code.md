---
summary: Use T3 Code as a functional reference for provider identity, capability-gated ACP access, single-writer ownership and authenticated transcript routing; its GUI stack is not a TUI dependency.
---

# T3 Code (pingdotgg/t3code) — headless session reference

Session 读取、attach、恢复、发送及 T3 / Orca 对照统一维护在 [Session access quirks](../../providers/session-access-quirks.md)；本页旧日期的厂商资料不代表新版 TUI 已逐家验收。

## Execution-record reference — 2026-12-07

Source-only comparison pinned to T3 Code `5860bfcc94085d5f1496f85ad251960f8606aa6e` and Orca `0b057ff6612dcc0b774f0a1792efab41d106ba8f`; neither revision was executed for this review. Provider capabilities and earlier live evidence remain separately scoped.

- T3's [adapter event contract](https://github.com/pingdotgg/t3code/blob/5860bfcc94085d5f1496f85ad251960f8606aa6e/packages/provider-core/src/server/ProviderAdapter.ts) distinguishes provider sessions, threads, turns, messages, turn items and runtime requests; its [record model](https://github.com/pingdotgg/t3code/blob/5860bfcc94085d5f1496f85ad251960f8606aa6e/packages/contracts/src/orchestrationV2.ts) retains provider IDs and typed reasoning, tool and approval items. Command output has transient deltas and a final item update. T3's [ACP documentation](https://github.com/pingdotgg/t3code/blob/5860bfcc94085d5f1496f85ad251960f8606aa6e/docs/user/providers-acp.md) describes v2 preview negotiation with v1 fallback and native-session import only when advertised by the agent.
- T3's [incremental timeline projection](https://github.com/pingdotgg/t3code/blob/5860bfcc94085d5f1496f85ad251960f8606aa6e/apps/web/src/hooks/useIncrementalTimelineEntries.ts) reuses previous projections when inputs permit; its [timeline](https://github.com/pingdotgg/t3code/blob/5860bfcc94085d5f1496f85ad251960f8606aa6e/apps/web/src/components/chat/MessagesTimeline.tsx) uses a virtualized list and scroll anchoring. These are source observations, not a measured TUI performance result.
- Orca's [history adoption](https://github.com/stablyai/orca/blob/0b057ff6612dcc0b774f0a1792efab41d106ba8f/src/main/native-chat/conversation-adoption/structured-agent-session-history-adoption.ts) checks native identity, account/home and competing ownership; [resume eligibility](https://github.com/stablyai/orca/blob/0b057ff6612dcc0b774f0a1792efab41d106ba8f/src/main/native-chat/agent-session-wire/recovery/structured-agent-session-resume-eligibility.ts) does not auto-respawn solely from a released saved record. Its [stream merger](https://github.com/stablyai/orca/blob/0b057ff6612dcc0b774f0a1792efab41d106ba8f/src/shared/native-chat/transcript/streaming/native-chat-merge.ts) indexes stable message IDs and resolves source precedence; its [projection cache](https://github.com/stablyai/orca/blob/0b057ff6612dcc0b774f0a1792efab41d106ba8f/src/renderer/src/components/native-chat/conversation/projection/use-native-chat-transcript-projection.ts) is scoped to agent/session and releases old rows on rebinding.

For Pharos, preserve provider/native identities and typed ordered parts, reconcile provisional streaming state against terminal records, and invalidate cached layout on identity, content, width or fold changes. Unknown ownership and absent provider fields remain unknown. The [Session event model](../../providers/session-event-model.md) records the project contract; this comparison does not imply live-provider equivalence or independent deployment validation.

## Session access reference — 2026-12-06

Current source inspected at `7d1122630c5b51c93545e9148fba67d10a8d4769`. T3 Code and Orca are functional references for provider access, historical Session identity and local/direct/relay routing. Their GUI stack is not a Pharos TUI dependency or a terminal layout template. The older runtime review below remains dated separately.

- `AgentSessionImporter.ts` binds an imported Session to its provider instance, native ID or path, and working directory. Import writes a T3 projection; it does not prove a read-only attachment to an already-running vendor CLI. Pharos must keep the original provider identity and source when opening a discovered Session.
- `AcpSessionRuntime.ts` probes advertised capabilities and separates loading or resuming an existing Session from creating one and sending a prompt. ACP load may start an Agent and replay history. Reading history must not silently load, resume or create a writer.
- `CodexAdapterV2.ts` handles active-writer conflicts. A discovered transcript does not grant control over its originating runtime; an unknown external writer must not be taken over.
- `threadHistoryPaging.ts` bounds projected history by turns, items and encoded bytes. Earlier-history requests are explicit. This does not establish that the initial provider import is incremental.
- `threadTranscriptHttp.ts` uses a common transcript request with environment-specific connection and authorization inputs, including relay signing. A common view does not make local and relay permissions interchangeable.

Pharos keeps one Session view while the selected machine determines its authenticated route. The owner-local paged native Codex reader and live-only managed composer are under implementation; Server/LAN paging and external-native sending are separate capabilities. No fallback may turn unsupported history into a new empty Session.

Source files and SHA-256 receipts are retained in `internal/evidence/tui-reference-20261205/`, including the `session-access/` review. No upstream code was executed or copied into production.

Researched **2026-11-28**. T3 Code is **not** a coding-agent vendor; it is an open host that **owns provider processes** (Codex app-server, Claude CLI, Cursor, OpenCode, ACP agents, …) and exposes them to web/desktop/mobile clients. Use it as a **reference architecture** for Pharos Node’s ephemeral/headless runner ([ADR-0019](../../adr/0019-ephemeral-headless-members.md)), not as a dependency.

Snapshot: GitHub `pingdotgg/t3code` @ `ed54785` (2026-11-28), sparse read of `AGENTS.md`, `docs/internals/{00_glossary,01_architecture,03_providers}.md`, `docs/user/{remote-access,providers-acp}.md`, `apps/server/src/orchestration-v2/ProviderSessionManager.ts`, `Adapters/CodexAdapterV2.ts` / `ClaudeAdapterV2.ts`, `packages/provider-core/src/server/ProviderAdapter.ts`, plus recent PRs/issues on idle release, approvals, and binary replace.

## Summary (what matters for Pharos Node)

| Area | T3 Code behavior (verified in source/docs 2026-11-28) | Adopt for Pharos ephemeral runner? |
| --- | --- | --- |
| Ownership | Server owns provider processes, credentials stay on the environment; clients are remote controls | **Yes** — Node owns spawn/teardown; Server never shells vendors |
| Abstraction | `ProviderAdapterV2` + declared **capabilities**; orchestration never branches on provider names | **Yes** — capability flags on each vendor runner |
| Codex spawn | Shared `codex app-server` (JSON-RPC over stdio) per provider **instance**; many threads multiplexed; frames routed by native thread id | **Selective** — ok for Node-owned Codex instance; isolate `CODEX_HOME` per Channel/task class; unload thread when ephemeral finishes |
| Claude spawn | `supportsMultipleProviderThreadsPerSession: false` — one session ≈ one thread | **Yes** — one process per ephemeral task |
| Lifecycle | Thread (durable) ≠ Session (runtime). Idle release defaults **2 min** if native resume; **30 min** if not. Busy turns / pending background work / awaiting child delivery **block** release | **Partial** — ephemeral should **teardown on deliver** (stricter than T3 idle). Keep the “don’t kill while busy / pending approval / child awaiting delivery” guards |
| Resume | Native resume (`supportsNativeResume`) + preserved resume binding across idle reaping; explicit stop is destructive | **Resident path** — use for upgrade-to-resident. Ephemeral default: no resume after teardown |
| Streaming | Adapter emits structured turn items (text, tools, plans, errors); session manager projects to orchestration events / WS | **Yes** — map to progress card + status/context feeds |
| Approvals | Live-only callbacks; release/detach must **cancel** pending approvals (`not_resumable`); never fake permission modes | **Yes** — reject/teardown clears HITL; don’t leave stranded cards |
| Process death | Stream failure → fail turns → release session → next turn opens fresh process | **Yes** — recover/replace; mark task undelivered or retry once per ADR-0019 |
| Binary replace | Fingerprint binary (realpath/size/mtime/inode); reopen before reuse when replaced | **Yes** for long-lived Node shared Codex; less critical for one-shot ephemeral |
| Idle/shared policy | Shared Codex: per-thread `unloadIdleThread` while process stays; session-level idle release when all quiet | **Ephemeral:** unload/teardown when structured report accepted; don’t keep warm “fake online” members |
| Multi-provider | Dedicated adapters + generic ACP registry for third-party agents | **Yes** — mirror ADR-0019 vendor table + ACP fallback |

## Architecture sketch (T3)

```
Client (web/desktop/mobile)
    │  authenticated RPC / WebSocket
    ▼
apps/server  Orchestrator (pure commands → events)
    │  EventSink (commit) → EffectWorker (I/O)
    ▼
ProviderSessionManager  ←→  ProviderAdapterV2 (Codex / Claude / …)
    │
    ▼
Owned OS process (e.g. `codex app-server` stdio JSON-RPC)
```

- **Thread** = durable conversation (survives process death).
- **Session** = live provider runtime attached to one or more threads.
- **Turn** = one user→agent cycle; checkpoint/diff can settle after the provider turn ends.

Sources: `docs/internals/01_architecture.md`, `00_glossary.md`.

## Spawn / own provider processes

### Codex (shared app-server)

- Adapter capability: `supportsMultipleProviderThreadsPerSession: true`.
- Spawn path (`CodexAdapterV2`): resolve binary + launch args → `ChildProcessSpawner.spawn` → `effect-codex-app-server` client over stdio.
- **One app-server serves every Codex thread on that provider instance**; a protocol router maps frames to T3 thread ids via native `threadId` / env config.
- Env: optional private `CODEX_HOME`; strip ambient credentials the instance did not configure (`03_providers.md`).
- Initialize once; a second initialize on a live shared server is rejected — hung initialize fails the event stream so the manager releases and the next turn respawns.

### Claude (exclusive session)

- `supportsMultipleProviderThreadsPerSession: false` — session manager treats detach/release as ending that thread’s runtime.
- Native resume still true; idle release can preserve resume binding (PR #2125 pattern) so the next send recovers the same Claude conversation without a full cold start—unless the user explicitly stops.

### Generic ACP

- Third-party agents via ACP Registry / local ACP command; strict ACP compliance in the shared adapter; capabilities degrade when the agent lacks features (`docs/user/providers-acp.md`, `03_providers.md`).

## Session lifecycle (manager)

Constants in `ProviderSessionManager.ts` (read 2026-11-28):

- `DEFAULT_IDLE_TIMEOUT_MS = 2 * 60 * 1000` — providers with native resume.
- `NO_NATIVE_RESUME_IDLE_TIMEOUT_MS = 30 * 60 * 1000` — without resume, keep longer (lossy handoff otherwise).
- `releaseIfStillIdle` skips if `busyTurns` non-empty, idle generation changed, or pending background / delegated child `awaiting_delivery`.
- Shared sessions: `unloadIdleThread` drops a quiet thread from the shared process without killing siblings.
- Process exit: adapter fails the event stream → manager fails open turns → releases session → next open spawns fresh (PR #26188).
- Binary replace: fingerprint before reuse; reopen when disk binary changed even if PID still alive (PR #38578).
- Open-thread pin (emerging, PR #44696): keep session warm up to ~30 min while a client has the thread open; otherwise 2 min — relevant to resident UX, not ephemeral defaults.

## Streaming events

Adapters declare streaming capabilities (assistant text, reasoning, tool output, plan, message completed). Codex maps native app-server items into turn items (`approval_request`, tools, subagents, token usage, etc.). Session manager ingests and projects; clients subscribe to orchestration domain events rather than raw provider frames.

**Pharos mapping:** progress card fields (state, context %, recent tool calls) should come from the same structured stream Node already needs for ADR-0016 status/context — do not scrape TTY.

## Approvals

From Codex capabilities + manager behavior:

- `approvalsHaveNativeRequestIds: true`, `approvalCallbacksAreLiveOnly: true`.
- Pending approvals are released when the **session** is released/fails/detaches; incomplete cleanup on shared sessions was a real bug class (issues #21935, PR #33535).
- Policy (`03_providers.md`): **never emulate missing permission modes** by auto-answering in the host; only expose modes the provider enforces; every request must be declineable.

**Pharos mapping:** ephemeral mid-task HITL pauses the runner; Reject → teardown + cancel live approvals; Approve → new ephemeral with decision in brief (ADR-0019 §6). Do not keep a dead session’s approval card “pending”.

## Resume

- Capability `supportsNativeResume` drives idle timeout choice and recovery.
- Idle reaper should preserve resume binding; explicit stop remains destructive (PR #2125).
- Ephemeral Pharos tasks: **default no resume after success/teardown**. Optional upgrade to resident uses vendor resume (`--resume` / `thread/resume` / ACP session load) as already sketched in ADR-0019.

## Idle / shared process policy (adopt carefully)

| T3 | Pharos ephemeral recommendation |
| --- | --- |
| Keep shared Codex warm across many UI threads | Only share within one Node-owned Codex instance; **never** share across tenants/Channels without separate home/credentials |
| Idle-unload quiet threads | After structured report accepted → unload thread **and** prefer tearing down if no other Pharos tasks on that process |
| 2 min idle release | Task-complete teardown is stricter and matches “no fake online members” |
| Don’t release while busy / pending work | Keep these guards |
| Don’t release while approval live | Keep; cancel on teardown |

## Multi-provider abstraction (adopt)

From `03_providers.md` / `ProviderAdapter` capabilities:

1. Declare honest capabilities (fork, resume, multi-thread session, steering, subagents, approvals, streaming).
2. Orchestration/Node core reads **flags**, not `if vendor == "codex"`.
3. Health probes must stay **passive** (no MCP/login side effects).
4. Terminal settlement on every path: complete, interrupt, provider error, process exit.
5. Prove adapters with **replay fixtures** from real providers where possible.

## Headless host operation (T3 product)

- CLI/headless: `t3 up` / `t3 serve` / `t3 connect` keep agents on a machine without the desktop UI (`docs/user/remote-access.md`).
- Pharos analogue: Node worker already outbound-WSS to Server (ADR-0008); no need to embed T3.

## What not to copy blindly

- T3’s long-lived multi-client thread UX and 2–30 min warm idle — fights ADR-0019’s “用完即毁”.
- T3 Connect / multi-surface clients — out of scope for Server/Node ephemeral.
- Auto-approving tools to “make headless work” — forbidden by T3’s own provider rules and Pharos HITL.
- Assuming one shared global `codex app-server` for the whole machine — isolate by instance/`CODEX_HOME` for Channel safety.

## Sources (2026-11-28)

| Source | Use |
| --- | --- |
| https://github.com/pingdotgg/t3code (`ed54785`) | Primary code + docs |
| `AGENTS.md` | Package roles, Codex app-server note |
| `docs/internals/01_architecture.md` | Ownership, event/outbox model |
| `docs/internals/03_providers.md` | Adapter policy, permissions, traps |
| `docs/internals/00_glossary.md` | Thread / session / turn vocabulary |
| `docs/user/remote-access.md` | Headless `t3 up` |
| `docs/user/providers-acp.md` | ACP registry agents |
| `ProviderSessionManager.ts` | Idle timeouts, unload, release guards |
| `CodexAdapterV2.ts` / `ClaudeAdapterV2.ts` | Shared vs exclusive, capabilities, spawn |
| PR #26188 | Process-kill recovery |
| PR #38578 | Binary fingerprint reopen |
| PR #2125 | Preserve resume across idle reaping |
| PR #33535 / issue #21935 | Approval cleanup on detach/cancel |
| PR #44696 | Open-thread idle pin (context only) |
| https://developers.openai.com/codex/sdk/#app-server | Upstream Codex app-server (also in [codex.md](codex.md)) |
