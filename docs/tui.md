---
summary: The TUI is a coding-agent-style Super Agent console with Channel/Thread operations, shipped in the existing local client package.
---

# Terminal client

Status: first version under validation. Start it with `pharos tui`; the default Server is `https://pharos.constpi.com`.

The main experience follows the user's Claude Code / Codex / Gemini CLI reference: a Super Agent conversation with execution progress, tools and confirmations, plus selectable Channel/Thread work contexts. Machine administration is a secondary view.

The TUI is a foreground client delivered and upgraded in the same package and version as the CLI and Node. The Node remains a background service. Closing the TUI does not stop that service. The TUI reuses existing Node and Server interfaces and does not create another background runtime or business database.

## First-version scope

| Area | Interaction |
| --- | --- |
| Super Agent | Main conversation and operations console; display available execution progress and confirmations from the Server. |
| Account and connection | Sign in, select the Server/workspace, inspect pairing and connection state. |
| Machines | Browse Nodes and their observed state. |
| Sessions | Browse a selected Machine/Project, select one Session, and display available metadata and history. |
| Channels | Browse Channels and read their messages. |
| Threads | Expand a Channel, select a child Thread, and read its messages. |
| Replies | Send human messages in a Channel or Thread using the selected account's Server authorization. |

Human login, Node enrollment, and Node execution authority remain separate. Reuse the current device-login and private credential storage behavior. Product installation must not depend on the developer's credential tooling.

Load data for the active view and use existing message cursors for older/newer pages. Avoid polling every Session row. The [hosted Session contract](api/hosted-node-sessions.md) supports small metadata reads, but source completeness remains independent and Channel/Thread directory pagination still needs assessment. Session history currently has no paging contract; `historyUnsupported` is an unavailable capability, not an empty transcript. Browsing does not implicitly import, resume, or start an Agent.

Ratatui with its Crossterm backend handles rendering and input. Use the existing command and API behavior underneath; no additional application framework is required for the first version. Native terminal, Unicode, resize, keyboard, reconnect, authorization, and message-receipt acceptance remain open on each supported platform.

## Running the terminal client

Run `pharos tui` in an interactive terminal. If there is no saved user session, the CLI opens the existing device sign-in flow. The session is private, separate from the Node credential, and scoped to the Server and origin. One accessible workspace is selected automatically; when there are several, choose a number.

For another Server, account session file or workspace, use the advanced options:

```sh
pharos tui --base-url URL --origin ORIGIN --cookie-file ABS --tenant ID
```

The origin defaults to the Server URL when omitted. `pharos tui --help` does not connect or start sign-in.

The Super Agent conversation opens first when available. Servers without Super Agent support still provide Channel, Thread and Machine views. Type a message and press Enter to send; Alt-Enter (or Shift-Enter where supported) adds a line. Bracketed paste inserts text into the draft without sending; Tab opens the context list, and Enter selects a Channel, Thread, Node or Session. Page Up/Down scrolls, Ctrl-O loads earlier Channel/Thread/Super Agent messages when available, Ctrl-R refreshes, and Ctrl-C exits. Ctrl-P opens per-message public-action permissions, which default to none; actions other than creating a Thread require a target Thread ID. Press Enter to confirm the selection, then Enter in the message field to send. Ctrl-D twice requests cancellation of the current Super Agent run; an unknown cancellation is not automatically repeated. The Node service continues running.

A send whose result is unknown is kept in private local state. Retry the same message using the same login to reuse its request ID; Ctrl-G checks the Super Agent or Channel receipt. Thread sends have no receipt endpoint. If a receipt cannot resolve any pending send, inspect its target conversation and press Ctrl-X twice to clear it only after checking. A different principal cannot recover or retry an earlier pending send; a renewed login for the same principal can. The application allows one TUI writer per saved login.

The Node view reads the first available inventory page and reports when more rows exist or completeness is unknown. Session history is requested only on selection; an unsupported or failed history remains an error. Paging the Node inventory, login inside the screen, native Windows terminal acceptance, and display of detailed Super Agent tool events remain open.
