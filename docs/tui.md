---
summary: The Rust TUI reads its local Node without cloud login; same-account LAN reads are being validated, while collaboration and Server-routed remote views retain their existing authorization.
---

# Terminal client

Status: macOS Apple Silicon client 2.0.10 includes the TUI and owner-local Session features described below. Start with `pharos tui`; the default Server is `https://pharos.constpi.com`.

Four top tabs provide Super Agent, Channel, Session and Machine views. Session opens on the local machine with its 20 most recently updated loaded Sessions. Machine → Sessions provides the full list and explicit remote pagination. Sidebar titles occupy one terminal line, truncate to the available columns with an ellipsis, and carry an Agent glyph; selection retains the original title and provider in the detail view. Super Agent and Channel provide conversation and operations controls; Machine shows observed quota and resource data.

The TUI is a Rust foreground client delivered and upgraded in the same package and version as the CLI and Node. It does not require Node.js or npm at runtime. The Node remains a background service. Closing the TUI does not stop that service. The TUI reuses existing Node and Server interfaces and does not create another background runtime or business database.

## First-version scope

| Area | Interaction |
| --- | --- |
| Super Agent | Main conversation and operations console; display available execution progress and confirmations from the Server. |
| Account and connection | Sign in on demand, select the Server/workspace, and inspect observed connection state. |
| Machines | Browse Nodes and their observed state. |
| Sessions | Browse the selected Machine’s active Sessions in collapsible project groups, search by title, project or agent, and load supported history on selection. |
| Channels | Browse Channels and read their messages. |
| Threads | Expand a Channel, select a child Thread, and read its messages. |
| Replies | Send human messages in a Channel or Thread using the selected account's Server authorization. |

Human login, Node enrollment, and Node execution authority remain separate. Reuse the current device-login and private credential storage behavior. Product installation must not depend on the developer's credential tooling.

The data route follows the selected machine, independently of screen layout:

| View | Data route | Authentication |
| --- | --- | --- |
| Local Session and Machine | Loopback Node owner API | Installed private owner token; no Server sign-in |
| LAN Session and Machine | Local owner API to the selected Node's dedicated TLS read listener | Both Nodes independently verify the same Server/workspace/account and current enrollment; Node credentials stay on their owners |
| Remote Session and Machine | Server's owner-scoped Node APIs | User session and current workspace membership |
| Super Agent, Channel and Thread | Server collaboration APIs | User session and existing action permissions |

Local metrics are cached observations. CPU, GPU, RAM, Disk and bounded provider quota windows show ten-cell bars alongside their observed values. Missing or invalid values stay `—`; unlimited quotas have no percentage bar, and an over-quota value remains visible even though its bar fills at 100%. Refresh is explicit; keep source timestamps and stale state. The Server currently has no forced remote usage refresh endpoint. A cloud timeout or sign-in failure must leave local views usable.

LAN discovery supplies address hints, never authorization. The dedicated listener authenticates the existing enrollment key and accepts only Session inventory/history and Machine usage. Each request requires live Server authorization for the exact same origin, tenant and principal; foreign-account Nodes, revoked enrollments, ambiguous identities and changed bindings are refused. This first version has no offline cross-machine grant. A failed LAN authorization does not silently select the Server route. The user can explicitly select a Server source through its normal user-session permissions. See [ADR-0023 §10](adr/0023-desktop-client-and-local-first-data-routing.md#10-同账户的局域网只读直连2026-12-05-已接受实现验收中).

This data routing and the Node/Server contracts also support the future Tauri client. Ratatui widgets remain terminal-specific; Tauri still needs a Web UI, local credential integration and window lifecycle handling. Do not duplicate backend business state inside either shell.

Load data for the active view and use existing message cursors for older/newer pages. Avoid polling every Session row. The [hosted Session contract](api/hosted-node-sessions.md) supports small metadata reads, but source completeness remains independent and Channel/Thread directory pagination still needs assessment. Published 2.0.9 includes owner-local paging; Server/LAN paging remains unsupported. `historyUnsupported` is an unavailable capability, not an empty transcript. Browsing does not implicitly import, resume, or start an Agent.

Ratatui with its Crossterm backend handles rendering and input. Use the existing command and API behavior underneath; no additional application framework is required for the first version. Native terminal, Unicode, resize, keyboard, reconnect, authorization, and message-receipt acceptance remain open on each supported platform.

## Sidebar reference and current revision

Version 2.0.9 keeps the four top tabs and a persistent list for the selected tab: Super Agents, Channels with child Threads, project-grouped recent Sessions, or Machines. The shared terminal sidebar occupies 24–32 columns when space permits and preserves at least 32 columns for the main content. Project groups collapse with a click or Enter; Agent glyphs carry a short provider name, titles truncate to terminal columns, and the selected tab and row use one shared accent.

T3 Code and Orca inform provider Session access, native/ACP capabilities, writer ownership and direct/relay routing; see the [functional reference](research/vendor-integration/t3code.md#session-access-reference--2026-12-06). Their GUI stack is not the terminal design reference. No second orchestration model or application framework is introduced.

Version 2.0.9 defaults to Catppuccin Mocha, using the official Rust palette. `pharos tui --theme nord` selects Nord; `--theme terminal` preserves the terminal's own colors. All panes use the shared `tui_style` module. This is a color preset, not a second UI framework or a downloadable layout skin.

In the development navigation, F6 or the Help control opens context-specific shortcuts. `?` also opens help while browsing; it stays literal text in a message, search or creation form. Escape or F6 closes help, and background clicks do not pass through it. Local views accept Ctrl-R for refresh and Ctrl-N for creation. Machine lists use Tab to switch list/detail focus, arrow keys and Home/End to move, and Enter to select. Existing cloud send, approval, cancellation and uncertain-send protections remain in force.

Discovery, readable history and an attached runtime are separate capabilities. Orca has a [native Codex history reader](https://github.com/stablyai/orca/blob/ec066459a04d0826e1d6b78cd2f1c9e918fe862a/src/main/native-chat/transcript-history/codex/codex-local-history.ts); T3 Code has a [bounded history page policy](https://github.com/pingdotgg/t3code/blob/7d1122630c5b51c93545e9148fba67d10a8d4769/apps/server/src/orchestration-v2/threadHistoryPaging.ts). Version 2.0.9 adds a read-only native Codex text-history page, verified against the discovered provider ID and canonical source path. It neither resumes the external CLI nor enables sending to it. Native tool/reasoning events are not included in this initial text projection. Managed Sessions advertise sending only when this Node still owns a live runtime; the composer uses a live-only write route that cannot revive a stopped or external Session. A history failure must not be presented as evidence that the Agent is disconnected, and browsing must not resume or take over that Agent.

## Terminal presentation (2.0.10)

Large lists, conversation history and Machine sections use theme background surfaces and whitespace instead of enclosing borders. Provider blocks use a second surface with fixed padding and gaps. Composers use a solid background without an outline, with the same horizontal content inset as the transcript. Pickers and modal windows retain a boundary. Text and caret positions come from the same inner rectangle; see ADR-0025.

Version 2.0.10 adds a single Settings control in the top navigation (F4). The modal previews the official Catppuccin Mocha, Latte, Frappé and Macchiato palettes, Nord and terminal colors. Save persists the choice in the private user TUI configuration; Cancel restores the prior palette. An explicit `--theme` overrides the saved value at startup. The modal consumes background input, and authorization remains a separate confirmation bound to a concrete action. The supplied Catppuccin rainbow logo uses Macchiato; Latte provides the corresponding light palette. Both use their official flavor colors, not one shared set inverted by Pharos. Selection is manual; OS or time-based automatic switching is not implemented. See the [official palette](https://catppuccin.com/palette/).

Session, Super Agent, Channel and Thread use one Rust transcript renderer. Markdown headings, emphasis, links, lists and fenced code receive terminal styling. Code fences retain a language label; this revision does not implement language-aware syntax highlighting. Actual structured reasoning and tool events are collapsed until clicked or expanded with F3. Tool input/output/diffs stay literal. APIs that supply body text alone do not gain invented tool or reasoning events. Native Codex currently supplies its initial text projection only.

Provider-reported context use is separate from the transcript and cumulative billed tokens. Its label refers to the last observed model request, not a live tokenizer. Unknown context has no filled bar. Reading older cloud history pauses automatic conversation refresh. Message headers use supplied friendly names when available; otherwise neutral names and stable local avatar symbols replace raw actor IDs. These symbols are presentation only, can collide, and do not authenticate a user or retrieve their profile photo.

Machine keeps its device list on the left. The right pane has Statistics and Sessions tabs without a second device dropdown. Statistics uses four equal-height vertical CPU/GPU/RAM/Disk dotted bars and fixed-width provider cards. Quota cards separate the period, a fixed 22-cell dotted bar, used percentage and wrapped reset timestamp; valid RFC3339 timestamps display date/time and their source UTC offset on separate lines, with the full source retained in Details. Unknown offsets and unparseable timestamps retain their safe original text. Unknown/unlimited windows do not acquire a percentage bar; Details (`d`) retains the original quota, capacity and observation fields. Machine Sessions groups loaded rows by directory and provider; only its right content pane reflows between one and two columns. Remote cursors remain explicit: loaded rows are not claimed to be the entire remote inventory. Selecting a Session opens its existing details, and Escape returns to the Machine list.

While the selected local transcript is at the latest messages, a separate read-only worker polls its persisted history every five seconds after the previous read completes. Reading older messages pauses polling; a failed refresh retains the last content and backs off. A single history request is allowed at a time, including receipt-triggered reads. This does not resume a Session, acquire writer ownership or promise token streaming. Server/LAN transcripts retain their existing refresh paths.

The presentation baseline is published in 2.0.10 for macOS Apple Silicon. The follow-up below remains a development candidate until its release is recorded. Verification and remaining gaps are tracked in [the component register](components.md) and the project-local feedback queue.

The implementation adapts behaviors rather than copying source: [Codex Markdown](https://github.com/openai/codex/blob/4a7cc49a2350e06aed1fcda8125a043bc18ed36b/codex-rs/tui/src/markdown_render.rs), [Gemini themes](https://geminicli.com/docs/cli/themes/), [DSH transcript disclosure](https://github.com/dsh-tui/dsh-tui/blob/8bdc850732464e2c10278f47b4f2b82da38d801e/src/components/transcript.ts), and [Ratatui Table](https://ratatui.rs/examples/widgets/table/). DSH TUI references here are independent open-source clients, not a claim about an official DSH interface. T3/Orca remain functional Session integration references.

[mdfried](https://github.com/benjajaja/mdfried) is a graphics/Markdown reference, not a dependency or copied source; its image paths depend on terminal graphics support. [tui-input 0.15.5](https://docs.rs/tui-input/0.15.5/tui_input/) is an input-editing reference under evaluation, not an installed multiline composer. [Chabeau](https://github.com/permacommons/chabeau) informs conversation spacing, input and modal interaction for Super Agent/Channel; no source or runtime is imported. Tokio is an async runtime reference, not a requirement to rewrite the existing workers. Small provider logos and real profile images still require a separately verified terminal/font capability and a readable fallback. Neither reference proves graphics support in Apple's Terminal.app.

## Owner-local Session history and input

Provider-specific access and T3 / Orca comparisons are maintained in [Session access quirks](providers/session-access-quirks.md).

Selecting a local Session requests its latest 30 turns from `GET /api/v1/sessions/{id}/history-page`. Earlier pages use the returned opaque cursor; click Older, press Ctrl-O, or continue scrolling upward at the top. Pages keep chronological order and remove duplicate turn IDs. Switching the selected Session or machine discards older in-flight replies. This count limit does not impose a byte limit on managed persisted turns; native Codex RPC frames have a 16 MiB ceiling.

The bottom message field is always visible. Version 2.0.9 reads `GET /api/v1/sessions/{id}/delivery-options` independently of history, returning `live`, `nativeQueue` or `readOnly` with a reason. `live` requires this Node's current runtime ownership; `nativeQueue` requires the exact native Codex source/home and a loaded thread in an existing daemon. A failed history read does not by itself disable a separately verified delivery mode. Click the editable field or press Tab; Enter sends, Alt-Enter inserts a newline, and paste only inserts text. Escape leaves the field and retains the draft. A draft blocks changing its Session until it has been cleared. Unsupported discovered sources and remote routes stay read-only; opening them does not create, resume or take over a runtime.

Local sends use `POST /api/v1/sessions/{id}/messages/live`, which checks current ownership under the lifecycle/send gates and never revives a Session. Before its single POST, the TUI saves a private pending request bound to the Node, Session and request ID. An unknown result blocks another send; Ctrl-G queries the existing receipt. A matching terminal receipt clears the pending record. If the receipt cannot resolve it, inspect the original Session first; with the message field focused, Ctrl-X twice explicitly forgets the checked pending request and retains the draft. The original message may still be running. Other actions cancel the confirmation, and changed pending identities cannot be cleared with an old check. The TUI never automatically resubmits that request. A pending request from another Session does not become the current Session's draft.

Native queue sends use `POST /api/v1/sessions/{id}/queue/native` and query `GET /api/v1/sessions/{id}/queue/native/requests/{requestId}`. Pending state includes the transport kind; older saved pending records remain `live`. A verified `queued` receipt clears only that request's pending/draft and displays “Queued · awaiting execution”, not completion. An unknown or missing receipt stays pending and is never automatically reposted. Codex does not deduplicate repeated client message IDs. The user confirmed delayed TUI delivery into the already-owned Codex thread on this Mac. This covers that local scenario, not arbitrary client versions or platforms. The route does not handle Channel/Thread wakes, and uses [lifecycle v5 migration](deployment/server-refactor.md#current-regression-coverage).

These routes are Node owner APIs, not new Server or LAN forwarding contracts. Upgrade the Node together with the TUI; 2.0.9 provides these owner-local routes. Native Codex currently projects user and assistant text; tools, reasoning, timestamps and global turn indexes are not provided by this initial projection. Unknown timestamps/indexes use the existing empty-string/zero sentinels. Unsupported providers remain explicit errors.

## Development follow-up (not in 2.0.10)

Enqueued messages retain private text and receipts, grouped by Node and Session. The transcript shows the most recent ten records with elapsed time since submission and execution marked unknown. Ctrl-B expands the full text and request/submission IDs; Ctrl-G queries the most recent receipt. Queue disappearance is not completion. Saving the queued record precedes clearing the pending request; ambiguous results never trigger automatic resend. Previously cleared messages cannot be reconstructed, and directory enumeration still grows with the number of saved receipts.

Local discovered Claude history has a read-only text projection through the existing history-page contract. A real dedicated test transcript was discovered by Magpie and read through an isolated Node HTTP listener: eight source-matched texts and four pages matched the complete page; sending remained disabled. This is not TUI interaction acceptance or a released capability. The source/native ID/workspace must match; reads are capped at 32 MiB, 1 MiB per line and 100000 entries. Source changes trigger bounded full rescans, not incremental reads. Tool/reasoning and SDK parallel-tool reconstruction remain outside this projection; the TUI labels the text-only scope. Team histories and unverifiable sources are rejected. See [provider limitations](providers/session-access-quirks.md#claude-本机历史投影2026-12-06开发中).

Codex resume no longer reconnects and replays within one failed adapter call, and a missing/mismatched returned thread ID cannot establish an owner mapping. This is safety hardening, not automatic dormant-session recovery: source-bound adoption, a durable unknown-outcome fence, and explicit reconciliation across later calls/restarts remain open.

## Running the terminal client

Run `pharos tui` in an interactive terminal. The Session view starts with the local Node; it does not require a cloud login. Selecting Super Agent, Channel or a Server-machine action without an accepted user session opens a login popup over the current view. Device sign-in starts in the background; Open browser explicitly launches its validated URL. Escape or Cancel closes the popup and preserves the local view. Successful sign-in restores the requested cloud tab or machine picker; it does not automatically replay a create operation. The session is private, separate from the Node credential, and scoped to the Server and origin. One accessible workspace is selected automatically; when there are several, click one or use the arrow keys and Enter.

For another Server, account session file or workspace, use the advanced options:

```sh
pharos tui --base-url URL --origin ORIGIN --cookie-file ABS --tenant ID
```

The origin defaults to the Server URL when omitted. `pharos tui --help` does not connect or start sign-in.

Exiting during sign-in restores the terminal before waiting for temporary-session cleanup. A login already accepted and saved remains available on the next launch; cancelling before that point revokes only the new temporary login. Cleanup failure is reported after terminal restoration.

The Session view opens first. Use the top tabs or Alt-1 through Alt-4 to switch between Super Agent, Channel, Session and Machine. The development bindings use F1–F4 for these pages, F5 for Settings, F6 for Help and F7 for mouse capture/text selection. Choose conversations in the sidebar and send drafts from the composer. Per-message public permissions are available through Settings or Ctrl-P. Published 2.0.10 still uses F1 Help, F2 Mouse, F3 Expand and F4 Settings. Servers without Super Agent support still provide Channel, Thread and Machine views. Type a message and press Enter to send; Alt-Enter (or Shift-Enter where supported) adds a line. Bracketed paste inserts text into the draft without sending; Tab opens the context list, and Enter selects a Super Agent, Channel or Thread. Page Up/Down scrolls, Ctrl-O loads earlier Channel/Thread/Super Agent messages when available, Ctrl-R refreshes, and Ctrl-C exits. Ctrl-P opens per-message public-action permissions, which default to none; actions other than creating a Thread require a target Thread ID. Press Enter to confirm the selection, then Enter in the message field to send. Ctrl-D twice requests cancellation of the current Super Agent run; an unknown cancellation is not automatically repeated. The Node service continues running.

A send whose result is unknown is kept in private local state. Retry the same message using the same login to reuse its request ID; Ctrl-G checks the Super Agent or Channel receipt. Thread sends have no receipt endpoint. If a receipt cannot resolve any pending send, inspect its target conversation and press Ctrl-X twice to clear it only after checking. A different principal cannot recover or retry an earlier pending send; a renewed login for the same principal can. The application allows one TUI writer per saved login.

For Super Agent, the latest available run status and last-request context input/window/percentage are read from the Server. Observed time is shown in UTC; a failed context-status read does not discard the conversation. These are provider observations rather than a live tokenizer measurement.

In Session or Machine, click the machine selector or press `n` to open the route picker. Local, LAN and Server entries identify their source explicitly. Opening the picker runs a bounded LAN discovery through the local Node; it does not start human cloud sign-in. An older Node without this API shows `LAN unsupported` while keeping the local views available. LAN reads use a separate bounded worker, and changing routes discards old replies.

The local Session view reads the installed Node directly. The Machine view reads its cached local metrics; use Refresh to request new measurements. The Machine selector also lists Server Nodes after sign-in. Recent Sessions only searches its newest 20 loaded records. Select All Sessions (or press `a`) to open Machine → Sessions; Machine Overview also offers Sessions (`s`), and Overview (`o`) returns to metrics. Remote Sessions are paged there; select Load more for the next page. Full-list remote search filters the loaded pages. Remote usage is read through the Server, and its freshness and source observations are shown when provided. Session history is requested only on selection; an unsupported or failed history remains an error. Native Windows terminal acceptance, and display of detailed Super Agent tool events remain open.

## Shared Session creation

Create a Session in the order **Machine → working directory → Agent → create**. Changing the Machine clears the selected directory and Agent. The owner Node supplies directory, worktree and Agent observations; an Agent's presence does not establish that it is signed in. Existing directories are the default. A worktree target requires an explicit destination path and creates a real Git worktree; it is not a security sandbox.

Local creation uses the owner Node. Server-routed creation uses one POST and checks its receipt with GET; an unknown outcome prevents resubmission within the same TUI process. Recovery of an unknown creation across a TUI restart is not established. LAN read access does not grant creation. The Super Agent Session creation tool is not connected to this shared flow yet.

The shared Node and Server contract is version 0.7.0. Upgrade the Node before the Server: installed 2.0.2 does not support this contract. The candidate `69871547` passed real macOS VM Node/PTY acceptance for an empty Codex Session and real Git worktree, including cleanup and terminal restoration. This does not establish Windows terminal acceptance or cross-restart creation recovery.

## Validation boundary

The committed `0b9141f8` candidate passed Mac PTY checks against the installed Node, cloud failure isolation, cloud directory/remote Machine reads, and Channel/Thread replies against a real temporary Server. Evidence is indexed in [components](components.md). The installed Node was not replaced or re-paired. PTY mouse events verify event handling; physical mouse/terminal combinations still need manual platform acceptance.

The deployed Server rejects the new remote inventory filter parameters with HTTP 400. The subsequent `ac6bed38` CLI passed the updated contract against a real temporary local Server `c8a9084a`, connected to the existing installed Node: two 100-row pages, a unique second-page selection, explicit `historyUnsupported`, and Machine observations matched to the same hardware sampling time. This verifies the Server route on one physical Mac; two-machine and deployed-cloud acceptance remain open. The source reported stale/incomplete inventory and stale metrics. Do not fall back silently to fetching a complete mirror.

The `72939fc6` candidate also displayed a complete real Pharos-managed Codex answer through the installed local Node after mouse selection, without cloud requests. Only that new acceptance Session was archived afterward; the Node process and identity stayed unchanged. This does not import the histories of discovered native Sessions. Mouse conversation selection and sending passed real Channel/Thread checks at 120×32 and 80×24; Super Agent permission selection, confirmation and cancellation passed a separate read-only cloud check without starting a run. See the [component register](components.md) for the exact artifacts and remaining CI boundaries.

The sampled direct local history request returned HTTP 502 and an explicit error on screen; that does not verify readable history. A generic 502 alone never establishes that history is unsupported. The updated connector's observed 501 `historyUnsupported` is an explicit capability result. See the [Server-route receipt](../internal/evidence/morning-implementation-20261204/tui-remote-live-acceptance.json).

Windows native compilation, CLI tests and device-session publication checks have passed; an interactive Windows terminal session has not. Detailed Super Agent tool-event presentation and history pagination remain separate follow-up work. Public macOS Apple Silicon client `2.0.9` contains this TUI. Public Windows/Linux packages remain unfinished.

The subsequent `8759cb16` candidate passed a real cloud read-only check of Super Agent conversation, latest available run, input/window/percentage and UTC observation time. No production message or model run was created. See the [context acceptance receipt](../internal/evidence/morning-implementation-20261204/tui-context-superagent-read.json).

The `cf05884a` CLI also passed actual device sign-in/PTY exit checks against a temporary real Server: cancelling after token issuance revoked the temporary session before process exit; exiting after acceptance preserved the saved login until explicit sign-out. The terminal was restored before waiting for cancellation cleanup. See the [authentication exit receipt](../internal/evidence/morning-implementation-20261204/tui-auth-exit-acceptance.json).

The same-account LAN candidate passed local mutual-TLS rejection and revocation tests, real Server/SQLite/Node read integration, and one-host multicast discovery. Its fixed CLI `8ee4c1ac…` passed read-only PTY checks against installed Node 2.0.2: unsupported LAN is explicit, local Session/Machine views still work, and the cloud trap received zero requests. The sampled history remained an HTTP 502 error; this check does not prove readable history or the new LAN TUI path. Subsequent CI verified the PostgreSQL 18 peer reader and native Windows/macOS/Linux TLS tests. Two physical hosts and the new LAN TUI runtime remain separate acceptance gates. See [the LAN component entries](components.md#同账户-lan-只读路径2026-12-05实现验收中).

## Navigation and local-machine follow-up (development)

All four pages share the same shell: a two-row global navigation, one blank row, a continuous sidebar background and the main content area. Labels occupy terminal row 2; terminal cells do not support half-row positioning. F1–F4 select Super Agent, Channel, Session and Machine, F5 opens Settings, and the right-aligned F6/F7 controls open Help or toggle mouse input. F8 expands transcript details. Alt-1–4 remains available. Dialogs consume underlying clicks. The sidebar does not repeat the already-selected global section name.

The Session sidebar contains its machine selector, Create, All Sessions and project-grouped recent entries. It has no search field. All Sessions opens the selected machine's full loaded inventory. Machine keeps its chosen device name as the primary heading, with Statistics/Sessions inside the right pane. Sessions offers one Expand all/Collapse all action. Statistics shows only a necessary short exception status; IDs, sources and detailed observation records remain under Details. Provider blocks use at most two columns, constrained bars with percentages on the same row and a one-column fallback. Provider glyphs remain ordinary terminal symbols, not vendor image logos.

The shell takes layout inspiration from [nightlightd at 1ae2912](https://github.com/umutdinceryananer/nightlightd/tree/1ae2912d55caa805eda39e65bf5f364c94a36a91): distinct background surfaces, whitespace and short labels. No source, daemon behavior or themes are imported.

Session and Machine share one machine list. A cloud entry is hidden only after the local owner resolver proves its Server origin, workspace, signed Node identity and local host ID match the available local Node. Names are not identity. Validation runs in its own bounded worker; a scope change fences old results, background revalidation begins at 45 seconds, and a result expires at 60 seconds. Failure restores the cloud option. An existing draft or pending delivery prevents automatic route changes. Nodes without the resolver retain cloud entries. Normal installation must mount the existing resolver even when enrollment is created after daemon startup; deployment of this Node change is distinct from TUI code acceptance.

For standard owner-only installations, the native TUI sends its private owner bearer without an `Origin` header. Browser origins are rejected until a browser bridge is explicitly configured. A configured bridge still requires exactly one matching `Origin`; native calls without that header do not use that mode. Enrollment and Server/workspace/Node identity checks apply in both cases. Version2.0.11 mounted the resolver but still required the browser-only header, so its standard-install same-machine mapping returned403; the native owner mode is a follow-up fix.

Composer wrapping and caret placement use one grapheme layout for CJK, combining characters and joined emoji. Clicking outside an active local composer dispatches that first click instead of swallowing it. The cloud composer places a real terminal caret. PTY text input, mouse focus and cursor-cell checks do not prove native OS IME composition or candidate-window behavior.

Channel and Thread render a supplied author display name before a neutral fallback. The PostgreSQL Server follow-up enriches only authors with a current authorized membership binding; old/guest/unknown identities remain unnamed. Publishing the TUI alone does not deploy this Server change.
