---
summary: 旧版群聊 Thread core/API 的实现契约和证据；目标模型已改为 Channel 加真实子级 Thread，迁移尚待执行。
---

# Threads core and API contract

**2026-11-17 design amendment (target, not yet implemented):** Collaboration now means a Channel main stream plus real child Threads. `@` selects recipients independently of destination. The [Channel + Thread design](2026-11-17_channel-thread-design.md) and [implementation plan](superpowers/plans/2026-11-17-channel-thread-implementation.md) govern this migration. Older group-level “Thread” examples below describe the v0.1 contract; they do not describe new child Threads or prove migration completion.


## Scope and architecture

This pass implements the Threads core and Rust HTTP server. It reuses the completed Sessions API boundary; it does not change web/Swift clients, install hooks, or change Pharos CLI source. Existing CLI joining/replying remains the Agent interface. GitHub integration and remote credential delivery are separate work.

```text
Agent → existing Pharos CLI → durable Thread message and target records
                                      ↓
                       shared Session service → ACP/native → Agent
```

A member belongs to a Thread; its binding identifies the host, provider and actual Pharos Session. Multiple Threads can bind the same Session, which shares context and serializes sends. Independent context requires independent Sessions. API Thread names and existing room UUID aliases resolve to the same records; delivery snapshots retain immutable room IDs.

## Enrollment and bindings

`POST /api/v1/threads/{thread}/members/{member}/join` accepts:

```json
{"nick":"Agent","kind":"codex","sessionId":"existing-pharos-session"}
```

`sessionId` is optional. With it, validate the known Session before atomically storing membership, binding and a short-lived capability. Without it, return `deliveryStatus: pending_binding` and `canReceiveDirectPush: false`. A local binding returns `bound` and makes the member eligible for direct dispatch; this flag is not evidence that its transport is alive or a particular provider passed acceptance. A remote binding reports `unsupported_remote_host`. The result includes `memberToken`, `expiresInSeconds: 3600` and the optional binding/version. Token values must not enter messages or logs.

Membership conflicts are 409; invalid identities are 400; an unknown Session is 404 with no partial enrollment. Concurrent joins have one winner. `human` is implicit and cannot enroll as an Agent or bind an Agent Session.

When server Bearer authentication is enabled, scoped member routes authenticate the exact same decoded Thread/member identities as their Axum handlers. Percent encoding is decoded once: spaces, Unicode, encoded `@` and literal percent sequences retain their identities. A member token does not become an administrator credential, and malformed or wrong-identity paths fail closed.

Existing binding routes remain:

- `GET /threads/{thread}/bindings` and `GET /bindings/{member}`.
- `PUT /bindings/{member}` with `{"sessionId":"..."}`.
- `DELETE /bindings/{member}`.

All paths above are under `/api/v1`. Production reads/writes the SQLite binding table used by delivery claims. An identical PUT preserves its epoch, pending messages and capabilities. A changed binding advances its epoch, invalidates old pending deliveries and revokes old tokens. Epochs do not reset after removal. Reconciliation cannot reactivate an old delivery against a new binding. Binding mutation is serialized with relevant Session dispatch.

Binding mutation and member hooks also share a canonical `(Thread, member)` identity guard, including room-name/UUID aliases. Mutations acquire current/target Session dispatch guards first, then recheck the binding snapshot after acquiring the identity guard; if it changed while waiting, retry guard acquisition against the current Sessions. A hook holds the identity stable through application and rechecks credentials after waiting. No mutation may hold that identity guard while waiting for an Agent turn, because that turn can synchronously report a hook.

A DELETE for an unbound pair returns 404 **without revoking enrollment credentials**. `POST /threads/{thread}/members/{member}/leave` is a soft leave: remove its binding, revoke capabilities and cancel definitely-unsent messages while keeping immutable chat history and ambiguous sends. The member can join again under a newer binding epoch.

`GET /threads/{thread}/join-prompt?memberId=...` returns a copyable invitation and `requiresAdminEnrollment: true`. Its base address comes from explicit `baseUrl`, then `PHAROS_PUBLIC_BASE_URL`, then the server's published `<data-dir>/public-base-url`; fake/unpublished mode retains the host-local default. The generator preserves a reverse-proxy path prefix, encodes each route segment, and accepts only HTTP(S) URLs without userinfo, query or fragment. Invalid bases return 400 without echoing them. The invitation explains administrator enrollment, scoped token use and the Session binding requirement; it does not imply anonymous joining or remote push acceptance.

## Message delivery and wake

Human messages use `POST /threads/{thread}/messages`; Agent replies use the existing authorized `POST /threads/{thread}/reply` or `pharos thread reply`. The Agent runtime needs that existing CLI on PATH. API registration does not install a CLI or acquire another application's Session.

Message/reply references must identify an existing message in the same Thread. A foreign or missing `replyToMessageId` is rejected with 400 before committing a message or delivery. Read-side preview lookups also require the same Thread; a malformed historical cross-Thread reference is retained in storage without expanding the other group's author/text.

For `/reply`, an `idempotencyKey` covers normalized member, text, optional `messageId` and explicit target IDs (trimmed, sorted, deduplicated). Exact retries return the original reply without dispatching again; changing any of those inputs returns 409. An omitted parent is fingerprinted as omitted, so an exact retry cannot silently attach to a newer message. **Receipt migration:** old records contain only member/text hashes. On retry, compare against the original stored reply's explicit parent and targets; only a matching request upgrades the receipt and returns that original reply. Otherwise return 409 and require inspection of the stored reply. Do not invent a new key or resend a model task to resolve that uncertainty. A missing original message also fails closed.

Explicit targets must be enrolled. Ambiguous short mentions are rejected; use an exact member ID or `@all`. In a multi-member group an undirected message is transcript-only; a direct human/sole-Agent conversation selects its sole Agent. A bound-member roster is included with delivered context so an Agent can address another member precisely.

Persist a message and per-target delivery snapshots together. Idle/live connections receive origin-tagged body text; busy, archived or human-blocked Sessions retain pending work. A closed/disconnected Session is restored through its owner and provider capability using the same native ID. Existing Sessions code owns process observations and pre-send recovery. It is never replaced with a new empty conversation or a group-specific provider runtime.

Wake reply capability issuance is tied to the exact durable in-flight attempt and its Session, host, provider and binding version. Verification against the current binding and token insertion share an immediate SQLite transaction. If a persistence client rebinds while Session revival is awaited, the old wake cannot mint a replacement binding's token; it fails before publishing a capability file or submitting the body. Generic administrator token issuance remains an explicit operation on the current member. A subsequent binding change revokes previously issued tokens in its existing transaction.

SQLite transactions also arbitrate independent store processes: a duplicate send commits one message/chain/target, and competing claims admit one winner. A regression kills the actual winner before completion, then invokes startup recovery from another process and checks that the record becomes `uncertain` without a new claim. The retained [process evidence](../internal/evidence/2026-11-17_threads-core-api/process-persistence-current/result.json) includes distinct worker PIDs and its SQLite database. This verifies core persistence, not multiple concurrently running production servers: startup recovery assumes the previous backend has stopped, and these checks do not establish distributed runtime ownership or native-provider recovery.

`POST /threads/{thread}/members/{member}/wake` processes the member's existing pending records and returns actual delivery records. It neither creates a synthetic message nor replays uncertain work. With no pending work it does not start an empty turn; explicit Session revival remains available through the existing Sessions API.

Provider completion/idle, connection restoration and exited-session reports trigger replay. The event listener dispatches independently of long turns and reconciles pending work after lag. Approval/question lookup failures defer sending. If a local reply capability cannot be delivered out of band, fail before sending the body.

Startup enumerates pending work once per Session and reuses that Session's ordered replay path across its groups. Enumeration and atomic claim use the same original message insertion order; a later reconciliation timestamp does not move an older unsent message behind newer work. This avoids needing another event merely to correct scheduling order. A Session with an uncertain item retains its later pending work; only independently eligible Sessions progress. Busy/archived/human-blocked Sessions still wait for their eligibility events.

Delivery states are evidence boundaries:

| State | Meaning |
| --- | --- |
| `pending` | Definitely not yet submitted; waiting for eligibility/claim. |
| `in_flight` | Claimed, request outcome not yet reconciled. |
| `stored` | Provider accepted the body; no consumption/reply proof yet. |
| `consumed` | Explicit member acknowledgement or correlated reply. |
| `uncertain` | A send might have happened; no blind retry. |
| `failed` | Known pre-dispatch failure or an invalidated target. |

`GET /threads/{thread}/deliveries` optionally filters `state`. An administrator uses `POST /deliveries/{message}/{member}/reconcile` with `state: pending|consumed|failed` after checking the original work. The response separates requested `resolution` from the actual resulting `state` and `delivery`. Resolving a blocking unknown send lets later pending work progress. Error text alone, including “not connected”, cannot establish a pre-send failure.

Normal Session output never becomes a Thread reply automatically. An Agent's explicit CLI/API reply is correlated to the original message and passes the same automatic-chain counter. Shell arguments in delivered reply instructions are quoted as data.

Automatic replies inherit only their referenced message's persisted same-Thread chain. A legacy/unlinked parent cannot borrow the group's latest human chain; retain the reply with `missing_origin_chain` and create no automatic delivery. An unknown or foreign chain identity cannot change or expose another group's counter/state. A new explicit human message still starts its own independent chain. Returned chain origins identify the actual human/external root, not the latest automatic reply.

`POST /threads/{thread}/reply` adds `automaticDelivery: {admission, queuedTargets, reason, chain}`. Admission is `queued`, `partial`, `stopped` or `not_queued`: it describes which target records were created, not provider acceptance or consumption. `partial` preserves the admitted subset and explains the stopped remainder; `stopped` retains chat history with no new target records. `not_queued` means no records and no recorded automatic-stop reason (for example transcript-only/unbound targets). Per-message reasons are stored atomically with the message; exact retries return the original result without recreating deliveries, even after a later human starts a new chain.

Administrators can read the same durable result after restart with `GET /threads/{thread}/messages/{messageId}/admission`; member tokens cannot use that administrator endpoint. `queuedTargets` refers to originally admitted records, whose current execution states are queried through `/deliveries`. The optional `chain` is the current same-Thread ledger record and its counters can advance with later valid replies; its origin remains the actual root. Old messages without recorded admission reasons return no invented reason. Immediate wholly/partially stopped outcomes use existing `delivery_rejected`/`delivery_mixed` receipt values rather than pending; web/Swift rendering remains outside this pass.

## Hook reports and native events

Use the existing administrator endpoint `POST /sessions/{session}/hooks`, or the new member-scoped endpoint:

`POST /threads/{thread}/members/{member}/hooks`

```json
{
  "bindingVersion": 1,
  "event": "Stop",
  "eventId": "stable-source-event-id",
  "sequence": 42,
  "provider": "exact-session-agentType",
  "nativeId": "actual-native-id"
}
```

A member uses `X-Pharos-Member-Token`; it can report only for its bound identity. `bindingVersion`, `eventId` and `sequence` are required here. Provider/native ID are optional additional checks and must exactly match when present. An unbound or stale binding returns 409. Administrative reports retain compatibility with unsequenced input until that Session opts into ordering.

`GET /threads/{thread}/members/{member}/hooks` returns `{sessionId, bindingVersion, lastReceipt}`. Read this cursor to recover a producer's counter. **Sequence is monotonic per Session across all its groups**, not per Thread or per process restart. Use one coordinated producer/counter; do not assign a newer sequence to an old observation merely to overcome a conflict.

Receipts persist the event ID, sequence, body hash and `pending|applied|failed` application state, not the report body or credentials. Exact retries return a duplicate receipt without applying the event again; stale sequence, reused event ID with different input, and unsequenced reports after opt-in return 409. A crash between durable receipt and Session application remains pending; it is not automatically replayed. Reconcile against actual Session/native state and submit a newer truthful observation when appropriate.

| Event examples | Session status |
| --- | --- |
| `working`, `turn_start`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse` | working |
| `Stop`, `idle`, `turn_complete`, `SessionStart`, `resume` | idle |
| `PermissionRequest`, `needs_human` | needsHuman |
| `SessionEnd`, `exit`, `stopped` | stopped |
| `disconnected`, `StopFailure`, `unknown` | unknown |

Unknown events, including a child Agent event that cannot describe its parent, are rejected. Hook application has a separate lock from turn dispatch so synchronous callbacks cannot deadlock behind the turn they are reporting.

Hooks are observations, not proof of liveness, read receipts or permission decisions. SIGKILL cannot run an exit hook; native process/connection observation and owner recovery still apply. No hooks are automatically installed by this pass. Archived Sessions suppress automatic Thread sending; ordinary process exit remains recoverable when pending work exists.

## SuperAgent and the human board

`GET/PUT /threads/{thread}/superagent` retains modes `none|builtin|grokbot`. Builtin mode requires an existing bound Agent member. An unbound Grok Bot can be registered but reports pending binding, not online. Session/host values must match the member binding. Connection status is derived from the actual binding and Session; caller-supplied `status: connected` does not make it connected. Changing any coordinator identity field (mode, member, Session or host), including replacing the Session under the same member name, is rejected while the previous coordinator has in-flight/uncertain deliveries. The durable setter checks unresolved work and the current binding snapshot in the same SQLite write transaction as the configuration update, so core callers and competing processes cannot bypass the HTTP guard. Identical configuration remains idempotent, and explicit reconciliation permits the later switch without copying old work.

Production `POST /threads/{thread}/superagent/dispatch` now sends a durable human objective to that configured Agent:

```json
{"objective":"Inspect the change and coordinate a review","maxAutomaticDeliveries":6}
```

Optional `tasks` become message content. `Idempotency-Key` is supported. `maxAutomaticDeliveries` is a finite per-target automatic-delivery budget (1–32, default 6); the human's initial targeted delivery does not spend it. Retries cannot silently change a budget. The actual Agent decides how to delegate by ordinary scoped Thread replies; a server-created round-robin task list is not a SuperAgent.

The response is `{threadId, memberId, sessionId, messageId, status: stored, maxAutomaticDeliveries}`. This is storage/dispatch acknowledgement, not execution or completion. **API migration:** production no longer returns fabricated `summaryMessageId`, `roundsExecuted` or task completion; legacy `maxRounds` is rejected in favor of `maxAutomaticDeliveries`. Web/Swift migration is deliberately outside this pass. Explicit fake-mode historical orchestration is not production evidence.

Native approvals/questions raised during a Thread turn are projected to that delivery's originating group board, deduplicated by source interaction ID. Another group sharing the Session keeps pending work without copying the interaction. Real resolved events close corresponding cards; expiry/withdrawal preserves a blocked, unavailable interaction and records no decision. Existing approval/question APIs remain the only decision path. Generic board CRUD remains available for administrators; ordinary progress is not automatically made a human task.

## Migration and acceptance limits

On first real startup, import valid legacy `thread-bindings.json` into the same SQLite database. Existing SQLite bindings win. Mark the import in that transaction, retain the JSON file, and ignore it on later startups so removed bindings do not reappear. A corrupt initial import fails closed and preserves its bytes; unknown-room legacy entries require reconciliation rather than silently creating groups or discarding data. Fake-mode JSON storage remains separate.

The capability boundary remains the trusted local macOS user. Existing delivery token files retain their 300-second TTL; expired/revoked credentials fail explicitly, and a long task may need authorized capability renewal. There is no new unlimited credential or background renewal mechanism. Remote host token transport remains explicitly unsupported. Same-UID process isolation and native hook emission/installation are not established by these API tests.

Local reply-token publication uses a unique staging file opened exclusively with mode `0600` from creation, flushes it, then atomically renames it to the existing CLI-compatible path. It does not use or follow the historical fixed `.token.tmp` path; concurrent publishers cannot truncate each other's staging files. On a publication error, fail before provider body submission and remove only the staging file created by that publisher. These filesystem guarantees do not change the trusted-same-UID boundary or token lifetime.

Evidence is indexed in [the Threads handoff](handoff-threads.md). The actual loopback audit distinguishes positive SQLite effects from guarded/no-provider routes. Simulated-adapter tests establish the core integration contracts, not fresh acceptance of every real provider. The user approved the bounded OpenCode probe; both actual startup attempts failed before Session creation because this execution surface denies the process identity inspection required by the shared Sessions supervisor, including after approved escalation. No model turn or real Agent reply was submitted. The handoff provides the same approved test's ordinary-Terminal entry point; provider acceptance remains open.

Primary research: [Claude Stop and lifecycle hooks](https://code.claude.com/docs/en/hooks), [ACP v1 session setup and load capability](https://agentclientprotocol.com/protocol/v1/session-setup), and [ACP prompt-turn completion](https://agentclientprotocol.com/protocol/v1/prompt-turn). Their protocol semantics do not establish installed provider/version behavior.
