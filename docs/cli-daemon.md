---
summary: One pharos CLI supplies the daemon and outbound Node connection; hosted commands use WebSocket only and the standalone HTTP worker is removed.
---

# CLI and daemon

## Directory operation traversal

Node `fs.browse` and `project.create` keep directory descriptors through traversal and final use. Every component rejects symlinks after policy authorization; listings omit symlink entries. Directory traversal requires search permission, and listing additionally requires read permission on the final directory. This path admission does not sandbox a Coding Agent or shell process. Architecture and regression entry: [architecture](architecture.md), [Tests](../Tests/README.md).

## Install and run

Install the `pharos` CLI once. It supplies the combined API/WS daemon
(`pharos serve`), the standalone Node role (`pharos serve --role node`),
the Server connection and hosted worker (`pharos node connect
--grant-file /absolute/private/grant.json --journal-dir /absolute/private/journal`).
The former standalone `pharos node-worker` command is removed.

```sh
cargo install --locked --path rust/crates/pharos-cli
pharos serve --addr 127.0.0.1:18790 \
  --data-dir "$HOME/Library/Application Support/Pharos" \
  --session-adapter claude
```

This combined mode reuses the platform data directory and allows the local API
without an owner token on loopback. Add `--owner-token-file` for bearer
authentication. The product Web UI is served by Server. The [S4 static UI
archive](../archive/pharos-web-s4/) preserves the retired implementation.

## Server connection and session transport

Run `pharos node connect` for first-time setup. It opens the browser device
authorization flow, asks which tenant to use when necessary, confirms machine
enrollment and saves a private Node credential. Later connections reuse that
credential. Explicit `--device-file` selects an already enrolled identity;
user login credentials and Node credentials serve different roles.

For the public deployment use `https://pharos.constpi.com` as both the
Node enrollment base URL and its origin, then keep those same values for
`pharos node connect`. Saved device and grant identities are bound to that
Server; do not rewrite their metadata to connect to another deployment.
HTTPS connections use WSS with certificate and hostname verification against
the bundled Mozilla roots. Plain WebSocket is restricted to loopback development.
Private certificate authorities are not currently configurable.

Server-to-Node `session.send` and `session.cancel` commands use the authenticated
Node WebSocket stream, including command receipts and cancellation reports.
The old HTTP command endpoints return `410 nodeCommandsWebSocketOnly`.
A disconnected Node reconnects its WebSocket; it never polls or falls back to
HTTP to claim commands. Browser login, ordinary reads and user-facing Session
REST requests remain HTTP; Server relays Session execution over WebSocket.

Interactive Session requests keep the original request ID and interrupt
operation ID. An `outcomeUnknown` response requires reading that receipt before
further action. Browser event subscriptions signal a resync on connection and
sequence loss; history and receipts are canonical, and events are not a durable
replay log.

Server exposes the owner operations `fs/list`, project creation, Session creation
and shell execution through the enrolled Node's WebSocket. The Node policy
bounds allowed roots and capabilities. API contract 0.5.0 requires an
`Idempotency-Key` saved by the client before submission. A newly queued operation
returns HTTP 202 with `operationId`, `status` and `receipt`; it does not wait for
execution. Repeating the same key and JSON body returns the original record
(HTTP 200), and reusing that key for a different operation or body returns 409.
Clients migrating from 0.4.0 must stop treating the POST body as the final result. Node stream protocol v2 requires upgrading and restarting the Node before the Server; older Node Hello frames are rejected before dispatch.

Read `GET …/nodes/{nodeId}/operations/{operationId}` for the durable record,
including while the Node is offline. The enrolling owner and current tenant
membership are checked on each read. A known failure to queue is `failed`
(403 for a disabled capability or 503 for an offline Node). `outcomeUnknown`
means execution may have occurred; keep the same key and reconcile that record,
never submit a replacement operation. A late final receipt can resolve unknown
outcomes. `completed` means the execution protocol finished; for shell commands
also inspect `receipt.result.exitCode` and `timedOut`.

`GET …/operations/{operationId}/stream?after={seq}` upgrades to WebSocket and
replays the Server's persisted events after that cursor. Chunk events are bounded
progress hints, and `eventsTruncated` signals their storage limit. The final
receipt contains cumulative, bounded output; read the record to recover output
missed during a disconnection. The Server does not replay the operation itself.
The Node records execution intent before effects and the final receipt before
sending it; unacknowledged receipts are sent again after reconnection. A Node
restart with unfinished execution reports unknown instead of executing it again.

Hosted Super Agent task recovery also keeps the original operation and attempt.
Before a new provider send, Node stores a nonsecret snapshot of the exact grant
mapping in its private journal. While the authenticated stream is connected,
unfinished records may query only that local Session's original request receipt.
A matching terminal receipt is reported over WebSocket; Node never submits the
provider send again. The current grant and policy must still authorize that exact
mapping. Expired, revoked or changed grants and legacy records without the full
snapshot remain unresolved; they do not prevent other valid records from being
processed. This recovery applies to unknown execution outcomes, not human-decision
holds. A model's final prose is not an execution receipt: clients must read the
task and attempt ledger before showing work as completed.

Claude sessions created by the current Node keep durable proof until their first
provider send. A never-submitted session may start after a daemon restart while
retaining its public Pharos ID; a real vendor ID resumes its existing context.
Legacy sessions without a real vendor ID or proof, and sessions with earlier
admitted requests but no vendor ID, fail closed. Empty history alone cannot prove
that a provider never received work. Pure Node lifecycle stores use v4; existing
v1/v2/v3 stores require the [offline migration](deployment/server-refactor.md),
with all Node processes stopped and a new retained backup. Combined-mode storage
and pure Node storage remain separate; migrating one does not migrate the other.
A matching Claude interruption marker confirms the turn stopped; it does not undo
prior writes or guarantee remote/background tool work has stopped.

For a native Server that loads worker configuration, build
`cargo build --locked --manifest-path rust/Cargo.toml -p pharos-server-host --features worker`.
The default build has no worker support and rejects a supplied worker file.

## Desktop control

Super Agent's `operate_desktop` tool calls Server, which sends the typed
`desktop.control` operation over the Node stream. The `pharos node connect`
process starts `agent-desktop` directly with the approved command and its
argument array. The Node returns bounded output and keeps screenshot files in
its private desktop artifact directory.

Enable the capability in the same Node policy file used by `pharos node connect`.

```sh
pharos node policy enable desktop.control --policy-file /absolute/private/node-policy.json
pharos node policy show --policy-file /absolute/private/node-policy.json
```

The Node owner publishes or extends a Channel grant with
`PUT /api/v1/tenants/{tenantId}/nodes/me/grants/{grantId}`. Use the enrolled
Node's bearer credential. Include `desktop.control` in `allowedOperations`
with `session.send`. Use a separate grant ID for desktop control when
`pharos node connect` already publishes a Session grant. For an existing API
grant, keep its Channel and raise its revision. Use revision 1 for a new grant
and set `expiresAt` to a future Unix timestamp in seconds.
`sessionRef` is an opaque reference chosen by the owner and mapped in the local
grant file to the exact local Session ID; discovery does not supply that mapping.

```json
{
  "channelId": "CHANNEL_ID",
  "sessionRef": "OWNER_SESSION_REF",
  "allowedOperations": ["session.send", "desktop.control"],
  "expiresAt": 1800000000,
  "revision": 1,
  "enabled": true
}
```

Existing v4 collaboration stores can continue to serve their existing grants.
Before publishing a desktop grant on one, use the Server host's offline
migration with a new backup path in a private directory.

```sh
pharos-server-host migrate-collaboration-v5 /absolute/server-root TENANT_ID \
  /absolute/private/collaboration-v4-backup.sqlite3 --old-binaries-stopped
```

The Node finds `agent-desktop` on its executable search path, with
`/opt/homebrew/bin/agent-desktop` as a fallback. Set
`PHAROS_AGENT_DESKTOP_BIN` in the Node's launch environment to select an
absolute executable path. On macOS, Screen Recording, Accessibility, and Automation are attributed to the
**responsible process** of `pharos node connect`, not to the ad-hoc `pharos` or
`agent-desktop` binaries. Both of those binaries are ad-hoc signed, so they do
not show up as their own apps in System Settings.

Verified 2026-12-01 on macOS 27.2 (temporary test, not a deployment):

- `pharos node connect` was a child of the existing tmux server. That server
  had been started on 2026-11-27. The process environment had
  `__CFBundleIdentifier=com.anysphere.sand`.
- System Settings listed only Terminal under Screen & System Audio Recording.
  Node and agent-desktop were not listed, and nothing prompted to add them.
- `permissions` still reported Accessibility and Screen Recording granted.
  Finder and Ego Lite screenshots through `operate_desktop` worked.
- Temporary testing can keep using that inherited Terminal grant.
- Do not add the ad-hoc `pharos` binary with the + button. Its code identity
  changes on every rebuild (the 2026-12-01 binary was
  `pharos-31d9a303d86f995e`), so the list entry would not reliably match the
  next build.
- `operate_desktop` rejects `--request` and `--guide`. The Node does not write
  the TCC database and cannot turn the system toggle on.

After real deployment the Node must not sit under Terminal. A Developer ID
signed Node app with a stable bundle ID, itself the parent that starts
`agent-desktop`, is what macOS should put in the list so the user can enable
it. How that request and first-run prompt should work is in
[desktop design, Install and first-run](desktop/design.md#install-and-first-run-flow).
The `permissions` operation only reads permission status.

## Best-effort agent hooks

`pharos hook -- <client command arguments>` runs the same executable with a one-second deadline. It forwards stdin (so `session status` can read vendor hook JSON), discards stdout and stderr, and exits successfully for invalid arguments, command failure or timeout; a timeout kills and reaps the child process group. Only client command roots are accepted, so hooks cannot start `serve` or another hook. It does not retry: a timed-out request may already have been accepted, and a successful wrapper exit does not establish delivery. Normal CLI invocations retain their normal errors.

Failures may append a short category to the private `hook-diagnostics.log` in the existing default Pharos data directory, up to 64 KiB; log failure is ignored. Symlinked directory components suppress this diagnostic. No command arguments, input or output are logged. The exact retired forms `mesh mark --hook`, `mesh unread --hook-stop`, and `mesh unread --hook-post-tool` silently report a retired category; they do not perform mesh actions. Migrate old hook configuration to a supported client command. `mesh session-start` remains an ordinary unsupported command.

For a Codex hook, configure an asynchronous command, a harness deadline, and a shell-level guard around the executable as well. This covers a missing executable, an OS loader failure, or an older binary without the wrapper. The following example is illustrative; the token path is the only per-install secret. Vendor stdin supplies `session_id` and `hook_event_name` (see [ADR-0016](adr/0016-agent-status-via-hooks.md)):

```json
{"hooks":{"Stop":[{"matcher":"*","hooks":[{"type":"command","async":true,"timeout":3,"command":"pharos hook -- session status --owner-token-file /private/path/owner-token >/dev/null 2>&1 || true"}]}]}}
```

`pharos session status` posts a display-only observation to `POST /api/v1/sessions/status` with `{ "vendorSessionId", "state", "hookEventName"?, "vendor"? }`. It never carries prompt or tool payloads. Without explicit `--session`/`--state`, it reads non-TTY stdin (or `--from-hook-stdin`) and maps `hook_event_name` to `idle|working|waiting_human|offline|unknown`. Node later translates `vendorSessionId` via the local binding table and drops unbound sessions. Through `pharos hook --`, failure or timeout remains silent and exit 0. Vendor maps: [ADR-0016 companion](adr/0016-vendor-hook-status-mapping.md). Zero-touch global examples and verify: [agent-status-hooks](operations/agent-status-hooks.md), `examples/hooks/`, `Scripts/verify_agent_status_hooks.py`. This documentation does not enable project hooks.

The Rust Core owns Machines, Sessions, Channels and child Threads. Agents operate it through the CLI or API. Web and iOS are human clients of the same Core and state. The daemon does not require either UI.

Build and start:

```sh
cargo build --manifest-path rust/Cargo.toml -p pharos-cli
rust/target/debug/pharos serve --session-adapter claude --owner-token-file /private/path/owner-token
```

`serve` stays in the foreground for a user service manager to supervise. It defaults to `127.0.0.1:18790`. `--addr`, `--data-dir`, `--session-adapter` and `--owner-token-file` configure it. Non-loopback API listeners require a token. Use a private registry-backed token file; never put the token value in arguments. CLI clients use the same file:

```sh
pharos machine list --owner-token-file /private/path/owner-token
pharos session get --session peer:OWNER:SESSION --owner-token-file /private/path/owner-token
```

`PHAROS_ADDR`, `PHAROS_DATA_DIR` and `PHAROS_SESSION_ADAPTER` configure the headless entry. `/health` stays public; API routes retain the existing bearer/scoped-member authorization. `/` and `/workspace.html` do not expose a UI. Provider actions use the explicitly selected adapter; unsupported actions still fail.

The daemon acquires a fixed Unix host lock at `/tmp/me.pai.pharos.daemon.lock` before opening application data or starting provider/mesh work. The file contains no credentials. It is independent of HOME, TMPDIR, listener ports and data directories. The shared Mesh Core lease guards `pharos serve` and diagnostic `pharos-mesh-node serve`. A second production daemon exits with `already running`; changing these options cannot bypass ownership. Never delete the lock file: replacing its inode would defeat mutual exclusion. The OS releases the lock after a crash. The implementation uses [Rust File locking](https://doc.rust-lang.org/std/fs/struct.File.html#method.try_lock); executable acceptance separately proves refusal, crash recovery and identity retention on the tested host.


Ship `pharos-magpie-reader`, its license and the existing `pharos-magpie-quota-js/` assets beside the executable to retain native discovery/quota functionality. Keep their provenance and licenses. Do not transfer provider credentials between hosts.

Validation on a host/VM with no production daemon running:

```sh
cargo test --manifest-path rust/Cargo.toml -p pharos-cli --test headless_daemon
```

This intentionally cannot start a second production daemon on a machine already running one. Do not stop a user's daemon to make the test pass. The test starts real durable services without a provider, checks API/CLI behavior and absence of UI routes, rejects a different HOME/data-dir/port, kills only its own child and verifies restart with the same identity.

## Pair running nodes

`pharos pairing` talks to the running daemon's owner API. It reuses the node's persisted identity and signed trust journals. It does not start another daemon or grant Channel/Thread membership. All commands require an absolute private `--owner-token-file`; add `--base-url` when addressing a listener other than the default. Each file below is an absolute path in a private directory, and each output path must be new.

On issuer A:

```sh
pharos pairing status --owner-token-file /private/path/owner-token
pharos pairing invite --out /private/path/invitation.json --owner-token-file /private/path/owner-token
```

Privately transfer that invitation to B using an owner-approved channel. On B:

```sh
pharos pairing join --invitation-file /private/path/invitation.json --out /private/path/join-result.json --owner-token-file /private/path/owner-token
```

Privately return the complete join result to A. On A:

```sh
pharos pairing publish --invitation-file /private/path/invitation.json --acceptance-file /private/path/join-result.json --out /private/path/publish-result.json --owner-token-file /private/path/owner-token
```

The invitation defaults to `host,replica` roles and ten minutes. `--roles` and `--lifetime-ms` configure issuance; lifetime is between one second and one day. Signed Core validation still decides whether the current issuer may grant the requested roles. Invitations contain sensitive nonces; join results contain the signed acceptance and endpoint contact. Keep all these files private. Inputs must be owned by the current user, be regular files, have no group/other access and not be final-component symlinks. Outputs are created mode0600, never overwritten, and retained even after an HTTP or write failure. Stdout gives only the result-file location and runtime outcome, not the invitation or acceptance. The CLI does not follow HTTP redirects or retry requests.

Successful signed admission and runtime activation are separate outcomes. If admission persisted but publication failed, the CLI retains the complete private result, reports an activation error and exits unsuccessfully. Inspect the retained result and current configuration before taking another action. An empty output reservation or a transport failure means the outcome is unverified; never automatically issue or replay another mutation. After correcting a known configuration/storage problem, explicitly reconcile the existing admission:

```sh
pharos pairing activate --owner-token-file /private/path/owner-token
```

Activation publishes verified Session, Chat and Machines routes into existing API/worker consumers. It keeps the current endpoint key, identity and TCP listener. A failed activation disables new remote RPCs until explicit recovery; previously accepted work may finish once. Replaying an issuer receipt cannot re-add a removed peer through contact metadata. Admission and contact publication are separate durable updates: a crash between them can leave an admitted peer without usable contact information.

`status` reports `unbound`, `active`, `inactive` or `closed`, the bound endpoint ID, and transport counters/listener diagnostics when bound. `active` means the local configuration was published; it does not prove a peer is online, a provider is authenticated, or a Thread is authorized. Unpaired startup binds no mesh endpoint until an explicit pairing/activation operation needs it. Daemon shutdown closes its currently owned endpoint, including one created after startup.

Node API equivalents (local loopback daemon; formerly Owner): `GET /api/v1/pairing/status`; `POST /api/v1/pairing/activate`, `/invitations`, `/join`, `/publish`. Successful responses use `Cache-Control: no-store`. Scoped member credentials cannot invoke these controls; the existing owner bearer policy applies, including the existing unauthenticated loopback mode when no owner token was configured. CLI pairing always requires its token-file flag.

Pairing currently exchanges Iroh contact hints. An explicitly configured TCP hint selects TCP; the application does not automatically fall back from TCP to Iroh. Iroh's own direct/relay path selection remains inside Iroh. Neither pairing nor route activation proves full physical cross-host acceptance; consult the [cross-device compatibility table](CROSS-DEVICE-COMPATIBILITY.md).

## Scoped agent context and Codex diagnostics

For remote main-stream history, use `pharos channel read --channel ID --token-file PRIVATE_FILE --origin-machine OWNER --limit 20`; omit `--as`, which selects the distinct member inbox route and is not exposed by the current remote history relay. Child history uses `pharos thread recent --channel ID --thread THREAD --token-file PRIVATE_FILE --origin-machine OWNER --limit 20`. Pass the owning local daemon's `--data-dir` where needed. Pairing does not grant these scopes. Thread history stays on demand; it is not automatically injected into wake messages. Trusted task authorization must be established separately from untrusted Chat contents.

`PHAROS_CODEX_TRACE_TURN_STATUS=1` enables native thread/turn ID and status metadata on stderr for debugging thread/read polling. It is disabled by default and does not log message bodies or token values. It does not repair or guarantee recovery from provider cancellation. Native approvals/questions are attributed only by an exact unique provider threadId match; uncorrelated requests must not be treated as another Session's request.

Codex stdio reads use a real pipe deadline, retaining partial JSON frames between reads. Session polling uses the same vendor `thread/turns/list` fallback as delivery when embedded history is empty or unsupported. A provider observation failure is distinguished internally as `providerObservationFailed`: the canonical turn becomes `unknown`, and submitted work is not automatically replayed. A slow turn or unanswered approval alone is not a provider failure. Non-success terminal observations emit `pharos_codex_terminal` metadata to stderr even with verbose tracing off; this records thread/turn IDs, vendor status and thread status, without prompt/output/error bodies. For newly submitted Codex turns, only a native `turn/completed` event matching the exact provider Thread ID and Turn ID confirms a terminal status. Missing, foreign or conflicting IDs are rejected. History can enrich items and serve historical queries, but reconstructed terminal history alone cannot end a submitted live turn; its raw status remains available for diagnosis. Summary-only terminal events use the matching streamed final answer, never commentary or a foreign Thread's content. An interrupt ACK alone is not a cancelled outcome. Terminal metadata identifies `native_event` versus `vendor_history` as its source. These safeguards do not retrospectively establish the cause of the retained historical cancellation or child-turn stall.

## Select an existing paired route

Read or explicitly change the transport for an already paired machine through the running owner API:

```sh
pharos pairing route --machine PEER_ID --owner-token-file /private/path/owner-token
pharos pairing route --machine PEER_ID --transport tcp --host peer.local --port 43127 --owner-token-file /private/path/owner-token
pharos pairing route --machine PEER_ID --transport iroh --owner-token-file /private/path/owner-token
```

`--host` may name a Bonjour `.local` host or a registered Tailscale address. Obtain the actual remote TCP port from that owner's `pairing status` response (`transport.tcpLocalAddress`). The existing `<data-dir>/mesh/tcp-listen.json` configuration can fix its listener port; an ephemeral listener may change after restart. This explicit command does not discover or automatically refresh addresses. Use the bounded Bonjour observation below to obtain service candidates; discovery never selects a route.

The command updates the existing paired record's address hint and republishes the current shared Session/Chat/Machines routes. It preserves the pinned endpoint, device identity, group, roles, listener and existing action receipts. Unknown or removed machines cannot be enrolled through this command. New requests use the selected route; already accepted work keeps its original route once. Changing routes never retries a task, and a configured route is not proof of connectivity.

Node API: `POST /api/v1/pairing/route` with `{"machineId":"PEER_ID","route":{"transport":"tcp","host":"peer.local","port":43127}}`, or `route:{"transport":"iroh"}`. `GET /api/v1/pairing/route/{machineId}` reads committed configuration and runtime activation state. Unknown fields and invalid addresses are rejected. These endpoints use the existing owner bearer policy and return `Cache-Control: no-store`.

If route persistence succeeds but activation fails, the response reports `activationError` and the CLI exits unsuccessfully. Read the route and runtime state before explicit reconciliation with `pairing activate`. Do not replay an action whose outcome is unknown. Routes and group permissions are independent; this command does not grant Channel/Thread access.


## Observe Bonjour service candidates

```sh
pharos machine discover --wait-ms 2000 --owner-token-file /private/path/owner-token
```

Node API: `POST /api/v1/machines/discovery` with `{"waitMs":2000}`. The default is 2000 ms; allowed values are 250–10000 ms. Concurrent scans on one daemon fail with a conflict rather than replacing each other's subscription. Cancellation releases the scan slot. Responses use `Cache-Control: no-store`.

An active mesh runtime advertises `_pharos._tcp.local.` using its existing machine ID, pinned Iroh endpoint key and TCP listener. The service instance is new for each discovery runtime; it is not the persistent machine identity. Unpaired discovery alone starts a browser, not a mesh endpoint or an advertisement. Multicast availability and firewall policy can prevent discovery without disabling the existing authenticated routes.

Candidates expose addresses, TCP port, observation time, runtime instance and duplicate identity conflicts. They always report `authenticated:false` and `reachability:unverified`. `pairingMatch:matchesPairedRecord` only compares an advertised key against the current directory; the actual transport handshake must still authenticate it. Discovery neither enrolls peers nor changes routes, roles or Channel/Thread scopes. Select a candidate explicitly with `pairing route`; stale service-cache entries are not proof that the owner is online. `windowComplete` means the bounded scan finished, not that every LAN node was found.


## Preserve identity during edge recovery

A registered node generates its machine identity once and reuses it thereafter. An offline runtime keeps its registration, pairing and timestamped stale observations; it is not automatically forgotten or assigned a new ID on reconnect. Put `--data-dir` on a persistent volume or in the cloud snapshot; restoring only the project checkout is insufficient. Resource and IP replacement do not change that persisted identity. The accepted edge workflow has one active copy at a time and introduces no online ownership authority.

Back up the complete stopped Pharos data directory, including mesh identity/signing/transport keys, paired records, journals, stores and receipt ledgers. Provider-native Session data has its own persistence requirements; a machine identity backup alone cannot restore an Agent's conversation.

Once a persisted transport profile has been opened, a missing `mesh/iroh-secret.key` causes an explicit recovery error rather than generating another endpoint identity. Corrupt keys and dangling key links also fail without replacement. A crash after creating the endpoint lease but before writing the first key requires explicit recovery. Restore the original key from a verified backup; do not delete the persistent `iroh-endpoint.lock` to force regeneration. First key creation uses a private exclusive file and syncs its contents before binding.

Existing valid key files continue to work, including when moved with the stopped profile to a different directory or host. This local safeguard cannot detect loss of both the lease evidence and key, nor can it fence a second host carrying a complete cloned identity. Local host/profile locks do not provide cross-host mutual exclusion. Do not run both copies during compute replacement; distributed duplicate-identity fencing is not implemented and is outside the accepted one-active-copy recovery workflow.

## Discovered historical Session recovery

Magpie's pinned native readers supply provider identity, native Session ID and an explicit resume/read-only verdict. Pharos preserves those fields and routes recovery through the registered adapter for that provider; it does not execute the reader's resume shell text. Discovery alone does not imply that the provider is installed, authenticated or capable of recovery.

Prefer the exact owner-qualified ID returned by discovery (`discovered:<provider>:<machine-id>:<native-id>`). A bare native ID is accepted only when it identifies one discovered record. Ambiguous aliases are rejected; explicit read-only/no-resume histories cannot become managed Sessions. An unavailable provider or storage failure never falls back to the default provider. Actual provider recovery and cross-machine behavior require their own live evidence beyond the offline routing contract.

Use `pharos session config --session ID` before reviving a discovered history, including an owner-qualified remote ID. A known history returns a read-only view with no invented current mode/model or writable configuration fields. `capabilities.revive` reflects the selected installed adapter's protocol support and the stored read-only/provider identity; it does not prove login, native-file availability or eventual completion. An unconfigured backend, unavailable provider, incompatible single-provider backend or explicit read-only history reports false. Unknown/tombstoned IDs remain 404 and ambiguous native aliases fail 400. The query never promotes a history to a managed Session or starts a provider turn. Other Session operations still require their existing managed-state checks.

`pharos session history --session ID` reads canonical turns recorded by Pharos, locally or through the paired owner. Discovery does not import the provider-native transcript. For a known discovered history with no managed turns, this read explicitly fails with HTTP 502 `unsupportedOperation` (the API explains that native history is not imported; the CLI prints the safe error code); it never attaches or revives the Session to perform a read. Unknown or tombstoned identities remain 404; ambiguous native aliases return 400. Explicit recovery preserves the native provider context, but subsequent history output contains only the Pharos-managed turns.
