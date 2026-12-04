---
summary: The planned TUI is a coding-agent-style Super Agent console with Channel/Thread operations, shipped in the existing local client package.
---

# Terminal client

Status: first-version scope confirmed; implementation pending. Planned entry: `pharos tui`.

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

Ratatui with its Crossterm backend is the proposed rendering/input choice. Use the existing command and API behavior underneath; no additional application framework is required for the first version. Native terminal, Unicode, resize, keyboard, reconnect, authorization, and message-receipt acceptance remain open on each supported platform.
