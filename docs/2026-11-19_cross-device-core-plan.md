---
summary: Active goal to complete and prove paired cross-device Session and Channel/Thread paths through CLI, API and Core; all UI work is excluded.
---

# Cross-device interoperability — CLI / API / Core

## Agreed scope

Reuse Machines discovery as the Session directory. Each machine owns the truth about its Sessions, Provider/native identity and execution capability; clients aggregate paired-owner observations. Cached discovery is not proof of current connectivity or permission to control a Session. Historical discovery, attach/resume capability and live execution remain distinct.

The owning Pharos backend must be online to accept send/recovery requests. Recover the same native Session where supported; never disguise a new Session as recovery or automatically repeat an operation whose outcome is unknown. Offline owners return explicit errors for actions and truthful stale snapshot metadata for supported reads. Colours, hiding and all other visual presentation belong to later UI work.

Existing signed pairing, trust/epoch checks, owner-qualified identity and transport are authoritative. No second registry, implicit credential transfer, default-profile cutover or new remote desktop/worker system is included. Channel/Thread access remains scoped separately from machine discovery; history is fetched on demand.

## Confirmed transport scope — 2026-11-20

The user clarified that the earlier product has **independent TCP Socket and Iroh paths** and requested keeping that architecture: Bonjour discovers local-network addresses for TCP; known Tailscale addresses also carry TCP; Iroh serves wide-area connectivity. Rust is the implementation language, not a transport protocol. Iroh's own direct/relay selection does not replace the independent TCP route. Current Rust cross-host startup routes only through Iroh; the TCP/Bonjour/Tailscale path is a migration gap, not accepted functionality.

Preserve one owning-machine directory and the same paired identity, trust/epoch checks, scoped authorization and request identity across both paths. Discovery cannot grant authority. A connection failure may select another route, but an unknown action outcome must not automatically execute again through the other transport. Add truthful route diagnostics through CLI/API/Core; UI remains deferred. Existing Swift TCP/Broker/SSH history is evidence to inspect, not authorization to restore retired Broker semantics blindly. Current preserved TCP evidence: `ios/PharosMobile/Services/MeshTCPClient.swift` (`NetworkLegacyMeshTransport`, `.legacyTCP`); historical route behavior: commit `f15ed27`, `Sources/PharosRuntime/LightNodeRouting.swift`; migration scope: `docs/RFC-007-rust-backend.md`.

After the in-flight typed Session control work, complete the transport seam and paired TCP path, Bonjour discovery and registered Tailscale address resolution. Verify actual LAN TCP, actual Tailscale TCP and actual Iroh paths, wrong-owner/unauthenticated refusal and route changes without duplicate actions. Report which path was observed; never infer it from available IP addresses or SSH test control.

## Execution and acceptance queue

1. **[done at explicit Core-sync boundary] Establish regressions and diagnose physical Thread transfer.** Preserve case `73a71191`; inspect the actual source/destination stores and RPC response before changing implementation. Confirm parent-main and sibling isolation and valid read authority.
2. **[implemented; native integration verified, real provider acceptance pending] Complete ordinary startup routing.** Install the existing Session owner/caller bridges on the paired transport, using local owner services at the callee and owner-qualified routing at the caller. Ensure unrelated/offline peers cannot redirect an operation to a local Session.
3. **[in progress: machine/Session commands implemented; pairing pending] Expose product CLI entry points.** Add pairing through private files and Session discovery/get/history/send/recovery through the shared API/Core contracts. Reuse machine inventory. Validate inputs before accessing files or sending requests; expose unsupported capabilities explicitly.
4. **[pending] Complete Channel/Thread cross-device paths.** Exercise ordinary CLI/API and paired Core for main streams, at least two child Threads, context windows/full reads, replies, isolation and duplicate handling. A fixture invoking transport directly establishes only the Core layer it exercises.
5. **[pending] Prove real remote Session execution and recovery.** From another paired client, complete a synthetic real-provider turn, inspect owner/native identity and persisted history, stop only the owned Agent, recover and complete a new turn without replaying uncertain work. Provider-specific unsupported/blocked paths remain explicit in the support matrix.
6. **[pending] Preserve independent TCP and Iroh paths.** Complete the confirmed TCP/Bonjour/Tailscale migration and shared paired transport seam described above; independently verify each route and uncertain-send safety.
7. **[pending] Verify offline/restart/reconnect and close out.** Confirm action refusal while unreachable, preserved stale observation timestamps, stable pairing and native Session identity, idempotency and owned process cleanup. Run affected regressions after each step, freeze tested source/binary identities, update support docs and commit verified work locally.

## Starting evidence and boundaries

- Starting committed source: `514cdfc`; existing local handoff edits belong to this task. Do not alter remote checkout WIP.
- Tailscale SSH aliases reach mac-mini and mac-air. Real paired physical Machines transport passes **37/37** checks, including owner inventory, hardware, disconnect/cache/restart/reconnect, outsider refusal and worktree preservation. Evidence: `internal/evidence/2026-11-18_machines-core-api/two-host-acceptance/owned-machines-20261119-184217-e3de6dd8/result.json`. This does not establish Session execution or Thread completion.
- The physical Channel/Thread case failed expected-transfer assertions and returned remote CLI context HTTP 404. Evidence: `internal/evidence/2026-11-18_machines-core-api/two-host-acceptance/owned-machines-20261119-184500-73a71191/result.json`. Both owned backends closed; no success or root cause is inferred.
- Existing remote Session HTTP contract tests pass **16/16** with test sources, not real remote providers: `internal/evidence/2026-11-19_cross-host-session-baseline.log`.
- At the starting revision, production startup supplied no host Session handler; caller composition existed only in tests. The starting product CLI exposed Channel/Thread commands without pairing/Session commands. These gaps are approved implementation scope.
- Remote Cursor consumers report locked login keychains on both Macs; Air Claude reports logged out. Mini has agy 1.5.9 and dsh 0.2.2-rc.3. Do not change credentials or claim local login is remote login. Continue independent work when a provider is blocked.
- Excluded: Web/Swift/Widget UI, visual offline treatment, public release/push and live user-data migration. Existing raw evidence remains under ignored `internal/`.

## Completion rule

The goal closes when the normal CLI/API/Core paths above are implemented and independently verified on physical paired machines, including actual LAN/Tailscale TCP and Iroh paths plus at least one real remote Provider Session and recovery. Tests/helpers, network reachability, inventory alone and HTTP acknowledgements cannot substitute for the observed action and stored result. Report exact Provider/version/scenario boundaries and any remaining unsupported cases; do not generalize one Provider to all Providers.

## Step 1 verified checkpoint

Transport opened `mesh/mesh/replica.sqlite3` while HTTP chat used `mesh/replica.sqlite3`. Explicit mesh-directory opening fixes identity/transport callers; populated legacy nested conversations now refuse silent cutover and require reconciliation. The regression failed before the fix. Mesh/replica/identity checks pass24 cases; strict all-target Clippy and fmt pass. Physical case `71267319` passes19 checks for child-only sync, reverse reply, CLI context windows, main/sibling isolation, duplicate idempotence, offline preservation, paired restart, SQLite integrity and remote WIP preservation. All277 source/binary/driver hashes match the frozen manifest, and final owned backends exit0. Evidence: `internal/evidence/2026-11-18_machines-core-api/two-host-acceptance/owned-machines-20261119-194003-71267319/independent-inspection.json`.

This case uses fixture pairing and one-shot Core sync while its owning backend releases the endpoint. Normal CLI pairing, live startup sync and real Agent execution are still pending. Earlier case637a0016 transferred one child but its read-only WAL inspector failed; it remains preserved.

## Paired-endpoint sync authorization checkpoint

Physical negative case `4f55f3e6` showed that an unpaired endpoint knowing the public trust-group/epoch could read a synthetic message and insert Channel metadata. The configured endpoint allowlist is now enforced before every RPC operation. The same native regression binary on Mini fails the intended assertion before the fix and passes after; the full4-test Peer Session suite passes with real native endpoint binds. Physical case `8e28b407` confirms pull/push rejection, zero messages disclosed, no inserted Channel and both worktrees preserved; owned processes exit and strict Clippy/fmt pass. Evidence: `internal/evidence/2026-11-18_machines-core-api/two-host-acceptance/owned-machines-20261119-201036-8e28b407/independent-inspection.json`.

Normal production startup always configures its paired allowlist; explicitly legacy standalone handles with no configured allowlist retain their existing contract. Product CLI pairing and real remote-provider acceptance remain pending; the startup routing checkpoint below supersedes the initial routing gap.

## Ordinary startup routing checkpoint

Normal backend startup now installs the local owning-host Session handler and paired remote Session sources on the existing authenticated transport. The owner bridge captures the original local HTTP Session service, preserving its submission/lifecycle behavior and avoiding routing loops. Blocking callbacks run outside the mesh reactor. Concurrent successful requests with the same peer/idempotency key execute once within the bounded in-memory cache; unrelated keys remain independent so a waiting request cannot prevent another request from resolving it. This does not establish durable deduplication across backend restarts or automatic retry safety after an unknown outcome.

The native startup regression fails before composition (remote HTTP404) and passes after: paired-owner get/send/history reach the owner, unknown owners are refused, and an offline owner produces an error without local fallback. It uses controlled Session services and real native endpoints, **not a real provider**. The current native peer RPC suite passes4/4; HTTP machine/remote regressions pass30/30; replica tests pass18/18. Strict all-target Clippy for the five affected crates, formatting and normal CLI/backend builds pass.

A fresh physical Mini/Air Machines regression against this composition passes37/37, including actual inventories, offline cached observations, restart/reconnect, paired identity and unchanged remote worktrees. All278 frozen source/binary/driver artifacts match. Evidence: `internal/evidence/2026-11-18_machines-core-api/two-host-acceptance/owned-machines-20261119-221539-d9b0d3bb/result.json`; native startup evidence: `internal/evidence/2026-11-19_cross-machine-core/sync-auth-native-routing-final.json`. Owned test processes were closed. Next: product CLI pairing/Session commands, explicit remote stop/revive capability, ordinary chat sync and real remote-provider recovery. UI remains excluded.

## Product CLI commands

The machine/Session commands use the same backend URL and private owner-token file as chat commands. They never read provider credentials or open a separate discovery store. JSON is passed through so observation source/time, stale flags, native identity and historical provenance stay visible.

```sh
pharos machine list --owner-token-file /absolute/path/owner-token
pharos session list --machine OWNER_ID --owner-token-file /absolute/path/owner-token
pharos session get --session peer:OWNER_ID:SESSION_ID --owner-token-file /absolute/path/owner-token
pharos session history --session peer:OWNER_ID:SESSION_ID --owner-token-file /absolute/path/owner-token
pharos session config --session peer:OWNER_ID:SESSION_ID --owner-token-file /absolute/path/owner-token
pharos session send --session peer:OWNER_ID:SESSION_ID --text-file /absolute/path/prompt --request-id UNIQUE_REQUEST_ID --owner-token-file /absolute/path/owner-token
```

`machine get|sessions|usage --machine ID` are also available. `session stop|revive --session ID` call the existing lifecycle API and preserve explicit unsupported errors; remote recovery is not implemented merely by exposing the command. IDs are URL-encoded as path segments; malformed remote identities and irrelevant flags fail before file reads. HTTP redirects and automatic retries are disabled. A request ID correlates the operation; it does not guarantee durable deduplication after a backend restart. On transport failure, inspect owner history before deciding whether to retry.

Executable CLI regressions pass15/15 (four new boundary cases); the three initial cases failed against the old command dispatcher. Strict CLI all-target Clippy and build pass. Physical case `43ea3499` passes11/11: both owners visible, native inventory identities retained, unknown-owner refusal, explicit offline snapshot and unchanged worktrees. All390 frozen artifacts match; owned backends exit0. Evidence: `internal/evidence/2026-11-18_machines-core-api/two-host-acceptance/owned-machines-20261119-222853-43ea3499/independent-inspection.json`. Earlier cf286fb0/ec6eed71 failures are retained: the fixture compared redacted HTTP metadata against raw CLI metadata; independent identical normalization matched all439/557 stable rows before the corrected fresh pass. This is product CLI inventory acceptance, not product pairing or provider execution/recovery.

Follow-up found and fixed during capability review: `RemoteSessionMergedService` omitted local-service overrides, causing config/lifecycle/attachments to fall back to unsupported defaults and absent live interactions to appear answerable. Both targeted regressions failed before the fix. The decorator now explicitly implements all current Session service methods: local operations delegate, remote operations outside the wire contract fail before touching local state, and remote questionnaire/cancellation data cannot be silently discarded. Typed remote config/stop/revive remains pending.

Verification after this fix: HTTP library168/168, affected machine/remote tests33/33 (four owner composition, ten observation, two local passthrough and17 remote HTTP), CLI15/15, strict HTTP/CLI all-target Clippy, fmt and normal CLI/backend build pass. The native paired startup test also passes on Mini with the current binary, hash `0c883f79ce46ece099c6a4a4fd29580d882d5fcba466db6d7ff3a3a2e3d42aa5`. Its supervised remote log and result independently agree, and the test process is no longer running. Evidence: `internal/evidence/2026-11-19_cross-machine-core/local-composition-native-supervised.json` and matching `.log`. All387 frozen source/native-test artifacts match. The earlier SSH observation exceeded90seconds without a durable result and remains unknown; do not count it as a pass or erase it. The supervised rerun itself finished in24.89seconds; its lingering SSH observer was closed after the durable result was independently read. No user apps, credentials or default profiles changed.

## Typed remote Session controls — verified at the controlled-service boundary

The current uncommitted step extracts existing HTTP config/capability/control DTOs into shared protocol types, retaining HTTP re-exports and JSON field names. It adds the explicit `host-session-control-v1` hello capability before `sessionConfig` and stop/revive can be used. Legacy handlers do not advertise it and callers fail explicitly rather than sending an unknown operation. Per-Session Provider flags remain authoritative; advertising the wire extension does not mean every Provider supports recovery. Remote config reads mask unsupported remote config writes, attachments and commands. The owning local service performs control operations; response identities cannot substitute another Session.

Shared RPC/API contract is0.2.1; the unchanged persistence/chat schema remains0.2.0/schema3. API contract version now re-exports protocol instead of keeping an independent literal. No data migration or UI changes are introduced. The owning-source HTTP regression failed against committed code with expected502 versus200, then passes after routing. The final controlled native test passes on Mini: typed config and stop/revive traverse the paired transport, return the qualified owning Session ID, leave the caller without a local fallback and preserve the owner's Session list without a replacement. Binary hash: `d3c458521e17a146ce41dc4444dbf1145c7c5b1ace8d3f01aeac4cc4778e94af`. Its durable result/log agree and all390 frozen source/test/driver hashes match. Evidence: `internal/evidence/2026-11-19_cross-machine-core/remote-control-native.json` and `.log`.

RPC/API tests48/48 plus three wire-extension tests pass; HTTP library168/168, affected HTTP integration34/34, core Session/replica81/81 and strict all-target Clippy across HTTP/Session/Mesh/Replica/CLI pass. CLI and normal build final checks are recorded with this step. The early contract run found one old test pinning the global version; the Session surface remainsv1 while the global RPC/API patch is intentionally0.2.1. The first HTTP test assumed a fixture status; it now compares the local snapshot before/after instead. Earlier failed attempts remain preserved. No real remote Provider recovery or TCP path acceptance is claimed by this step.


## TCP transport implementation checkpoint — 2026-11-20

`pharos-iroh` now supplies an independent `MeshTcpEndpoint`, sharing PHM1 framing and the authenticated application-handler interface with Iroh. It accepts the existing node secret and paired endpoint IDs; it creates no second identity, trust registry or Session directory. TLS 1.3 mutually authenticates RFC7250 raw Ed25519 public keys against the selected paired identity, including signature verification. Bonjour names and Tailscale addresses are routing hints only. The implementation uses rustls0.23.46 and tokio-rustls0.26.6; the explicit crypto provider avoids process-global provider ambiguity. Primary references: [rustls server raw-key resolver](https://docs.rs/rustls/0.23.46/rustls/server/struct.AlwaysResolvesServerRawPublicKeys.html), [client raw-key resolver](https://docs.rs/rustls/0.23.46/rustls/client/struct.AlwaysResolvesClientRawPublicKeys.html), and [RFC7250](https://www.rfc-editor.org/rfc/rfc7250.html).

Each exchange has one bounded deadline and no automatic retry. Failure before starting application output is distinguished from an unknown outcome after output starts. The latter must never trigger blind execution on another route. Server handshake/frame/output deadlines and a connection bound limit unauthenticated resource use; shutdown closes this endpoint's owned listener and accepted connections.

Verification uses real loopback TCP/TLS sockets:5/5 integration checks cover paired identities, wrong-owner address redirection, unpaired/plaintext refusal, lost-response uncertainty without replay and offline/pre-submit failure. A separate private-key-proof check rejects a claimed trusted public key signed with another private key; the application handler remains uncalled. Existing frame checks3/3 pass. A deliberate temporary removal of the public-key pin made the wrong-owner test fail because it received a successful response from the wrong endpoint; restoring the original source restored5/5. Source hashes before/after the fault match. Strict all-target Clippy passes. Raw logs and mutation record are under `internal/evidence/2026-11-19_cross-machine-core/tcp-*`; the rejected mutation is not part of product code.

This checkpoint proves the transport module only. Ordinary backend startup and `ReplicaHandle` still select Iroh, and Bonjour discovery, registered TCP address selection, common route diagnostics and physical LAN/Tailscale TCP acceptance remain open. Existing action replay protection is still in-memory; durable restart/unknown-action handling remains required before cross-route replay can be considered. No provider capability flag or physical acceptance is promoted by these socket tests.
