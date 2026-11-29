---
summary: Shared iOS/Web card catalog and UI design for Super Agent private chat, mapped to existing backend contracts and owner decisions of 2026-11-29.
---

# Super Agent cards — catalog and UI design

Research note for a **shared iOS and Web** card set in Super Agent private chat. Not an ADR. Backend contracts cited below are often marked `x-pharos-schema-status: incomplete`; several ADRs (0017, 0019–0023) are proposed or only partially landed. Do not treat this file as proof that a card or API is shipped.

**Skin kit对接:** local aisdkagents (213 AI components) ↔ Pharos surfaces — see [aisdkagents-pharos-mapping.md](./aisdkagents-pharos-mapping.md) (skin from catalog; wire Pharos APIs).

**Production sidebar (Pharos-owned structure + density):** [production-shell-style.md](./production-shell-style.md).

**Sources (repo, 2026-11-29):** `docs/adr/*` (0008, 0013–0017, 0019–0024; there is no ADR-0025), `contracts/openapi/server.json` and `node.json`, `rust/crates/pharos-hitl`, `pharos-chat` (human requests), `pharos-api` (kanban, Super Agent, native human), `pharos-agent-session` (ephemeral thread cards), `docs/desktop/design.md`, `docs/MESSAGE-MODEL.md`. Owner decisions from the 2026-11-29 Super Agent / Thread / attachments / computer-use discussion.

**Browser runtimes (Node defaults, official docs — not Playwright/Puppeteer as the product):**

| Runtime | Official | Role on a Node |
| --- | --- | --- |
| **ego(lite)** | [lite.ego.app](https://lite.ego.app/), docs: [product](https://lite.ego.app/document/en/docs/product-introduce), [ego-browser](https://lite.ego.app/document/en/docs/ego-browser), [Space](https://lite.ego.app/document/en/docs/space), [login handoff](https://lite.ego.app/article/login-handoff-browser-agents) | Visible Chromium on macOS/Windows that the human and the agent share. Agent drives it locally via the `ego-browser` Skill / `ego-browser nodejs`. One **Space** per task; human can watch, stop, or take over. `task.handOff()` pauses for login / 2FA / OAuth / payment / permission prompts; resume with `takeOverTaskSpace(id)` in the same Space. Snapshots use short refs (`@3`). Passwords and codes must never enter the model conversation. |
| **agent-browser** | [vercel-labs/agent-browser](https://github.com/vercel-labs/agent-browser), docs: [agent-browser.dev](https://agent-browser.dev/) | Headless-friendly Rust CLI for agents: `open` → `snapshot -i` (`@eN` refs) → act → re-snapshot. Optional `screenshot` / recording. Default engine is Chrome for Testing via a local CDP daemon; can attach to a running Chrome with `--cdp`. Skills via `agent-browser skills get core`. Use when a visible shared profile is not needed, or as a fallback where ego(lite) is not installed. |

Pharos does **not** currently wrap either tool. Node should treat them as the default computer-use browsers once `computer.use` is enabled (see §6).

## 1. Product rules that shape the catalog

- Super Agent chat is **pure text** except where a structured card is required (a human decision, a live remote action, or an entity the human should open).
- **Two Super Agent roles** (owner, 2026-11-29): **project assistant** (Channel / Thread orchestration, dispatch, Start discussion) and **personal assistant** (computer use on a user-enabled Node). Computer use is **off by default per Node**.
- Reply = Thread (Slack style, one level). Only humans and Super Agent create Threads or `@` new members; agents may `@` only existing Thread members. Start discussion is confirmed with a card, not silently.
- Kanban cards may be **embedded** in Super Agent chat as entity references.
- Attachments are one-shot transfers into `~/.pharos/inbox/`; messages carry a local path, not a file blob. No long-term attachment library in v1.
- ADR-0017 still describes Super Agent as one hosted instance **per Channel**. Private 1:1 chat plus a personal-assistant role are **not** in that ADR — a backend/API gap (org- or user-scoped Super Agent desk, not only `/channels/{channelId}/superagent`).

## 2. Card primitives

A small set of primitives. Every concrete card below maps to one (sometimes two) of these. Clients implement primitives once; kinds are styling + payload + allowed actions.

| Primitive | When | Layout (narrow iPhone first) | Default actions | States |
| --- | --- | --- | --- | --- |
| **Approval** | Binary or scoped allow/deny | Title, reason, target (tool / skill / node / file), optional risk line, stacked buttons | Primary allow, secondary deny; optional Once / This session / Always | `pending`, `resolved`, `expired`, `withdrawn` |
| **Choice** | Pick one (or few) options | Question + radio/checkbox list | Confirm; Cancel if optional | same |
| **Form** | Several fields or member/channel pickers | Title, editable fields, validation inline | Primary submit, secondary cancel | same |
| **Permission checklist** | Enable a capability that needs several OS or app grants | Title, machine name, one row per permission (name, why, status chip, deep-link button), overall enable state | Open system settings per row; Retry check; Enable (disabled until required rows are granted); Disable / Revoke | `incomplete`, `ready`, `enabled`, `revoked` |
| **Entity reference** | Point at a kanban task, session, thread, machine, routine | Compact row: type icon, title, status chip, subtitle (assignee / machine / channel); tap opens the entity | Open; optional status change if the kind allows it | mirrors entity (no separate expiry unless the message is stale) |
| **Progress / status** | Live work, including remote Node actions | Machine/display name, action line, status, context % or step, optional screenshot/snapshot thumb, recent tools | Stop; Take over; Hand to human (when blocked on login/2FA) | `starting`, `running`, `awaiting_human`, `completed`, `failed`, `cancelled`, `undelivered` |
| **Summary / report** | Finished work | Conclusion, changes, artifacts, open issues; collapsed by default on iPhone after the first paragraph | Open thread / artifacts; Dismiss | terminal; not re-openable as pending |
| **Error / blocker** | Failure or undelivered result | Error title, short detail, optional retry hint | Retry if allowed; Open log; Dismiss | terminal or `retrying` |

**Visual system (iOS + Web):**

- Card is a rounded surface in the transcript, full width minus chat padding (16 pt). No second nested bubble around Super Agent text; the card *is* the structured part under optional plain text.
- Light: surface `secondarySystemGroupedBackground` / zinc-50, 1 px separator stroke, no heavy shadow. Dark: elevated grouped background, hairline separator at ~20% white.
- Resolved cards dim: actions hidden, a one-line resolution footer (`Approved · You · 14:32` in Europe/Copenhagen local time). Expired: footer `Expired`, actions disabled, 60% opacity.
- Type-size and Dynamic Type; all actions are buttons with labels, not color-only. VoiceOver: container `trait .updatesFrequently` while `running`; status chips have text (`Granted`, not a green dot alone). Hit targets ≥ 44 pt. Reduce Motion: no live screenshot flicker; show last frame + “updated N s ago”.
- Screenshot thumbs are decorative unless Take over is offered; then the image is a button (“Open live view”). Never render passwords, OTP fields, or secret questionnaire answers in the transcript; those stay on-device / ephemeral (see native human `isSecret`).

**Resolution display:** once `resolution` is set, the payload stays for audit but actions are gone. If the human later revokes a grant in Settings, the original card is not re-opened; a new status line or Settings row reflects the revoke.

## 3. Wire contract

One message part, used in Super Agent chat (and reusable in Threads):

```json
{
  "type": "card",
  "card": {
    "id": "card_…",
    "kind": "start_discussion",
    "version": 1,
    "primitive": "form",
    "payload": {},
    "actions": [
      { "id": "submit", "label": "Start", "style": "primary" }
    ],
    "state": "pending",
    "expiresAt": null,
    "resolution": null
  }
}
```

`resolution` when settled: `{ "actionId", "answer", "actorId", "decidedAt" }`. Clients POST the action to a kind-specific endpoint (or a future generic `…/cards/{cardId}/actions`). Idempotent; revision / fingerprint checked where the backend already does that (HITL, HumanRequest).

**OpenAPI today: this part does not exist.** `ServerSuperAgentMessage` is `{ id, runId, role, body }` only (`rust/crates/pharos-api/src/openapi/server_superagent_schema.rs`). Channel `ChatMessage` is likewise text + `replyTo` (`pharos-api/src/chat.rs`). Thread ephemeral “cards” are **markdown strings** (`pharos-agent-session/src/ephemeral/thread_cards.rs`). Native HITL has `ServerNativeReadCard` but it lives on the Human Board routes, not in Super Agent messages. **Gap:** add a `parts[]` (or `card`) field to Super Agent messages, a versioned `kind` registry, and action endpoints. Until then, UIs must not invent durable card state only on the client.

## 4. Inventory — backend and owner cards

Legend for **API**: **Yes** = path exists in `server.json` and/or `node.json` (often still `incomplete`). **Partial** = related API exists but not as a Super Agent chat card. **No** = needs new contract.

### 4.1 Human decisions already in the backend

| Concrete card | Primitive | Source | Payload (abbrev.) | Actions | API |
| --- | --- | --- | --- | --- | --- |
| Thread HumanRequest — approval | Approval | `ServerHumanCreate.kind=approval`; `pharos-chat` human requests; schema `docs` in `server_human_request_schema.rs` | `question`, `options[]` (`id`,`label`), `eligible` (`members`\|`reviewers`), `expiresAt`, `revision`, `state` | Choose option (approve/deny labels come from options) | **Yes** — `POST …/channels/{channelId}/threads/{threadId}/human-requests`, `GET …/human-requests`, `POST …/human-requests/{requestId}/decisions` |
| Thread HumanRequest — choice | Choice | same, `kind=choice` | same; ≥1 option required | Confirm option | **Yes** — same |
| Thread HumanRequest — clarification | Form | same, `kind=clarification` | `question`; options optional; answer may be `text` | Submit text | **Yes** — same |
| Native HITL tool permission | Approval | `ServerNativeReadCard` context `toolPermission`; Node `ResolveApprovalRequest`; `pharos-hitl` | `toolName`, `params`, `explanation`, `availableChoices`, `sessionRef`, `nodeId`, `fingerprint`, `revision` | `allowedOnce`, `allowedSession` (if offered), `allowedAlways`, `rejected`, `cancelled` | **Yes** — Node `GET /api/v1/approvals`, `POST /api/v1/sessions/{sessionId}/approval`; Server Human Board `…/human-board/native/*` and Node `…/nodes/me/hitl*` (opt-in, incomplete) |
| Native HITL structured questionnaire | Form | `ServerNativeReadCard` context `structuredQuestionnaire` | `intent`, `questions[]` (`id`,`question`,`options`, `isSecret`/`secret`) | Submit answers + decision; secret answers must use ephemeral transit, never durable Server storage | **Yes** — same native human routes |
| Native HITL question | Choice / Form | context `type=question`; Node `/api/v1/questions` | `title`, `intent`, `isBlocking`, `questions[]` (`prompt`,`options`, secrecy flags) | `answered` / `skipped` / `cancelled` | **Yes** — `POST /api/v1/sessions/{sessionId}/questions/{requestId}/resolve`, list pending, dismiss stale |
| Mid-task ephemeral decision | Approval | ADR-0019 §6 | Pause; buttons Approve (rerun new ephemeral with decision in brief), Reject (tear down), optional upgrade to resident | Approve / Reject / Upgrade | **Partial** — progress/result APIs exist (`…/ephemeral-runs`, Node `…/ephemeral-runs/{runId}/progress\|result`); **no** button-decision card schema in Super Agent chat |
| Skill / extension install | Approval | ADR-0022 (proposed) | Skill or MCP extension id, version, requested tools/secrets, Channel scope | Approve install / Reject | **No** — sketched `POST …/skills/{draftId}/approve`, `…/extensions/{id}/approve-install`; not in OpenAPI |
| Compaction confirm | Approval | ADR-0021 (partial Server memory status) | before context %, what is preserved (decisions, open tasks, members, pending approvals) | Compact / Cancel | **No** — sketched `POST …/superagent/compact`; not in OpenAPI |
| Send file to untrusted guest | Approval | ADR-0014 (proposed) | file name, guest, Channel | Confirm send / Cancel | **Partial** — Channel files routes exist (`…/channels/{channelId}/files*`); no confirm-card kind |
| Security / product-evidence review | Approval | `ServerFeedbackReview`, `ServerProductEvidenceDecide` | title, body, repo, `securityClass`, `optionId` approve\|reject | Approve / Reject | **Yes** — feedback and `…/product-feedback/evidence-requests/{id}/decision` (Channel/Thread, not Super Agent parts) |
| Org invitation | Approval | `ServerInvitationCreate` | email, role, expires | Accept / Decline (invitee); Revoke (admin) | **Yes** — `…/invitations*`; usually Settings/inbox, not SA chat |
| Super Agent action consent | Form / Approval | `ServerSuperAgentConsent` on send: `create_thread`, `create_task`, `publish_message` + `threadIds` | actions + thread ids | Attached to a send, not a standalone card today | **Partial** — field on `POST …/superagent/messages` only |

### 4.2 Display / progress already in the backend

| Concrete card | Primitive | Source | Payload | Actions | API |
| --- | --- | --- | --- | --- | --- |
| Ephemeral progress | Progress | ADR-0019; `HostedEphemeralProgress`; `thread_cards.rs` (markdown today) | `runId`, `status` (starting/running/awaiting_approval/…), `attempt`, `contextPercent`, `recentTools` | Open thread / live log; Cancel run | **Yes** — `POST …/channels/{channelId}/ephemeral-runs`, cancel; Node claim/progress/result. **Gap:** structured card part instead of markdown |
| Ephemeral result | Summary | `HostedEphemeralResult` + structured report (conclusion, changes, artifacts, open issues) | `runId`, `delivered`, `attempts`, report fields | Open thread | **Yes** — result route; body is markdown/JSON string |
| Ephemeral undelivered | Error | ADR-0019 §5; `format_undelivered_message` | `runId`, attempts, detail; @ Super Agent | Retry once / Escalate | **Partial** — same result route with `delivered=false` |
| Kanban task | Entity reference | `ChannelKanbanCard` in `pharos-api` kanban OpenAPI | `cardId`, `channelId`, `title`, `status` (`backlog`\|`in_progress`\|`blocked`\|`review`\|`done`), `assigneeMemberId`, `sessionId`, `blockerReason`, `position`, timestamps | Open board/card; optional status edit | **Yes** on Node/current/protected: `/api/v1/channels/{channelId}/kanban`. **Not** on `server.json`. **Gap:** embed-in-SA-message contract |
| Session / Thread / Machine / Routine | Entity reference | Session inventory, threads, nodes, `ServerChannelRoutine` | Display name + id + status (session running, routine next run, node online) | Open | **Partial** — entity APIs exist (`…/sessions`, `…/nodes`, `…/routines`, thread routes); no SA card part |
| Node capability summary | Entity / Settings | ADR-0008; `NodeCapabilityPolicySummary` | `authorizedRoots`, `enabledCapabilities` (`fs.browse`, `project.create`, `session.create`, `session.chat`, `shell.exec`), `enabledAgents`, `updatedAtMs`, `online` | Open Settings | **Yes** — `GET …/nodes/{nodeId}/capabilities` (advisory). Local Node re-checks policy. No `browser.control` / `computer.use` flag yet |

### 4.3 Owner decisions (2026-11-29) — mostly new

| Concrete card / screen | Primitive | Intent | Payload and actions | API |
| --- | --- | --- | --- | --- |
| **Start discussion** | Form | Super Agent proposes a Thread; human edits and confirms. Then SA posts the root Channel message and `@`s selected members. | `topic` (editable), `channelId` (picker), `suggestedMembers[]` (humans + agents, checkboxes, pre-checked recommendations), optional first-message body. Actions: **Start**, Cancel, toggle members, edit topic. | **No** — `create_thread` consent exists on send; no card kind, no “propose members + channel” payload |
| **Login request** | Form + handoff | Site/browser login needed. Human signs in **in the Node browser** (ego(lite) Space handoff) **or** picks a credential from 1Password / Bitwarden / OS keychain. **Agent never sees secrets** (no password, OTP, or cookie in the card, message, or model context). | `nodeId`, machine display name, `origin`/`url` (site), account hint if non-secret, vault item **references** only (id + title). Actions: **Open browser / Take over**, **Choose credential** (fills the local browser, not the chat), **Done — continue**, Cancel. Ties to ego(lite) `handOff` / `takeOverTaskSpace` and to the Login request in a Remote action. | **No** |
| **Local capability grant** | Approval | First use of a Node capability (browser control, file read/write, shell, etc.). Ask **Once / This session / Always**. Aligns with HITL choices and ADR-0008 / ADR-0023 / `docs/desktop/design.md` (opt-in per capability, audit log, kill switch). | `nodeId`, display name, `capability` id, short reason, scope (path/domain if any). Actions: Once, This session, Always, Deny. Always writes the local Node policy + audit log. | **Partial** — HITL already has Once/Session/Always for **tools**; Node policy has a fixed enum without `computer.use` / `browser.control` / `fs.write`. No first-use grant card or Settings write API |
| **Mobile device permissions** | Permission checklist | iOS (later Android) permissions Super Agent may use: location, calendar, reminders, contacts, photos, notifications. Per-capability toggles; coordinate with the **system** permission prompt (app cannot grant it itself). | One row per permission: Pharos toggle + system status (`notDetermined` / `denied` / `authorized` / `restricted`). Action: Open system prompt or Settings deep link; toggle off in-app anytime. | **No** |
| **Settings → Capabilities & Permissions** | Screen (not a chat card) | Grouped by **machine / phone**. Per-item toggles, **global kill switch**, **audit log** view. Revoke computer use or any capability here at any time. | Rows from Node policy + mobile permissions + computer-use master switch. Kill switch disables all remote/cloud-to-local operations immediately (ADR-0023, desktop design § Permission tiers). | **Partial** — advisory `GET` capabilities; no PATCH policy, no audit-log API, no kill-switch API, no mobile permission API |
| **Remote action on Node** | Progress | Cloud Super Agent drives a user-authorized Node (browse, fill forms, run commands, read/write files), gated by toggles, approvals, and audit. | `nodeId`, **machine display name** (never only a raw id), `action` (human-readable), live **progress**, optional **screenshot / snapshot** thumb, tool/runtime (`egolite` \| `agent-browser` \| `shell` \| `fs`). Actions: **Stop**, **Take over** (ego(lite) Space, or a local desktop viewer), **Hand to human** (login/2FA → Login request card). | **Partial** — Server can dispatch `fs.list`, `shell.exec`, session create/chat, operation stream (`GET …/nodes/{nodeId}/operations/{opId}/stream`). **No** browser/ego-browser/agent-browser channel, **no** screenshot stream, **no** take-over or handoff API, **no** remote-action card |
| **Computer use enablement** (personal assistant) | Permission checklist | Computer use **off by default per Node**. Enabling starts a **guided OS permission flow**. Enabled only when **all required** grants are present. Revocable anytime (Settings or this card). | See §6. | **No** |

## 5. Remote Node drive — what exists vs gaps

Super Agent runs in the **cloud** (hosted Server, ADR-0017). To act on a machine it must dispatch through the Server to an enrolled Node (ADR-0008 outbound WSS). The Node is the execution authority and re-checks local policy.

| Capability | Exists today | Gap |
| --- | --- | --- |
| Enroll Node, presence, command claim, operation stream | `…/nodes/enrollments`, `challenges`, `nodes/me/stream`, `nodes/me/commands/*`, `…/operations/{opId}/stream` | Fine for typed ops; not a computer-use session |
| List dir, create project, create/chat session | `POST …/nodes/{nodeId}/fs/list`, `…/projects`, `…/sessions`, `…/sessions/{id}/messages` | `fs.list` only — no documented Server `fs.read` / `fs.write` for Super Agent computer use |
| Shell | `POST …/nodes/{nodeId}/shell` (`command`, `cwd`, `args`, timeouts); default **off** (`shell.exec`) | Must stay behind grant card + audit; output bound already (max 1 MiB, 120 s) |
| Browser automation | — | **Default runtimes:** ego(lite) `ego-browser` (visible Space, take-over, `handOff` for login/2FA) and vercel `agent-browser` (CLI snapshots/screenshots, CDP daemon). Need Node installer/discovery, a Server-mediated **browser task** API (start/resume Space or `--session`, snapshot/screenshot relay, stop, take-over, handoff), and policy flag `browser.control` |
| Live screenshot / snapshot stream to mobile/web | Session **surface** images exist only for coding-agent sessions (`/sessions/{id}/surface/images/{imageId}`), not a general desktop/browser view | Stream (or short-lived frames) of the ego(lite) Space or agent-browser screenshot into the Remote action card; no CDP endpoint exposed to the Server |
| Human take-over / stop / login handoff | ego(lite) supports this **locally**; Pharos has session `stop` / HITL pause | Wire take-over and `handOff` into the Remote action + Login request cards; do not proxy credentials through Server |
| Computer use master switch + OS permissions | Desktop design: first-run capability checklist, OS deep links, kill switch, audit log (proposed, unimplemented) | See §6; no APIs |
| Audit | Webhook audit route exists for hooks only | Append-only computer-use / capability audit (who, node, action, result, time), readable in Settings |

## 6. Two roles and computer-use enablement

| Role | Where | Default | Notes |
| --- | --- | --- | --- |
| **Project assistant** | Channel / Thread (and Start discussion from private chat) | On for hosted orgs (ADR-0017) | Dispatch, summaries, Thread creation after confirmation. Does not get computer use merely because it can chat. |
| **Personal assistant** | Super Agent 1:1 chat | Computer use **off** on every Node until the owner enables it | May drive only Nodes the user enabled. Cloud model still must not receive secrets. |

**Enable computer use (per Node):**

1. Human turns the Node’s **Computer use** switch on (Settings or a card Super Agent presents).
2. Client starts a **guided OS permission flow**. Permissions cannot be granted inside the app; each row deep-links to the system UI and the card **rechecks** status.
3. The **Computer use checklist** card (permission-checklist primitive) shows every required and optional grant:

| OS | Permission | Typical why | Required? |
| --- | --- | --- | --- |
| macOS | Accessibility | Drive UI / agent-desktop-style control; some browser automation assist | Required for full computer use |
| macOS | Screen Recording | Screenshots / live frame on the Remote action card; ego(lite) / agent-browser capture | Required if the card shows a live view |
| macOS | Automation (Apple Events) | Control ego(lite) or other apps via Automation | Required when the runtime needs it |
| macOS | Full Disk Access | Only if Authorized Roots include paths the sandbox cannot otherwise read | Optional; only when the chosen roots require it |
| Windows | Accessibility / UI Automation, screen capture, app automation, broader file consent | Equivalents of the macOS set | Same required/optional split |
| Linux | Portal ScreenCast (PipeWire), input/accessibility, polkit / file portals | Equivalents; exact labels depend on desktop | Same split |

4. **Enable stays disabled** until all **required** rows are granted (and the Node is online). Optional rows (e.g. Full Disk) do not block enablement unless the user selected roots that need them.
5. On success, Node persists `computer.use=on` (plus `browser.control` / `fs.write` as separately granted capabilities). Cloud Super Agent may then open Remote action cards against that Node.
6. **Revoke anytime** from the same card, Settings, or the global kill switch. Revoke immediately stops in-flight remote actions and drops the Node policy flags. OS permissions may remain in System Settings until the user removes them there; Pharos must treat revoke as “we will not use them.”

First **use** of a sub-capability (shell, browser, file write) still shows the **Local capability grant** card (Once / This session / Always) unless Always was already recorded.

## 7. Settings — Capabilities & Permissions

Not a transcript card. Shared iOS/Web screen:

- Groups: each **enrolled Node** (display name, online chip) and each **phone**.
- Per group: Computer use master switch; capability toggles (`fs.browse`, future `fs.write`, `shell.exec`, `browser.control`, session start/chat, metrics, mobile permissions).
- Global **kill switch** at the top (destructive, confirm once): disables all remote operations on all machines immediately.
- **Audit log**: time, machine, actor, capability, action summary, outcome. No secrets, tokens, or page passwords.
- Links into OS Settings when a system grant is missing (same rows as the checklist card).

## 8. Gaps the backend must add

1. **Card message part** on Super Agent (and optionally Thread) messages: `kind`, `version`, `payload`, `actions`, `state`, `resolution`. Today only `body` text.
2. **User- or org-scoped Super Agent desk** for personal assistant + 1:1 chat, not only `…/channels/{channelId}/superagent`. Reconcile with ADR-0017.
3. **Start discussion** card API (propose topic, channel, members; confirm → post root + `@`).
4. **Capability taxonomy expansion** beyond `fs.browse | project.create | session.create | session.chat | shell.exec`: at least `computer.use`, `browser.control`, `fs.read`/`fs.write`, and a **write** API for local policy + Server advisory mirror.
5. **First-use grant** records (once / session / always) and Settings/kill-switch / audit-log APIs.
6. **Computer-use enablement**: per-Node flag default off; OS permission inventory + recheck (Node reports macOS TCC / Windows / Linux portal state — no secrets); enable only when required grants are present; revoke.
7. **Browser task control plane** on Node, defaulting to **ego(lite)** and **agent-browser**: start/resume, snapshot/screenshot relay, stop, take-over, `handOff` → Login request. No CDP port exposed to the cloud. No credentials in Server logs or cards.
8. **Remote action** card + live progress/screenshot transport (bounded frames, not an unbounded video dump to the model).
9. **Login request** card: browser handoff and/or vault **item picker** (1Password / Bitwarden / keychain) with secret material staying on the Node.
10. **Mobile permission** status and request coordination; Settings grouping by device.
11. Structured (not markdown-only) **ephemeral progress/result** cards; mid-task Approve/Reject/Upgrade.
12. Kanban (and other entities) **embed** in Super Agent messages; consider adding Channel kanban to `server.json` if mobile/web talk only to Server (ADR-0023: mobile is Server-only).
13. ADR-0021 compact and ADR-0022 skill/extension approve endpoints, as cards, when those features ship.
14. Screenshot/secret hygiene: reuse native human `isSecret` rules; never persist OTP/password fields on the Server.

## 9. Recommended v1 card set (minimal)

Ship these primitives and kinds first (project assistant + enough personal-assistant gating that computer use cannot silently turn on):

1. **Approval** — Node HITL tool permission (Once / This session / Always / Deny) and Thread HumanRequest approval, rendered in Super Agent chat when the human should decide there.
2. **Choice / clarification** — Thread HumanRequest `choice` and `clarification`.
3. **Start discussion** — topic, channel, member checkboxes; confirm opens a Thread.
4. **Entity reference** — Kanban task (and Thread / Session when linking dispatch).
5. **Progress** — ephemeral run status (structured, not only markdown).
6. **Summary** — ephemeral structured result.
7. **Error / blocker** — undelivered or failed run.
8. **Local capability grant** — first use of shell / fs / browser on a Node (Once / Session / Always).
9. **Computer use checklist** — enable personal assistant on a Node; OS permission rows; cannot enable until required grants exist; revocable.
10. **Login request** — hand off to ego(lite) (or local browser) / vault picker; no secrets to the agent.
11. **Remote action on Node** — display name, action, progress, stop; take-over and screenshot thumb if the Node can supply them (degrade to status-only if not).

**Settings → Capabilities & Permissions** (kill switch, per-machine toggles, audit log) ships with the same milestone; it is a screen, not a chat kind.

## 10. Later

- Mid-task ephemeral Upgrade to resident; skill/extension install approval; compaction confirm; untrusted-guest file confirm; security/evidence reviews surfaced in SA chat.
- Full screenshot/live-view stream and agent-desktop-style native app control beyond the browser defaults.
- Mobile permission request cards (location, calendar, reminders, contacts, photos, notifications) and Android equivalents.
- Routine / webhook / invitation cards in SA chat (APIs exist; not needed in the v1 transcript).
- Multi-Node parallel remote actions; Linux ego(lite) if/when the vendor supports it (official docs: macOS and Windows only as of this research).

## 11. Mapping cheat sheet

| Kind (`card.kind`) | Primitive | v1? |
| --- | --- | --- |
| `human_approval` | Approval | Yes |
| `human_choice` | Choice | Yes |
| `human_clarification` | Form | Yes |
| `hitl_tool_permission` | Approval | Yes |
| `hitl_questionnaire` | Form | Later if secret questions appear in SA chat; prefer Human Board / session UI first |
| `start_discussion` | Form | Yes |
| `kanban_ref` / `thread_ref` / `session_ref` / `machine_ref` | Entity reference | Yes (kanban + thread at least) |
| `ephemeral_progress` | Progress | Yes |
| `ephemeral_result` | Summary | Yes |
| `ephemeral_undelivered` | Error | Yes |
| `capability_grant` | Approval | Yes |
| `computer_use_enable` | Permission checklist | Yes |
| `login_request` | Form (handoff) | Yes |
| `remote_action` | Progress | Yes |
| `mobile_permission` | Permission checklist | Later |
| `skill_install` / `compact_confirm` / `guest_file_confirm` | Approval | Later |
