---
summary: The Rust TUI reads its local Node without cloud login; same-account LAN reads are being validated, while collaboration and Server-routed remote views retain their existing authorization.
---

# Terminal client

Status: macOS Apple Silicon client 2.0.4 includes the first TUI. The source changes for login popups, metric bars and recent Sessions described below are not in that published package yet. Start with `pharos tui`; the default Server is `https://pharos.constpi.com`.

Four top tabs provide Super Agent, Channel, Session and Machine views. Session opens on the local machine with its 20 most recently updated loaded Sessions. Machine → Sessions provides the full list and explicit remote pagination. Sidebar titles occupy one terminal line, truncate to the available columns with an ellipsis, and carry an Agent glyph; selection retains the original title and provider in the detail view. Super Agent and Channel provide conversation and operations controls; Machine shows observed quota and resource data.

The TUI is a Rust foreground client delivered and upgraded in the same package and version as the CLI and Node. It does not require Node.js or npm at runtime. The Node remains a background service. Closing the TUI does not stop that service. The TUI reuses existing Node and Server interfaces and does not create another background runtime or business database.

## First-version scope

| Area | Interaction |
| --- | --- |
| Super Agent | Main conversation and operations console; display available execution progress and confirmations from the Server. |
| Account and connection | Sign in on demand, select the Server/workspace, and inspect observed connection state. |
| Machines | Browse Nodes and their observed state. |
| Sessions | Browse a flat list of the selected Machine’s active Sessions, search by title, project or agent, and load history on selection. |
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

Load data for the active view and use existing message cursors for older/newer pages. Avoid polling every Session row. The [hosted Session contract](api/hosted-node-sessions.md) supports small metadata reads, but source completeness remains independent and Channel/Thread directory pagination still needs assessment. Session history currently has no paging contract; `historyUnsupported` is an unavailable capability, not an empty transcript. Browsing does not implicitly import, resume, or start an Agent.

Ratatui with its Crossterm backend handles rendering and input. Use the existing command and API behavior underneath; no additional application framework is required for the first version. Native terminal, Unicode, resize, keyboard, reconnect, authorization, and message-receipt acceptance remain open on each supported platform.

## Running the terminal client

Run `pharos tui` in an interactive terminal. The Session view starts with the local Node; it does not require a cloud login. Selecting Super Agent, Channel or a Server-machine action without an accepted user session opens a login popup over the current view. Device sign-in starts in the background; Open browser explicitly launches its validated URL. Escape or Cancel closes the popup and preserves the local view. Successful sign-in restores the requested cloud tab or machine picker; it does not automatically replay a create operation. The session is private, separate from the Node credential, and scoped to the Server and origin. One accessible workspace is selected automatically; when there are several, click one or use the arrow keys and Enter.

For another Server, account session file or workspace, use the advanced options:

```sh
pharos tui --base-url URL --origin ORIGIN --cookie-file ABS --tenant ID
```

The origin defaults to the Server URL when omitted. `pharos tui --help` does not connect or start sign-in.

Exiting during sign-in restores the terminal before waiting for temporary-session cleanup. A login already accepted and saved remains available on the next launch; cancelling before that point revokes only the new temporary login. Cleanup failure is reported after terminal restoration.

The Session view opens first. Use the top tabs or Alt-1 through Alt-4 to switch between Super Agent, Channel, Session and Machine. F2 toggles mouse capture for terminal text selection. With mouse capture enabled, use Contexts to choose a conversation, Send to submit a draft, and Permissions to choose and confirm per-message public actions. Servers without Super Agent support still provide Channel, Thread and Machine views. Type a message and press Enter to send; Alt-Enter (or Shift-Enter where supported) adds a line. Bracketed paste inserts text into the draft without sending; Tab opens the context list, and Enter selects a Super Agent, Channel or Thread. Page Up/Down scrolls, Ctrl-O loads earlier Channel/Thread/Super Agent messages when available, Ctrl-R refreshes, and Ctrl-C exits. Ctrl-P opens per-message public-action permissions, which default to none; actions other than creating a Thread require a target Thread ID. Press Enter to confirm the selection, then Enter in the message field to send. Ctrl-D twice requests cancellation of the current Super Agent run; an unknown cancellation is not automatically repeated. The Node service continues running.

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

Windows native compilation, CLI tests and device-session publication checks have passed; an interactive Windows terminal session has not. Detailed Super Agent tool-event presentation and history pagination remain separate follow-up work. Public client `2.0.2` does not contain this TUI; macOS Apple Silicon `2.0.4` does. Public Windows/Linux packages remain unfinished.

The subsequent `8759cb16` candidate passed a real cloud read-only check of Super Agent conversation, latest available run, input/window/percentage and UTC observation time. No production message or model run was created. See the [context acceptance receipt](../internal/evidence/morning-implementation-20261204/tui-context-superagent-read.json).

The `cf05884a` CLI also passed actual device sign-in/PTY exit checks against a temporary real Server: cancelling after token issuance revoked the temporary session before process exit; exiting after acceptance preserved the saved login until explicit sign-out. The terminal was restored before waiting for cancellation cleanup. See the [authentication exit receipt](../internal/evidence/morning-implementation-20261204/tui-auth-exit-acceptance.json).

The same-account LAN candidate passed local mutual-TLS rejection and revocation tests, real Server/SQLite/Node read integration, and one-host multicast discovery. Its fixed CLI `8ee4c1ac…` passed read-only PTY checks against installed Node 2.0.2: unsupported LAN is explicit, local Session/Machine views still work, and the cloud trap received zero requests. The sampled history remained an HTTP 502 error; this check does not prove readable history or the new LAN TUI path. Subsequent CI verified the PostgreSQL 18 peer reader and native Windows/macOS/Linux TLS tests. Two physical hosts and the new LAN TUI runtime remain separate acceptance gates. See [the LAN component entries](components.md#同账户-lan-只读路径2026-12-05实现验收中).
