---
summary: Pharos TUI is the Rust foreground console for local Sessions and authorized Server collaboration; routing, message recovery and metrics freshness follow the active Node and Server capabilities.
---

# Terminal client

Run `pharos tui` in an interactive terminal. The TUI ships with the CLI and Node as one local package; it does not start a second daemon. Closing it leaves the Node service running. The Session view starts on the local Node and needs no Server login. Super Agent, Channel and remote Server actions request a human login when needed; Node enrollment and user login are separate.

This document describes the current source, including the local metrics freshness change intended for a subsequent release. It does not assert that every change is installed, published, or deployed. Component status and historical acceptance are tracked in the [component register](components.md); installation is documented in [Node installation](node-installation.md).

## Navigation and presentation

F1–F4 or Alt-1–Alt-4 select Super Agent, Channel, Session and Machine. F5 opens Settings, F6 or `?` opens Help, F7 toggles mouse capture, F8 expands content and F9 opens Details where available. Help lists the commands for the active view. Ctrl-C exits. The interface supports keyboard and mouse operation; Settings saves theme and recent-list limits.

The Session sidebar defaults to four recent projects with four Sessions per project; both limits are configurable and saved. Selecting an older Session can keep it visible. Machine → Sessions is not subject to those recent-list limits and provides the machine inventory, including explicit remote paging where supported. Sessions are grouped by project or directory. The Machine view has Statistics and Sessions tabs; its Sessions content adapts to one or two columns. Machine resource meters and provider quota cards use observed values, with `—` for unavailable data. Agent glyphs and names are terminal text, not native image logos or profile photos.

Super Agent, Channel and Thread use a conversation presentation. Coding Sessions use their own execution-flow presentation; they share basic styling and Markdown support without pretending that plain text contains tool or reasoning events. Timestamps with a known offset are rendered in local time; Details retains the source value. Unknown values stay unknown. The composer uses a solid background without an outline and aligns with the content inset. Terminal graphics, native images and avatar images are not assumed to be available.

## Data routes and authority

| View | Route | Authority |
| --- | --- | --- |
| Local Session and Machine | Loopback Node owner API | Private local owner token; no Server sign-in |
| LAN Session and Machine reads | Local owner API to the selected Node's dedicated TLS listener | Both Nodes verify the same Server, workspace, principal and active enrollment |
| Server-routed remote Session and Machine | Server owner-scoped Node APIs | User session and current workspace membership |
| Super Agent, Channel and Thread | Server collaboration APIs | User session and action permissions |

Discovery supplies address hints, not authority. LAN access is limited to the supported Session inventory/history and Machine usage reads; it does not grant arbitrary actions or an offline cross-machine grant. A failed LAN authorization does not silently select the Server route. Session and Machine can hide a duplicate cloud entry only after the owner resolver verifies the Server origin, workspace, Node identity and local host ID. A failed or expired verification restores the cloud entry; drafts and pending sends prevent an automatic route change. See [ADR-0023](adr/0023-desktop-client-and-local-first-data-routing.md) and [ADR-0025](adr/0025-local-tui-client-and-provider-capabilities.md).

Cloud sign-in is opened on demand over the current local view. Cancelling before acceptance preserves the local view and cleans up the temporary login; an accepted saved login remains available. `pharos tui --help` lists advanced Server, origin, account and workspace options without connecting. Deploying a new Server capability is separate from releasing the TUI.

## Machine observations and refresh

For the local Node, a successful hardware sample is reused for up to 45 seconds using a monotonic clock. While the local Machine Statistics view is visible, the TUI requests ordinary usage data every 15 seconds. These reads use the Node's cache and do not force a provider quota refresh. `r` or Ctrl-R requests an explicit refresh. Switching away stops the visible-view schedule; remote and LAN routes do not claim this automatic local refresh behavior. The Server route does not provide a forced remote usage refresh.

Values are observations, not guarantees of provider availability. Unknown, unsupported and invalid values are not rendered as zero; unlimited and over-quota values retain their own meanings. A dedicated VM Node and TUI were checked across the cache TTL: the sample advanced after expiry and matched the UI. That test used no Session adapter or provider login, observed three hardware metrics with partial status, and left provider quota unknown; it is not acceptance of every provider or platform.

## Sessions and messages

Opening a Session loads supported history through the selected route. Earlier local history uses the opaque cursor: Ctrl-O, Older or scrolling to the top requests the previous page. The visible latest local history is refreshed read-only while the user is at the newest content; reading older history pauses that refresh. Browsing does not itself import, resume or take over a provider Session. Discovery, readable history and the ability to send are distinct; see [Session access quirks](providers/session-access-quirks.md) for provider-specific limits.

Delivery options distinguish an owned live runtime, supported native queue and read-only access. Session creation uses the selected local Node or an authorized Server route; LAN read access alone does not grant creation. A creation with an unknown outcome is not automatically repeated; recovery after a TUI restart is not established.

Enter sends from the composer; Alt-Enter inserts a newline, and bracketed paste inserts text without sending. Drafts remain bound to their target. A send is recorded before its single dispatch. If delivery is unknown, the pending record prevents an automatic resend: Ctrl-G checks the existing receipt. After inspecting the original target, Ctrl-X twice can explicitly clear a checked pending record. A different principal cannot recover or clear another principal's pending send. A queued receipt means queued, not completed; Ctrl-B opens available queue details.

For Super Agent messages, Ctrl-P selects per-message public-action permissions, initially none. Permissions and any required target are bound to that message; Ctrl-D twice requests cancellation of its current run. An uncertain cancellation is not automatically repeated. Super Agent text streaming, when the selected Server supports it, displays temporary partial text separately from committed messages. Disconnecting or resynchronizing reads the existing run and messages; it does not rerun the model. See the [Super Agent API notes](api/superagent-context.md).

## Verification boundaries

The TUI's local, LAN and Server routes, native terminal input, platform service lifecycle and provider integrations require their own acceptance. PTY rendering and keyboard or mouse checks do not prove native OS IME composition. A local Node test is not cross-machine acceptance; a TUI release does not establish a cloud deployment or PostgreSQL worker capability. Unknown history, pending outcomes and unavailable metrics must remain distinguishable from empty or completed results.
