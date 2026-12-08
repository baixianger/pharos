---
summary: The Pharos TUI is a local-first console for Sessions, Machines, Channels and Super Agents; supported actions depend on the selected owner, provider and Server capabilities.
---

# TUI

Run `pharos` to open the console. The current development source presents a single navigation row for Super Agent, Channel, Session and Machine; Settings and Help are overlays. Local Node views work without cloud sign-in. Server-backed views require an authenticated account and the relevant workspace and membership. A visible Session or machine is not, by itself, permission to send or resume.

## Navigation and input

- `F1`–`F4` or `Alt-1`–`Alt-4`: select the main view. `F5`: Settings; `F6` or `?`: Help; `F7`: toggle mouse; `F8`: expand/collapse; `F9`: error details; `Ctrl-C`: exit. Context and focus determine which keys apply.
- `Tab` switches list/message focus. `Enter` opens or sends where supported; `Alt-Enter` inserts a newline. Bracketed paste enters draft text rather than sending. Drafts remain bound to their original target.
- Settings edits are saved explicitly; Escape or a click outside cancels unsaved changes. Session recent limits are configurable, defaulting to four projects with four recent Sessions each. Machine's All Sessions view is separate from this recent list.
- The three composer contexts are Super Agent, Channel/Thread, and Coding Session. The selected context and its supported operations determine the available controls. Model, reasoning effort and permissions are displayed or changed only when the owning provider advertises them; combined model/effort changes require explicit combined-update capability.
- In Session, `Ctrl-N` creates, `n` opens machine selection, `a` opens All Sessions, `r` / `Ctrl-R` refreshes, `Ctrl-O` or scrolling at the top requests older local history, and `Ctrl-B` shows queue details. `Ctrl-G` checks a receipt; `Ctrl-X` twice clears a checked uncertain record only after the user inspects it. An unknown delivery is not automatically resent. See in-app Help for context-specific actions.

## Sessions and rendering

Coding history uses the shared `CanonicalTurn` / `TurnPart` execution model: text, reported reasoning, tool calls/results and usage are displayed when the provider supplies them. The Super Agent and Channel/Thread views use conversation presentation. Provider data, owner identity and execution outcomes are not inferred from visual appearance. Approval is an explicit, scoped action; `Ctrl-P` opens the relevant permission review in cloud conversations.

An image-capable terminal may display supported inline provider imagery. A terminal without a supported image protocol, including the Terminal.app fallback path, uses textual/color swatches instead. Image support depends on the actual terminal and must be verified there; a screenshot renderer is not proof of terminal graphics support.

Machine statistics show the Node's available hardware and provider observations. Missing or unsupported values remain unknown. Local cached hardware has a 45-second monotonic freshness limit; while local Machine Statistics is visible, the ordinary read refreshes every 15 seconds. This does not force provider quota refresh. `r` / `Ctrl-R` requests a manual refresh. Remote freshness follows its own path and is not promised by the local timer.

## Rendering performance

Cache finalized execution blocks separately from mutable output. Cache invalidation follows source revision, width, theme and fold state; a new partial update must not make unrelated finalized history require parsing again. Keep the viewport's visual-row index so deep scrolling renders the visible window rather than scanning text from the start. Clearing authority or changing a scoped source also clears its derived cache.

The terminal image protocol query runs once before the event loop reads stdin, so its timeout is part of every cold start. It is bounded at 250 ms (`PHAROS_TUI_IMAGE_QUERY_MS`, clamped 50–2000) instead of the upstream two seconds: a terminal that never answers the query, such as a PTY driven by a script, no longer delays the first frame by two seconds, and a missed reply degrades to textual swatches rather than a failed start.

These choices draw on Codex's [finalized cells and active tail](https://github.com/openai/codex/blob/ad43b59fb88042ce069a6060fc926f4e94dd67a7/codex-rs/tui/src/chatwidget.rs) and [stable/mutable streaming regions](https://github.com/openai/codex/blob/ad43b59fb88042ce069a6060fc926f4e94dd67a7/codex-rs/tui/src/streaming/controller.rs). Codex's native scrollback architecture is not a direct replacement for Pharos's full-screen, multi-target views. Streaming Markdown tables and unfinished fences can change earlier layout; mutable text must remain replaceable until authoritative completion.

Local Session layout preparation uses one worker with one replaceable pending job and one result. Its key includes source/identity generation, history revision, width, theme and fold state; stale results never replace the active view. The worker retains the same-scope turn cache for incremental updates and receives an explicit palette snapshot. Compatible old output may remain visible while preparing, with stale hit-testing disabled. Paging and folding restore a real content-block anchor when one exists; missing or ambiguous identity falls back conservatively. Scope and layout changes cancel obsolete work between turns and blocks; a single huge block remains non-preemptible. A compatible in-flight revision is allowed to complete during continuous updates, then the worker catches up to the latest snapshot. Its displayed frame retains its actual revision and never replaces newer authoritative history or enables stale content hits. Source snapshot creation and history comparison still have costs and are measured separately from background layout.

Measure first load, expand-all, deep scrolling, target switching and growing live output separately. A warm viewport microbenchmark does not establish responsive first load or live terminal performance. Drawing requests may be coalesced, as in Codex's [frame scheduler](https://github.com/openai/codex/blob/ad43b59fb88042ce069a6060fc926f4e94dd67a7/codex-rs/tui/src/tui/frame_requester.rs); execution events and delivery receipts must retain their own ordering and identity.

## Live, history and Server boundaries

For a Pharos-managed executing turn, the Node may publish current partial snapshots and a final result when its adapter supplies them. The client reconciles by session/turn identity and resynchronizes after gaps; a lost connection never causes a prompt to be resent. Discovered Sessions controlled by another writer currently use source-bound persisted-history reads for supported providers; this does not establish token streaming. Local Codex and Claude have bounded history readers. Remote owner and LAN paths do not yet establish equivalent paged history or live observation for external writers. See [Session execution events](providers/session-event-model.md) and [Session access quirks](providers/session-access-quirks.md).

Channel/Thread structured recipients are not yet a working hosted delivery path: the current Server returns 501 for that request. Ordinary broadcast/event visibility is not evidence that a specific Agent received a message.

The SQLite Super Agent path supports choosing from the real advertised `allowedModels` list and pins the selection for the next run. PostgreSQL equivalent and reasoning-effort selection remain unavailable. A missing or older Server capability must be treated as unsupported, not guessed from a schema alone.

## Verification and release scope

This document describes development source; it does not assert that every change is deployed or installed. Offline tests, a working terminal view, live provider behavior, Server deployment and cross-machine acceptance are distinct checks. Real-provider projection, external-writer observation, remote paging, inline graphics in actual terminals and complete provider controls remain subject to their own acceptance. Installation and supported release channels are documented in [Node installation](node-installation.md); API changes and snapshot checks are documented in [OpenAPI workflow](api/openapi-workflow.md).
