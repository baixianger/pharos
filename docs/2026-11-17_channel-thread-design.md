---
summary: 将现有群聊迁为 Channel，在其中增加真实 Thread；消息去向与 Agent 接收者独立，复用 Sessions 投递、恢复和权限机制，按阶段迁移全部调用方。
---

# Channel + Thread design

Status: target design for implementation, not shipped. This supersedes the collaboration naming in RFC-006, MESSAGE-MODEL and the earlier Threads core/API contract. Sessions and Machines retain their own ownership and acceptance gates.

## Decision and example

**Channel** is a persistent collaboration space with a main message stream and a people/Agent roster. **Thread** is one subject within exactly one Channel, with its own message stream. Both have stable opaque IDs; neither uses a display name as identity. A Channel can concern several Projects. There is no third Group/Topic product entity.

Example: Channel `Pharos development` contains general coordination. A human writes `@Builder please investigate the login bug`, then opens Thread `Login fails after restart`, assigns Builder, and continues there. Thread replies stay there. A later summary is posted to the main Channel only by an explicit action. A Thread may start without a parent message and need not become a task or Kanban card.

| Model considered | Decision |
| --- | --- |
| Only independent Threads | Rejected: general coordination and small bug discussions need different streams. |
| Channel as a folder for independent Threads, without messages | Rejected for this iteration: the requested Channel has a general conversation. |
| Channel main stream with child Threads | Selected: clear destination, familiar organization, shared membership boundary. |

Discord uses child discussions within a Channel, with inherited parent permissions and separate thread participation. Pharos adopts that distinction but does not copy servers, roles, private threads or the entire Discord permissions system. See the [official Threads specification](https://github.com/discord/discord-api-docs/blob/main/developers/topics/threads.mdx). Routing to coding Agents below is a Pharos decision, not a claim about Discord behavior.

## Ownership, identity and state

- Project: a GitHub repository, a local or remote folder, or a repository linked to its working folders. A Project may be associated with several Channels/Threads. Stable `projectIds` reference the existing Project registry. GitHub remote locators and directory locations qualified by `hostId + path` remain separate attributes. One Project may have locations on multiple machines; a remote-only folder without GitHub also qualifies. A bare path is not globally unique, and registration neither mounts a remote folder locally nor grants execution access. Existing `project_checkouts(host_device_id, project_id, checkout_path)`, keyed by `(host_device_id, project_id)`, supports one recorded location per host/project; same-host multiple worktrees are not claimed. An executing Session needs a verified local working directory on its owner host. This clarification adds no second Project entity, cloning or deployment workflow.
- Default resource association: when an Agent joins/enrolls with a verified Session, resolve its authoritative owner host and workspace path, reuse/register the existing `(hostId, path)` Project location and additively associate its stable projectId with the joined Channel/Thread. Manual associations add extra resources. Retries must not duplicate registry mappings/links. Use only known repository metadata; no clone, local/remote filesystem discovery or credential/network lookup. Missing/unbound workspace stays unknown. Preserve manual and prior automatic links across leave/rebind; removal is explicit. When the first child-specific automatic link would replace inherited parent links, preserve those already-visible associations as part of that additive operation.
- Channel: `{channelId, title, projectIds[], memberIds[], unreadCount, lastActivityAt}`. Existing room UUIDs become Channel IDs unchanged; titles can change without changing identity.
- Thread: `{threadId, channelId, title, rootMessageId?, projectIds[], participantIds[], defaultAssigneeMemberId?, status, unreadCount, lastActivityAt}`. `status` is `open` or `archived`. The parent never changes in the first version. Empty `projectIds` inherits the Channel's associations; nonempty values are an explicit association, not a workspace execution grant.
- Conversation destination: `ConversationRef = Channel { channel_id } | Thread { channel_id, thread_id }`, serialized as `{kind:"channel",channelId}` or `{kind:"thread",channelId,threadId}`. A Thread ID is globally unique, but requests also verify its parent.
- Shared lightweight `ChatMessage`: `{id, conversation, senderId, senderName, senderAvatarSeed?, text, timestamp, receipt, targetMemberIds[], replyTo?}`. Both streams use this DTO. Session rich turns, thinking, tools and approvals keep their existing model.
- `replyTo` refers to a message in the same conversation. A Thread's optional root references a main-stream message in its parent Channel; it is a link, not a copy or a second delivery. A second creation for the same non-null root returns the existing Thread only when the idempotency request matches, otherwise 409.
- Archiving a Thread stops new messages/wakes and definitely-unsent pending work. Reading and receipts remain available; explicit reopen is required. In-flight uncertainty is retained for reconciliation, not silently cancelled or replayed. Archiving does not end its Session.
- Channel removal is a soft tombstone cascading authorization/invalidation to children. No hard-delete UI or live database migration runs as part of planning.

## Destination and recipients are independent

`@` means who should receive a message; Channel/Thread means where the message is recorded. The API stores resolved `targetMemberIds`, not textual nickname guesses. Clients can render mention chips. Text containing a bare `@name` does not grant delivery authority. Explicit unknown or unavailable recipients return a validation error before a misleading successful send.

| Message | Recorded in | Automatic recipient |
| --- | --- | --- |
| Human Channel message, no target | Channel main stream | None; transcript only, even with one Agent present. |
| Human Channel message with explicit targets | Channel main stream | Exactly the eligible targeted Agents. |
| Human Thread message, no target, assignee configured | That Thread | Its eligible default assignee. |
| Human Thread message, no target, no assignee | That Thread | None; show unassigned state. |
| Thread message with explicit targets | That Thread | Explicit targets replace the default for this message. |
| Agent reply without explicit targets | Same conversation | Human-visible transcript; no implicit Agent-to-Agent handoff. |
| Agent reply explicitly targeting another Agent | Same conversation | Only with valid origin-chain provenance and remaining automatic budget. |

The human owner remains an implicit administrator of the personal application. Agent authorship must be verified by the scoped capability; a caller cannot label a human/API message as an Agent reply to acquire automatic-chain privileges. Existing automatic-chain budgets and human approval pauses remain authoritative. Neither a reply reference nor a Thread ID is an automatic-chain ID.

## Membership, bindings, inactive wake and hooks

- Channel membership is the access boundary. Child participation tracks assignment/following, not a private security boundary. A Channel member can read public child Threads; participation is required for a child binding/default assignment. A valid targeted Channel member can be enrolled as a child participant atomically before admission. No private Threads in this slice.
- Channel removal of a member revokes that member's Channel and child capabilities/bindings and prevents new child admission. Leaving a Thread removes only that participation and its binding. Requests recheck membership and binding epoch immediately before issuing credentials and submitting work.
- Every binding has an exact `ConversationRef`, member ID, Session/host/provider identity and monotonic binding epoch. No implicit fallback from a child binding to its parent's Session. Assignment requires an active eligible binding; loss of that binding leaves the Thread unassigned and does not pick another Agent.
- Create the child first, enroll/bind its Agent second, then set the default assignee with PATCH. Creation does not accept an assignee whose child binding cannot yet exist. The same actual Session may be explicitly bound to many Channels/Threads. This shares model context and serializes turns via the existing Sessions service. Separate context requires separate real Sessions; a new Thread never fabricates provider isolation.
- Inbound messages use the shared Sessions service and its supported ACP/native/provider adapters. Replies are explicit Pharos CLI/API messages. Ordinary final Session text is not automatically published to either stream.
- Inactive Agents resume via the existing owner-host/provider/native-ID path. Recovery preserves the same native identity. Unknown prior submission remains `uncertain`; only confirmed-unsent work can be retried. Nonlocal credential transport still reports unsupported until implemented and accepted separately.
- Hook reports carry verified Session identity and exact conversation attribution. Sequence is monotonic **per actual Session**, across all its conversations. Duplicate/stale callbacks cannot regress state; revoked bindings cannot publish state. `Stop` means a turn ended, not that the Agent process died. Hooks are not silently installed by this feature.
- SuperAgent remains an ordinary bound Agent receiving durable objectives. Channel configuration manages the space and can explicitly target a child; Thread objectives stay scoped there. There is no second scheduler and no invented server-side task completion.

### Codex native queue boundary (2026-12-06)

The current Channel/Thread wake ledger records delivery through `SessionService::send_message`; it does not yet route through Codex's external native queue. `stored` means provider accepted, while `consumed` requires an explicit reply/ack. An uncertain result must not be replayed automatically.

Codex 0.174 allocates a fresh submission ID on every enqueue, including repeated `clientUserMessageId` values. Any native queue integration must claim the scoped request durably before a single enqueue, preserve unknown outcomes across restart, and distinguish queued from processed. Neither successful queue/list nor a disappeared queue item proves consumption. Source identity, existing-daemon-only access and binding-epoch correlation remain required; real two-client disconnect/crash recovery is still unverified. Keep the versioned facts and acceptance gaps in [Session access quirks](providers/session-access-quirks.md#channel--thread-与-codex-原生队列的可靠性边界).

## Shared core and persistence

Rename the first-party `pharos-thread` crate to **`pharos-chat`**, with `SqliteChatStore`, `ChatError`, `ConversationRef`, Channel/Thread entities and one delivery engine. Channel/Thread HTTP handlers are thin scope adapters; do not duplicate binding, hook, wake, authentication or reconciliation state machines.

Use `channels`, `chat_threads`, `channel_memberships`, `thread_participants`, `chat_messages`, `channel_projects` and `thread_projects`. A message has `channel_id` and nullable `thread_id`, with a composite parent constraint for child messages. Shared operational tables use `chat_` names plus explicit conversation kind/ID: bindings, epochs, member tokens, deliveries, chains, send/reply idempotency and SuperAgent configuration. Existing GitHub repository subscriptions and Kanban cards belong to the Channel on migration; they may later explicitly reference a child Thread. The first slice does not build new GitHub automation.

Schema version **3** introduces the split. One shared migration entry point in `pharos-store-schema` is called by both chat-store and replica-store opens. It recognizes the shared v1/v2 schema and the chat store's supplemental migrations. It must work regardless of which store opens first and after reopening.

Migration preserves old room UUIDs as Channel IDs, message IDs/timestamps/order/reply references/targets, deleted membership, idempotency results, binding epochs, hook sequence and exact delivery identity/state. All existing messages become main Channel messages; no artificial child Thread is created. Old `thread_id` meaning a group becomes `channel_id`; real child `thread_id` starts empty. Old names survive only in explicit migrations, historical evidence, compatibility decoding of retained records, and vendor/native protocols. Existing uncertain/in-flight rows do not become pending. Migration must not reconstruct targets from today's roster.

Old outstanding credential files/reply instructions cannot be silently retargeted: migrated old capabilities are invalidated with a recorded migration reason; pending confirmed-unsent deliveries can receive fresh scope-exact credentials. Already-submitted work stays uncertain until explicit reconciliation; an expired/revoked old reply must fail visibly rather than post into a child. Persist old token/idempotency history for audit even when its capability is revoked.

Breaking deployment: update backend, CLI and both clients together while the service is stopped. Test on copied fixtures, back up the real database before any separately authorized live cutover, and refuse an older binary opening schema v3. The plan does not authorize a live cutover, deleting data, pushing or restarting a user's active app.

## API and CLI contract

Use `/api/v1/channels` for the old group-level surface and `/api/v1/channels/{channelId}/threads` for true children. The old root `/api/v1/threads` must return an explicit **410** upgrade response, never reinterpret an old group ID as a new child. No transparent write alias. Contracts version becomes **0.2.0** across first-party protocol/API/schema metadata; Sessions endpoint semantics are unchanged.

| Route relative to `/api/v1` | Purpose |
| --- | --- |
| `GET, POST /channels` | List/create; create `{title,projectIds,memberIds,idempotencyKey}` returns server-generated ID. |
| `GET, PATCH /channels/{c}` | Read/rename/update project associations. |
| `GET, POST /channels/{c}/messages` | Main stream only; send `{text,targetMemberIds,replyToMessageId?,idempotencyKey?}`. |
| `POST /channels/{c}/reply` | Verified Agent reply into the main stream. |
| `GET, POST /channels/{c}/threads` | List/create `{title,rootMessageId?,projectIds,idempotencyKey}`; assign through PATCH after binding. |
| `GET, PATCH /channels/{c}/threads/{t}` | Read/update title/projects/assignee/status. |
| `GET, POST /channels/{c}/threads/{t}/messages` | Child stream only, same send DTO. |
| `POST /channels/{c}/threads/{t}/reply` | Verified Agent reply into this child. |
| `POST /channels/{c}/threads/{t}/read-capabilities` | Explicit one-hour read-only child grant `{memberId}`; owner may grant to an active Channel member, parent member credential may grant only to itself. Returns `memberToken`, `permission: "read"`, exact `conversation` and `expiresInSeconds: 3600`. |
| Both conversation prefixes + member/binding/delivery/hook/admission suffixes | Scope-exact reuse of the existing operational endpoints; enumerate every existing suffix in the implementation's OpenAPI inventory. Child membership endpoints manage participation, constrained by parent membership. |
| `/channels/{c}/kanban`, `/channels/{c}/github-repos` | Existing group-level integrations renamed; preserve behavior. |

Approved amendment (2026-11-18): nonparticipants read public children through an explicitly issued exact-child grant. The parent token authenticates grant acquisition only; it remains invalid on ordinary child routes. The read grant permits GET child metadata, members and message history, without creating participation, Session bindings, cursors or wake deliveries. It cannot send/reply, acknowledge, hook, assign, bind or mint another grant. Exact-child revoke invalidates that child's grants; Channel revoke/leave invalidates that member's child grants durably, including after rejoin/reopen. Parent-token invalidation conservatively revokes the member's existing child read grants. Archived child history remains readable. Raw grants are returned once and must be stored privately; only hashes persist in SQLite.

Identifiers in URLs are decoded exactly once. Wrong parent, foreign reference and cross-conversation capability are rejected without data leakage; unauthorized reads do not reveal another Channel's existence. Idempotency is keyed by conversation, sender and key; same key with a different payload is 409. Thread creation root uniqueness is scoped to the parent Channel. Events become `channelUpdated`, `threadUpdated` and shared `chatMessageReceived`/delivery events carrying `conversation`. OpenAPI, JSON, authentication and clients move together.

CLI read grant: `pharos thread read-capability --channel <id> --thread <id> --as <member> --token-out /absolute/path/read.token` with `--owner-token-file` or the parent member `--token-file`. Read via `pharos thread read --channel <id> --thread <id> --token-file /absolute/path/read.token` (omit `--as`, which selects the participating member inbox). The CLI creates a new mode-0600 file, never overwrites one and removes `memberToken` from stdout.

Approved context amendment (2026-11-18): no proactive Thread-history injection. Expose CLI `thread recent` with configurable limit/zero-based offset and inclusive message-ID start; `thread read-all` for complete chronological snapshot pagination; and `thread summary` for on-demand AI compression with exact source/model provenance. All accept exact-child read authority without participation or execution. Recent windows are returned chronologically; without start offset skips backward from latest, with start it moves forward. Full reads never silently truncate at200. Agent restraint about full reads belongs to its skill, excluded here. The summary uses a separately configured compatible model with registry-injected caller credentials, bounded rolling fragments and bounded overview; it does not create a Session, mutate originals, publish a summary or run in the background. [CLI/API details](CLIENT-API.md#on-demand-thread-context-backendcli-2026-11-18).

CLI forms: `pharos channel read|send|reply|join|leave --channel <id>`; `pharos thread read|send|reply|join|leave --channel <id> --thread <id>`; child `create` and `list` use the parent Channel. Use private text/token files as today; never secret command arguments. Generated wake instructions use the correct command and both IDs for child replies. Old `thread` invocations missing `--channel` fail with a migration hint, not a name-based guess.

## Client effect and execution order

Navigation presents Channels with their child Threads. Main and child composers show the active destination; switching views cannot redirect an in-flight send or delayed reply. Channel and Thread share plain-message rendering and recipient selection. The thread header exposes assignment and open/archived state, one signal per state. Native provider `thread/*`, Rust `std::thread`, HITL channels and third-party DSH sources retain their own terminology.

Implementation order: schema/core → routing/recovery/auth/API → CLI/runtime → Web → Swift/bundled assets → end-to-end review and handoff. These are phases of one collaboration migration, not separate product rewrites. Existing Sessions and Machines WIP is input; preserve it. The old full-plan Goal was cleared. On2026-11-18 the user activated a replacement scoped to backend/API/CLI/core, with Web/Swift/ClientKit deferred; this preserves their unfinished work without making it a gate for current local backend completion. The [implementation plan](superpowers/plans/2026-11-17-channel-thread-implementation.md) records the40-item audit, current proof and separate external acceptance limits. Execute serially with one writer, retain artifacts and honor explicit stops and existing constraints. Do not run the historical CLI controller alongside a native Goal.

## Acceptance

Migration fixtures through both store entry points must preserve semantic records, including an uncertain delivery and revoked member, across crash/rollback/reopen. Prove main/child stream separation, parent authorization, assignment routing, binding epoch/capability checks, inactive recovery and shared-Session ordering. Exercise actual authenticated HTTP/CLI and stored rows. Web/Swift must select and send to both scopes with matching event attribution and synchronized assets.

Existing baseline: scoped Rust **361 pass**, WebCanvas **181 pass**, in `internal/evidence/2026-11-17_channel-thread-rename/`. These are pre-migration local tests, not new feature acceptance. Previous real-provider startup was denied before a model turn; cross-machine credential delivery remains unsupported. Those external acceptance items remain open even when all local tests pass.
