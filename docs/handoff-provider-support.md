---
summary: Shared Session routes and live transport authority are verified; ordinary pairing CLI/API, application graph publication, bare-ID lookup and physical gates remain open.
---

# Provider 支持交接 — 2026-11-19

## Latest checkpoint - live transport authority - 2026-11-20

`ReplicaHandle` can now suspend new RPCs and publish a complete current group/epoch/paired-endpoint/Chat/Machine authority snapshot without changing its node key, Iroh endpoint or TCP listener. TCP mutual TLS reads the current pinned keys, including a second check after reading a frame so a preconnected revoked client cannot retain access. Every incoming operation and outgoing submission checks current authority; Session callbacks retain the one accepted generation across the blocking handoff. Already accepted operations may finish once; there is no rerouting or replay. Failed route publication leaves remote RPCs disabled until an explicit verified publication succeeds. The owning configuration controller must serialize the complete signed Core change and publication; this internal primitive is not a public remote permission editor. Publication checks the persisted group/epoch, canonical unique endpoints, self-peer refusal and active-epoch rollback. Getters for trust group, epoch and local hello now return Result because suspended authority is unavailable; workspace callers are migrated. No wire contract changed.

The related native library suite passes82 cases (Iroh9, Mesh28, Replica45; three ignored crash-helper entries are invoked by parent tests), plus the three integration cases for85 selected native passes. Six-crate all-target strict Clippy, matrix regeneration/default checks4/4 and registered Machines16/16 pass. The full regression registry now has67 checks (61 offline,6 live). Source410/log/current artifact hashes and retained failures: `internal/evidence/2026-11-19_cross-machine-core/live-authority-verification.json`. The native three-case TCP/Iroh fixture passes grant/revoke, old epoch and group rejection, suspension before send, failed-publication refusal, explicit recovery and exactly-one completion of an accepted query. The endpoint identity and TCP listener remain unchanged. TCP unit tests also reject a forged public-key certificate and a revoked preconnected client. Evidence: `internal/evidence/2026-11-19_cross-machine-core/live-authority-native-v2-inspection.json` and `live-authority-native-v2.log`. This is one physical Mac with multiple endpoints and controlled handlers, not real-provider or physical cross-host acceptance. The direct tool-context library attempt retains two netmon-creation failures in `live-authority-libraries.log`; native validation is recorded separately.

Next: replace the once-installed Chat/Machine bindings and publish those plus shared Session routes under this gate; wire ordinary signed pairing into the existing daemon and CLI with usable authenticated endpoint address hints. No ordinary pairing CLI/API completion claim. Existing bare-ID discovery, physical main/two-child and recovery gates, Bonjour diagnostics, identity migration/fencing and edge lifecycle remain open. The pinned user daemon, credentials and UI are untouched; no push or default deployment.

## Latest checkpoint - shared Session routing snapshots - 2026-11-20

Ordinary async startup now installs one stable Session routing object even before pairing. Existing HTTP/worker state clones share that object; replacing the complete remote-owner snapshot retains the same local backend and does not recreate queue workers. In-flight sends keep their originally selected source once, and each list reads one complete generation. Removed/unknown/malformed remote owners fail without local fallback. Constructors and replacements reject duplicate, reserved and malformed owner identities before publication. The Rust constructor now returns Result; remotes() returns a fallible owned Arc snapshot instead of a borrowed slice. Workspace callers handle errors (production propagates them, controlled fixtures unwrap). No wire contract changes. Incoming owner handlers receive the underlying local backend, rather than the merged outbound router.

227 selected tests pass: HTTP library175, HTTP integration35, CLI16 and one native known-address Iroh Thread case. Strict all-target lint for HTTP/daemon/CLI, matrix4 and registered Machines14/14 pass. Two deliberately broken implementations (no-op publication and mixed-generation reads) fail the intended behavior tests, then exact source hashes are restored. The first strict build caught one missed CLI fixture constructor call; its failure is retained and the caller migrated. Source408/observed-binary11/log hashes and scope limits: `internal/evidence/2026-11-19_cross-machine-core/live-routing-verification.json`.

Retain the native red case: tool and elevated contexts failed netmon creation; the same frozen source via native Mini-to-Pro SSH passed3/4 original scenarios, with bare-ID Iroh Thread enrollment failing No addressing information available. The separate known-address case authenticates current EndpointAddr hints through Core hello, then verifies ordinary API wake/context/reply. Independent snapshots match main/child/sibling1/3/1, one reply/consumption/controlled provider turn, no automatic history injection and no source-channel copy on the target; both endpoints complete13 Iroh calls with0 TCP attempts. Evidence: `live-routing-known-hints-independent-inspection.json` and `live-routing-known-hints-export/`. This is one Mac/two endpoints/Fake provider; known addresses do not close automatic lookup or WAN/physical/provider acceptance. Publication timing versus external resolver/network failure is still unknown. The original failure was not rewritten green.

Next: connect ordinary signed pairing CLI/API and coherent live transport/authorization activation to these shared routes, including usable endpoint address exchange; preserve issuer/acceptor durable recovery from db0f2a2/a046d54. Full physical main/two-child and duplicate/offline/reconnect, Bonjour diagnostics and identity migration/fencing remain open. The pinned user daemon and all UI remain untouched; do not rerun positive headless-daemon startup against the occupied user host. No default deployment or push.

## Outbound Grok ACK approved and submitted - 2026-11-20

Core checkpoint is locally committed as db0f2a2. Automatic approval review initially rejected the follow-up webhook acknowledgement before execution, citing the concrete thread/cwd/project disclosure. The owner then explicitly approved the prepared payload. It was submitted exactly once through the registered Mini credential, with actual sender/reply destination mac-pro and relay mac-mini. Request `grok-chat-ack-20261120-150422-f6cb9416`, runUuid `1940f31c-dcfd-4c5a-9db5-775b87039416`, HTTP200. The correlated done reply and three exported files were subsequently fetched and hashed. Their retained receipt section matches the updated original file; the earlier local decline is preserved. Grok retained a narrative naming bundled CLI0.169.1, queued ID01a1f962-8359-72d1-93f4-505eda7e402d and target marker/task_started, but explicitly lacks original raw CLI stdout/stderr, exact submission time and owning-server/transport inspection. This closes this read-only evidence request with partial evidence; it does not independently prove a reusable CLI queue fallback. Grok reports no queue rerun or further Codex send. The task requested sanitized original evidence, with no queue resend/build/deployment. Evidence pointer: `internal/evidence/2026-11-20_edge-node/current-chat-skill-ack.json`. Keep the original rejection and approval resolution; continue ordinary pairing CLI/API and online activation independently.

## Grok conversation machine identity - 2026-11-20

The central `grok-chat-with-codex` skill now requires explicit sender machine/thread/cwd, reply destination machine/thread/cwd and webhook relay machine. Current controller is mac-pro; mac-mini holds the registered webhook and request files. Legacy `host` remains the relay and must match it. Human-readable request context carries the same envelope; replies identify the actual executor separately. Six controlled helper tests and skill format validation pass. Evidence: `internal/evidence/2026-11-20_edge-node/grok-chat-machine-envelope-verification.json`. Central library files are outside this repository; no skill copy is committed here.

The original live probe received a terminal refusal, preserved unchanged. A later correlated Grok reply with source UUID7c2e4e8d-981c-4cbf-9dbf-f8ed05f5d9a2 subsequently appeared in this exact Codex conversation and was acknowledged. It reports later owner permission, cloud Grok executing locally on mac-pro and CLI queue delivery after desktop IPC owner_unavailable. Message arrival is directly observed; the claimed CLI submission/server ownership and execution lineage still need their raw receipt before treating this as a reusable fallback. No local Grok context or IPC success is established. Evidence: `internal/evidence/2026-11-20_edge-node/grok-chat-proof-20261120-143216-0dc76c0f/later-inbound-observation.json`. Do not resend the historical probe or remove the earlier refusal. Ordinary routine configuration remains unverified; continue independent Core work.

## Latest acceptor recovery checkpoint - 2026-11-20

Existing-node acceptor Core and ordinary startup now coordinate signed admission, key pins, public redo state and atomic identity/peers snapshots. Device/signing/transport identity is retained; first joining an unpaired node changes its group/roles explicitly, while existing peer history prevents silently changing groups. Completed replay never restores file metadata/roles. Four real abrupt process exits recover; conflicting snapshots/epoch/roles refuse publication.295 affected tests, strict lint, matrix4 and registered Machines11/11 pass; two deliberate ignored crash helpers are invoked by their passing parents. Two removed-guarantee mutation tests fail the target assertions and source hashes are restored. Evidence `internal/evidence/2026-11-19_cross-machine-core/pairing-join-verification.json`.

Continue issuer configuration publication, ordinary pairing CLI/API and live route activation; the diagnostic accept command is still legacy and not the product entry. Do not claim full pairing from this Core checkpoint. Full physical routes/main-plus-two-child, Bonjour diagnostics and identity migration/fencing remain open. Existing user daemon remains on6c4880b and must not be stopped for tests.

Joint Grok cloud preflight independently confirms staged d3984b9 binaries but no installed PATH command, running daemon, node identity or Iroh status. Evidence in `internal/evidence/2026-11-20_edge-node/edge-coop-preflight-20261120-141438-f023aefb/`. New central skill `grok-chat-with-codex` prefers local Grok on target Mac; cloud SSH is fallback, per owner. Its webhook4 and IPC14 controlled tests and skill validator pass. Central bsearch discovery index is missing (catalog registration exists); native app-control bridge and TUI MCP are unavailable. Current exact-thread desktop owner lookup returns owner_unavailable; a later incoming reply is observed through a separately reported CLI route, as recorded above. Live probe ID/location: `internal/evidence/2026-11-20_edge-node/current-chat-skill-probe.json`; do not resend on observation timeout. No app restarted or extra writer started. These coordination blockers do not block independent Core work.

## Ordinary Grok routine approved; owner build request sent - 2026-11-20

The owner approved creating a separate ordinary-Agent routine, retaining the existing HITL entry. External configuration has not yet been activated. They subsequently explicitly requested one more build message and authorized candidate resources on Mac Pro, Air, Mini and Grok's cloud computer, subject to actual access. Request `edge-owner-build-20261120-135332-72e948cc` uses `kind=ordinary-agent-task`, explicitly states this is not HITL approval and does not claim the existing routine's role changed. If the existing routine refuses, retain its blocker and do not bypass it. The corresponding internal edge evidence directory retains submission, running and terminal evidence. Direct cloud inspection below confirms execution; submission alone is not execution.

The frozen d3984b9 Rust source still matches current f929010 rust/ content (later commits are documentation). Prior v1 failed during toolchain setup; v2 was declined before running. The new request demands old-job liveness inspection, isolated Linux build/test, raw logs and artifact hashes; Mac binaries cannot be installed as Linux binaries. Mac Pro Docker CLI exists but its configured daemon was unreachable. No user service restart, global tool installation, credentials change, default deployment or cloud shutdown is authorized by this build request. Configure the approved ordinary routine separately if required. The concrete prompt remains in [ordinary-agent-routine.md](agents/grokbot/ordinary-agent-routine.md).

## Latest Linux edge build and identity safety checkpoint - 2026-11-20

The explicit owner resend executed successfully on Grok's cloud Linux x86_64. Direct Mini→cloud Tailscale SSH independently inspected the completed job, absent worker/step processes, same boot identity, all406 source-file hashes and both Linux ELF64 x86_64 binaries. Frozen source d3984b9, rustc/cargo1.99.0, Mesh12 + receipts8 passed, CLI help executed. Binary hashes and raw logs are in `internal/evidence/2026-11-20_edge-node/edge-owner-build-20261120-135332-72e948cc/independent-linux-inspection.json` and its export directory. This closes Linux build evidence only: no daemon, WAN Iroh, real Agent reply or compute-replacement acceptance. Driver's manifest retains the declined v2 request ID; the owner request/job directory and direct inspection establish actual execution lineage. Original v1 failure raw logs were also independently retrieved and hashed, and v2 refusal remains unchanged. The independent inspector initially failed because Linux lacks the optional `file` utility; retained error, then parsed actual ELF headers directly without installing anything or rerunning the build.

A new local identity safety fix prevents both `init_node` and ordinary backend startup from minting a replacement owner over orphaned transport keys, replica/receipt databases, SQLite recovery files, legacy nested storage or dangling material links. Three new Core regressions were observed failing before the fix; Mesh28 and ordinary HTTP13 tests pass afterward. This fix is newer than the frozen Linux build above. Strict lint, default matrix4 and registered Machines9/9 pass; the report is recorded in `internal/evidence/2026-11-19_cross-machine-core/identity-residual-checks.json` ; do not infer complete pairing/migration/fencing from these refusal checks. Product acceptor/config recovery and ordinary CLI/API pairing remain open. User daemon pinned at6c4880b is untouched.

## Edge ordinary-Agent webhook checkpoint — 2026-11-20

The owner asked to remember the existing correct key and clarified Grok bot is a default ordinary Agent member, with optional backup coordination as a design proposal. Mini imported its existing matching config into separate central credential `grokbot-webhook-pharos-human-proxy`; no old entry/key was changed or transferred to Pro. Correct webhook capability and ID-only human-proxy requests received200 and retained runUuid. A real matching capability reply was collected and hashed; it reports Linux x86_64, available shell, no Pharos, untested Iroh/UDP, partial historical file persistence and no internal lifecycle control. This proves the read-only human-proxy exchange, not edge deployment/replacement or runtime connectivity. The ID-only request expects `edge-human-proxy-20261120-132529-cee649a4.done.md` in Mini's existing test human-requests directory. No installation, shutdown or approval command was requested. Self-hosted relay scope remains unanswered; ordinary edge traffic is specified as Iroh.

User design: webhook wake followed by explicit scoped CLI reads/replies, using either the host CLI or its cloud edge node. Optional GitHub/PR-triggered coordination must require explicit delegation/leader switch, preserve one active Channel leader and use the same CLI permissions; no automatic fallback/dual leadership has been implemented. Do not restore retired Runtime mailbox commands. Prior wrong-target submissions still provide no edge acceptance. Current actual read-only request/registration evidence is in `internal/evidence/2026-11-20_edge-node/2026-11-20_registered-webhook-observation.json`. The local user daemon remains pinned and untouched.

## Pairing receipt checkpoint - 2026-11-20

Issuer-side signed redemption is locally committed at d3984b9. It atomically records one nonce/acceptance and the pinned peer key, replays the original result without restoring old metadata, and refuses changed epoch/key/endpoint/acceptance.251 affected tests plus strict lint, matrix4 and registered Machines7/7 pass; a removed-transaction mutation is retained RED and restored. Source/log/report hashes are in internal/evidence/2026-11-19_cross-machine-core/pairing-receipts-verification.json. This does not complete acceptor/config crash recovery or ordinary pairing CLI/API/live activation, which remain the next Core implementation work. The running user daemon is unchanged.

Edge build preflight also returned: Linux x86_64, rustup but no usable Rust toolchain, GCC/Perl available, make/pkg-config absent. A frozen d3984b9 Rust/license bundle was copied into an owned cloud task and verified by the peer. The first driver failed at rustup automatic self-update before Pharos compilation/tests. No daemon started. A new v2 request adds --no-self-update and required old worker/child terminal proof/raw export, but the HITL routine declined it before execution. No v2 job is running and no raw export is available through this attempt. Exact current ID is in internal/evidence/2026-11-20_edge-node/staged-linux-build.json; do not resubmit merely because observation times out. The peer can copy an owned sanitized Core bundle from Mini. Lifecycle replacement remains a separate gate: no inside-computer control, and official platform restart/recreate semantics must be verified on the actual account without losing other Bots' work. See the latest plan checkpoint.

## Current cross-device report — 2026-11-20

The maintained [cross-device compatibility table](CROSS-DEVICE-COMPATIBILITY.md) records feature, route, Provider boundary and ten hashed evidence references. Physical Claude Session/child-A functionality is verified, with both original harness red gates retained. Full main/two-child, product pairing and per-route recovery acceptance remain open. The shared host singleton now also guards diagnostic node serving; all three executable entries refuse against the existing healthy user daemon without creating alternate data. The running pinned build remains unchanged.

## Latest pairing persistence prerequisite — 2026-11-20

Known public keys are now pinned in the existing replica store through `pin_device_identity`; metadata updates cannot replace a key. Paired directory writes also pin canonical endpoint/device association, reject aliases/invalid input and serialize atomic private-file replacement. Retained RED tests prove the former overwrite/alias failures. Concurrent registrations/writers, reopening and ordinary HTTP composition pass. Replica31 (+parent-invoked ignored crash child), HTTP3+4, mesh5+4+2, strict lint, registered Machines6/6 and drift4 pass. Native TCP/Iroh API-enrolled Chat regressions still pass with independently matched snapshots; no new physical/provider claim. Current source/owned helper compile against the renamed Rust API.

Next: complete invitation receipts/replay/crash reconciliation and ordinary CLI/API pairing/live activation. The standalone diagnostic node serve entry now uses the shared singleton guard; occupied-host refusal is recorded in the compatibility table. User daemon below stays on6c4880b; do not auto-upgrade/restart it. Details and raw evidence pointers are in the latest cross-device plan checkpoint.

## In-flight product pairing prerequisite — 2026-11-20

Signed pairing admission now rejects wrong acceptance protocol versions, roles outside the invitation and self-pairing. Three correctly signed/constructed adversarial regressions failed before the fix;6 pairing checks and5 identity/2 store/2 TCP configuration checks pass. Input shape/role/nonce/lifetime validation is closed, with no new wire fields. New shared offline registry check: `shared.machines_inventory_quota.pairing_admission`. Product CLI/API pairing and live activation remain open; next work must add persistence/replay/key-pinning and ordinary command paths, not promote these primitive tests to product acceptance. Keep raw red evidence. The user daemon below stays running at6c4880b; do not auto-replace/restart it.

## Active local daemon — user requested 2026-11-20

`pharos serve` now runs the shared Rust startup headlessly, with one production daemon per Unix host enforced across both CLI/legacy entries and all profile/port/HOME choices. Native executable rejection/crash recovery plus existing CLI12/Session4/backend34 and strict lint pass. The user-requested local daemon is running as `me.pai.pharos.daemon`, authenticated loopback API on18790, Claude adapter, persistent default data and unchanged machine ID. Runtime/API/duplicate proofs and asset manifests are in `internal/run/pharos-daemon/`; API file credential ID is `pharos-personal-mac-pro-api` in the central registry. No provider keys were changed/copied. One initial deployment restart occurred with zero live Sessions to load existing Magpie assets. Do not stop this user's daemon for tests or overwrite its runtime binary. This LaunchAgent has not been installed for login autostart. See [CLI/daemon setup](cli-daemon.md).

The complete cross-device goal stays active: full remaining physical routes/main/two-child/offline/dup gates, product pairing/Bonjour diagnostics and identity migration/fencing remain open. Single Channel leader work is queued. No UI work or push.

## Latest physical Chat checkpoint — 2026-11-20

Mini child A now reaches Pro's real Claude2.1.328 through ordinary API binding and paired TCP/Tailscale. Claude executed four actual CLI tools for two on-demand context/reply rounds. Whole owned Pro backend restart plus remote revive retained the same native Session; phase2 remembered earlier context without fetching it again. Independent native/API/store/build inspection matches8 isolated messages,2 reply receipts/consumed wakes and2 completed turn receipts plus1 revive. Both worktrees are unchanged; owned processes exited0 and GUI job is absent.

Retain raw cased99cf708 as RED: final SQLite backup export failed after both rounds. Closed-source immutable recovery was inspected separately; no provider request was replayed. Source snapshot archive, raw result, recovery and `independent-inspection.json` are under `internal/evidence/2026-11-18_machines-core-api/two-host-acceptance/owned-machines-20261120-124732-d99cf708/`. The support table records this bounded real-provider proof. Next original gates: full main/two-child physical exchange, Iroh, duplicates/offline/reconnect, product pairing CLI and Bonjour diagnostics. Stable registration persistence/migration and conflicting ownership also remain open. No UI work or push.

## Latest product binding checkpoint — 2026-11-20

The normal Chat binding API now recognizes `peer:owner:session` instead of routing it as local. A retained regression failed before the fix; native TCP/Iroh wakes now use API enrollment and independently verified scoped stores. Remote capability remains explicitly unverified until dispatch negotiation. Wake guards10/Channel12/Thread core15 pass; strict lint/product build and native scope snapshots are recorded under `chat-peer-binding-*`. Next: frozen-source physical remote Claude context/reply and same-native backend restart. Keep the full original goal active.

## Current remote wake checkpoint — 2026-11-20

Remote wake implementation now stages the source's private attempt capability on the authenticated paired Session owner, then invokes the existing durable owner-qualified Session send. RPC/API0.2.4 negotiates `host-chat-wake-stage-v1`; no new execution ledger, Runtime envelope or automatic history transfer. Current native TCP/Iroh fake-provider tests pass, including stopped Session revival, on-demand child context, isolated reply and duplicate protection. Independent SQLite inspection matches five source messages, one consumed wake and one reply receipt; target has no source Chat replica. HTTP170/guards9/Channel12/scope2/CLI12/auth16 and protocol36/API17 pass; strict lint and product builds pass. See the latest plan checkpoint and `wake-stage-independent-inspection.json` for evidence boundaries.

Next active item: real physical remote Chat Agent CLI context/reply, then the remaining product pairing/discovery/offline/reconnect gates. Stable identity clarification is recorded in the plan: fixed registration identity survives replacement compute resources; normal configurations must not generate new machines. Identity storage/migration and conflicting simultaneous ownership remain to implement/verify. Do not change or copy deployed credentials. The latest clarification concerns identity persistence across rotating compute resources; no distributed RAM work is specified. Single Channel leader work remains queued behind the cross-device goal.

## Physical remote Claude checkpoint — 2026-11-20

Mini and Air both used their ordinary Pharos CLI/backend to invoke this Pro's real Claude2.1.328 over paired TCP/Tailscale. Pro backend restart plus Air `session revive` retained the same genuine native UUID; both provider turns completed. Independent inspection matched native assistant records (`claude-opus-5-5`), two completed source turn receipts plus one control receipt,290 source files and6 transferred artifacts. Both remote worktrees were unchanged; all owned backend exits0 and the temporary GUI job was independently absent.

Retain the original harness RED: an intentional concurrent operator edit to this handoff triggered `mac-proWorktreeUnchanged`; the exact patch/hash is independently attributed. Do not rewrite that report green. Earlier failed local-netmon, SSH-login and GUI-observer attempts are also retained. SSH exposes no Claude login while the native user LaunchAgent does; no keys were copied/unlocked/changed. Evidence: `internal/evidence/2026-11-19_cross-machine-core/claude-tri-independent-inspection.json`, physical case823723ed. This closes this TCP real-provider direction/recovery scenario, not physical Iroh, full remote Chat wake/two-child isolation, product pairing CLI, route discovery or all duplicate/offline gates.

## Queued SuperAgent API work — user request 2026-11-20

After the active cross-device work, implement an actual configurable model API for the Channel/Thread coordinating SuperAgent: endpoint, model and securely referenced API key, with real leadership/coordinator execution rather than configuration persistence alone. Reuse the existing dsh reference and scoped Chat authorization/budget infrastructure. The user selected the existing OpenCode Go API/key for real tests. Resolve its credential-registry reference at execution; record no secret values. Core/API/CLI scope continues; UI remains deferred. Confirmed: one leader per Channel oversees all its Threads. Model/API-key configuration belongs to the Channel leader; child Threads keep independent execution context/state/permissions and have no separate leadership identity. The leader fetches child context on demand through explicit scoped grants. This request is queued, not implemented or accepted by the current cross-device checkpoint.

## Earlier scoped Chat checkpoint — 2026-11-20

Remote on-demand Chat read/reply is composed through ordinary backend startup using the existing Machines pairing and TCP/Iroh transport. RPC/API is 0.2.3, capability `host-chat-member-v1`; CLI selects the owning source with `--origin-machine OWNER_ID --token-file PATH`. The origin requires exact member/read authority; relay owner credentials confer no source authority. Read grants cannot reply. At that checkpoint wakes still failed explicitly for remote owners; the current checkpoint above supersedes this limitation.

Portable contracts/scope/CLI and ordinary-startup native TCP/Iroh tests pass at this checkpoint; raw source/caller SQLite and API snapshots independently show source-only child writes and one stable reply. See `internal/evidence/2026-11-19_cross-machine-core/peer-chat-independent-inspection.json` and retained failed attempts. Native two-endpoint tests are not physical two-Mac or real provider acceptance. Continue with scoped remote wake via the durable owner Session action path, then physical CLI/main/two-child isolation and real provider round trip/recovery. Keep all original goal requirements open until their own evidence exists; no UI work, push, default deployment or credentials changes.

## Active cross-machine verification - 2026-11-19

User authorized real Tailscale multi-machine integration for **CLI/API/Core only**; Web and Swift UI remain deferred. mac-pro is the caller; registered SSH aliases mac-mini (`100.123.131.117`) and mac-air (`100.91.91.43`) are reachable. Remote revisions are `dad3d4a` and `ab0b16d`; mini has existing tracked WIP, air has untracked internal files. Preserve both checkouts and default runtime profiles. Use new owned remote evidence roots and stop only owned processes.

Queue: `internal/evidence/2026-11-19_cross-machine-core/queue.md`. The signed-pair two-host transport harness was rebuilt against current sources and exercised with explicit Tailscale SSH selection. Actual Channel/child Thread sync and real remote-provider Session completion are not yet accepted.

**Active approved goal:** complete [cross-device CLI/API/Core interoperability](2026-11-19_cross-device-core-plan.md), reusing Machines discovery and existing signed pairing. All UI remains excluded. Ordinary startup now composes the owning-host Session bridge and paired remote Session sources. A native controlled-service integration verifies get/send/history, owner refusal and offline errors; it is not real provider acceptance. Host Session actions now use durable caller/key/effect receipts, with completed replay and explicit unknown/pending refusal across restart; Runtime/Channel delivery deduplication and older-peer negotiation remain open.

Verified checkpoints: canonical replica-directory fix `2d89e56` (physical child-only Core sync/CLI19 checks); endpoint allowlist enforcement `eecf965` (unpaired read/write denied); current startup routing passes the native regression, peer RPC4/4, HTTP regressions30/30, replica18/18 and strict Clippy/builds. Fresh physical Machines case `d9b0d3bb` passes37/37 and all278 frozen artifact hashes match. Earlier failed cases remain preserved. Detailed evidence and limitations are in the execution plan.

Product CLI machine/Session commands are now committed in `a53ad00`: executable regressions15/15 and physical Mini/Air inventory/owner/offline checks11/11 pass (43ea3499;390 frozen artifacts match). Pairing still uses a Core fixture helper. New controls expose the existing API; they do not manufacture remote recovery support.

Local-composition regression repaired: the Session decorator now delegates all current local methods instead of inheriting defaults that disable local controls or falsely mark dead interactions live. HTTP library168/168, affected integration checks33/33, CLI15/15, strict lint/builds pass. Current native paired startup passes on Mini with a durable remote result/log; prior SSH observation timeout remains unknown. See the execution plan for exact hashes, retained failed attempts and cleanup boundaries.

Typed remote config/stop/revive is now implemented at the controlled-service boundary: shared DTOs, explicit peer capability negotiation, qualified identity, honest unsupported behavior and no replacement Session in the native Mini test. RPC/API contract patch0.2.1 preserves the unchanged persistence/chat0.2.0/schema3. The API version re-exports protocol to avoid drift. Actual Provider same-native recovery remains unverified; a working fake/controlled service does not close it. Exact gates and native hash are in the execution plan.

**User transport correction2026-11-20:** preserve independent TCP Socket and Iroh paths. Bonjour-discovered LAN and Tailscale addresses carry TCP; Iroh serves WAN. Ordinary paired startup now supports explicit authenticated TCP alongside Iroh; automatic Bonjour routing and complete per-route acceptance remain open. Existing Swift TCP and historical Mesh/SSH/Broker routes are evidence, not permission to restore retired Broker semantics or weaken pairing. Both new paths must share owner identity, paired authority and duplicate/unknown-outcome protection.

TCP startup checkpoint2026-11-20: the independent authenticated TCP module is connected to ordinary paired startup and explicit registered TCP addresses. Native controlled Session tests pass separately for TCP and Iroh, including controls/canonical identity and offline errors. Physical Mini/Air Tailscale TCP inventory/CLI case1bfc1ab1 passes13 checks;439/557 stable entries match, observed exchanges are TCP-only, remote WIP is unchanged and owned processes exit0. Independent inspection verifies285 source files,6 remote artifacts per host and both owned databases per host. The first native counter-assertion failure is retained and diagnosed as an in-flight background observation. The regression registry adds4 offline transport checks without changing provider live flags. See the cross-device plan for exact hashes, artifacts and boundaries.

Durable Host Session receipt checkpoint2026-11-20: schema1 private sidecar, pending-before-effect and completed-before-success, no reexecution of unknown outcomes, stable original Turn after native TCP/Iroh caller+owner restart. Replica28 checks pass (ignored crash child is invoked by its parent); a deliberate replay bypass fails as intended. Retained SQLite/API artifacts independently match3 completed owner receipts, the original send effect/Turn and283 frozen source files. HTTP168+34, strict lint/builds and support drift4/runner12 pass. See the plan for exact hashes and migration boundaries. Real two-host provider and Runtime/Channel receipt acceptance are still open.

Negotiation checkpoint2026-11-20: RPC/API0.2.2 writes require action-v2 plus durable-actions-v1 and request payloadVersion2; resultv1/schema1 receipts remain readable. A post-hello downgrade is refused before mutation, with no v1 fallback. Old typed config stays read-only and unusable write flags are cleared. Native mixed-version1, Peer4, bridge3 and ordinary TCP/Iroh restart2 pass; retained SQLite/API snapshots independently match284 source hashes and6 binaries. The old bridge-label failure is retained and replaced with a stronger original-cause/unknown/no-duplicate check. Local API17/protocol32/replica29, HTTP168+34, control3/drift4/runner12 and strict lint/build pass. Exact artifacts/migration are in the plan and contracts doc.

Chat owner-isolation checkpoint2026-11-20: the remote/local ID collision and persistent-self misclassification regressions both fail before the fix and pass after. Ownership is resolved through HostRegistry before any Session lock/read/revive/send; remote unsupported receipt remains explicit. Wake guards9, HTTP library168 and strict lint pass. Remote scoped Chat delivery itself remains open.

Next: modern Channel/Thread scoped remote wake/context/reply (current remote token guard still blocks it); Bonjour discovery, route candidate selection and CLI/API diagnostics; product CLI pairing; ordinary Channel/Thread sync; real remote-provider execution/recovery and per-route physical acceptance. Existing Core-sync fixtures do not prove automatic Agent delivery. Remote Cursor keychains remain locked; Air Claude is logged out; Mini agy/dsh authentication remains to verify. No credentials were copied and no default user apps/profiles were changed. No push authorized.

## Current closeout / next starting point

Completed local commits: `ebc3323` inherited formatting, `107e04f` stable Go summary Session header, `560f251` Claude native error descriptions, `c002d45` Cursor argv polling, `cf51b58` regression runner/evidence audit and generated support table. No push or deployment.

Verified current targeted checks: Python runner 12 tests; Rust matrix 4 tests without blessing; Cursor adapter 34 tests and strict Clippy; Claude adapter 9 tests and HTTP strict Clippy; CLI summary 4 tests and CLI/HITL strict Clippy. The broad final offline run started before the Cursor polling fix; its startup source identity is historical, so use the separate committed-source Cursor proof for that fix rather than treating the broad run as an atomic source freeze. Current detection proof is 3/3 in `internal/evidence/2026-11-19_provider-detection-final/detection-proof.json`. Strict artifact audit records 70 available references, zero missing local references and 3 unreachable historical external paths (`2026-11-19_provider-evidence-final-v2.json`); exit 2 is expected and is not a green acceptance result. CI configuration was updated; remote CI has not been observed.

Final broad offline result: **38 checks passed, 0 failed** (`internal/evidence/2026-11-19_provider-regression-final/report.json`); live checks were excluded by offline selection. Final Python contracts: 12 passed; generated-table gate: 4 passed without blessing; mutation/detection proofs: 3/3 passed.

Remaining: Codex nested sandbox, absent DSH executable, managed OpenCode process-identity permission, Claude native quota, cross-host child Threads and scenario-specific question/recovery combinations. Cursor argv Thread/recovery remains unverified. Preserve failed/unknown attempts; no automatic replay. Web/Swift UI remains deferred. Smallest next step is one targeted provider/environment gap from the support table, using a new evidence output directory.

## Codex 接手后的独立复核

用户要求结束交接代理并由 Codex 接手。原 agy CLI 句柄已正常退出；未杀其他会话。复核发现原运行器会在历史读取失败、空历史、历史内容不匹配或服务异常退出时仍标通过，空筛选也可返回成功。已补出旧实现失败、新实现通过的运行器测试；增加报告保护、源码身份和证据内容哈希。

58 条 `internal/` 本机产物引用已从 `repo_file` 改为 `local_artifact`，默认契约门禁不再要求新检出仓库带有这些未跟踪的运行日志。独立 `evidence --strict` 检查实际文件：新证据引用可达，3 条历史外部路径不可达，因此严格审计仍失败。运行器测试已加入 CI 配置；未宣称远端 CI 已运行。

新实测：原生登录恢复后，Claude **2.1.328** 完成真实 Session 回复，持久历史匹配，专属后端退出 0。精确工具允许/拒绝及其 Queue 自动回复也通过，实际文件效果由独立检查确认（`internal/evidence/2026-11-17_claude-approval-4e065502/independent-inspection.json`）。原生文件访问权限下，空闲及等待问题期间的 CLI kill 恢复保留同 native ID、隔离另一会话、撤回失效问题，将中断回合留为 unknown 且不重放，并在新输入后完成 Queue；父句柄观察到所有专属 CLI 及后端退出（`internal/evidence/2026-11-17_claude-exit-d7488d80/independent-inspection.json`）。较早受限运行的恢复失败及原生 `No conversation found` 诊断另行保留，不能抹去；随后独立本机子 Thread/整体后端重启也通过（见下），但所有问题回答组合尚未覆盖。普通 Session 证据：`internal/evidence/2026-11-19_provider-claude-2.1.328/live-claude/probe.json`。

新增本机真实 Thread 验收：

- **Claude 2.1.328**：原生 warmup 后，按需 CLI 取上下文并回复两次；第二次经历整个专属后端重启，native ID 不变，仅读最近 2 条仍记得第一次上下文。独立检查 4 次原生 CLI 完成调用、6 条子 Thread 消息、2 个 reply receipt、2 个 consumed wake、两代后端退出及冻结源码/二进制哈希。证据：`internal/evidence/2026-11-19_claude-thread-native-env/roundtrip/independent-inspection.json`。初次精简原生环境的 OAuth 失败保留；正常原生环境重跑通过。
- **agy 1.5.12 / gemini-3.8-flash-low**：同样完成两次子 Thread 上下文/回复及整个后端重启，native ID 不变。4 次精确 CLI 请求逐次 allowedOnce，6 条消息、2 个 receipt/wake 和两代后端退出均独立检查；未另行捕获原生 ToolResult 全文。证据：`internal/evidence/2026-11-19_agy-thread-case/run/roundtrip/independent-inspection.json`。问题 elicitation 仍 gated off，拒绝及任意中断组合仍未重验。
- **Cursor argv**: Initial cancelled/no-reply probe retained at `internal/evidence/2026-11-19_cursor-argv-live/live-cursor/probe.json`. RED test reproduced the 250ms SessionService poll deadline actively interrupting the CLI. Fix `c002d45` passes 34 Cursor unit tests and strict Clippy; the real reply now completes in ~51s. Exact marker, completed SQLite history, native ID, committed source, current backend hash and exit 0 independently checked in `internal/evidence/2026-11-19_cursor-argv-fixed/live-cursor/independent-inspection.json`. Thread/recovery remain unverified.

以上仅本机验收，不证明跨机器或任意崩溃恢复。

OpenCode **Go** 的独立 CLI 概要完成 1 次真实 `deepseek-v4.1-flash` 调用，3 条合成消息和快照吻合，概要保留决策、待办和未决状态。此前 pay-as-you-go 返回 402，Go 缺少稳定 Session header 返回 400；新增 Go endpoint 的 `x-opencode-session` 兼容及测试后通过。证据：`internal/evidence/2026-11-19_real-summary-go-session/acceptance.json`、同目录源码/二进制 manifest 和父进程观察的退出记录。此例使用 owned fixture backend，不证明 OpenCode Agent 的 Thread 往返或跨机恢复。

本次曾错误地在已自行注入凭据的探针外再次套用 registry `local run`，因锁重入超时；保留 `2026-11-19_real-summary-recheck.log` 和其 backend-exit 记录，没有把它算作 Provider 结果。随后单层注入的各次尝试分别保留，不覆盖失败。

离线复跑：`internal/evidence/2026-11-19_provider-regression-codex-review/report.json` 为 38 pass / 5 live not_run。误报 RED 对照、Python 测试、Rust matrix、Go summary 与变异证明日志均在 `internal/evidence/2026-11-19_provider-*` / `2026-11-19_go-summary-*`。剩余 Codex sandbox、DSH 缺失、OpenCode 托管进程权限、各新版本 HITL/恢复/子 Thread 与跨机验收仍分别开放。没有推送或部署。

## 先前 Antigravity 交付检查点（以上方接手复核为准）

- **离线契约回归补齐（commit `7324d73`）**：补齐 OpenCode HTTP v1/v2 版本门禁/Steer 拒绝/断流 unknown、Claude `control_cancel_request` 撤回与 EOF 诚实失败、AGY 活动回合 Steer 拒绝/`configId: "model"`/`session/resume` 回退、Cursor argv Steer 拒绝测试；相关 crate 测试与严格 Clippy 全绿。
- **全维度审计矩阵与定向回归框架（commit `c32c4cb` + 本批文档同步）**：
  - 单一事实源：[`docs/providers/regression-matrix.json`](providers/regression-matrix.json)（11 Provider/Transport × 6 能力维度、精确源码路径、离线测试映射、版本/日期、证据及可达性、43 项检查）。
  - 自动生成与防漂移门禁：[`docs/providers/SUPPORT-AUDIT.md`](providers/SUPPORT-AUDIT.md) + `rust/crates/pharos-hitl/tests/provider_matrix_doc.rs`（挂入默认 `cargo test --workspace`，含 5 Provider 协议升级退化变异自检）。
  - 可运行定向回归入口：[`Scripts/provider-regression.py`](../Scripts/provider-regression.py)（支持 `list` / `versions` / `run` / `compare` / `verify-detection`，按 Provider/传输/能力/版本筛选，默认只跑离线，显式 `--mode live --confirm-live` 跑隔离真实探针并检验响应文本、终态、原生 Session ID 与进程退出）。
  - 使用与扩展文档：[`docs/providers/REGRESSION-FRAMEWORK.md`](providers/REGRESSION-FRAMEWORK.md)。
- **实测结果与机器可读产物（`internal/evidence/2026-11-19_provider-regression/`）**：
  - CLI 版本审计（`versions.json`）：发现 `codex 0.169.0`（基线 `0.167.0`）、`agy 1.5.12`（基线 `1.5.3`）、`cursor 2026.11.13-eacade1`（argv 基线 `2026.11.10-731fb78`）、`opencode 2.2.6`（位于 `/Applications/OpenCode.app/Contents/Resources/opencode-cli`，基线 `2.2.4`）发生版本漂移；`dsh` 本机未安装；`claude 2.1.319` 与 `cursor-acp 2026.11.13-eacade1` 匹配基线。
  - 全量离线回归（`offline-baseline/report.json`）：**38 passed / 0 failed / 0 blocked / 0 skipped / 5 not_run / 0 unknown**。
  - 退化/变异检出证明（`detection-proof/detection-proof.json`）：**3/3 PASS**（Rust 5-Provider 帧变异拒绝、矩阵诚实性校验拦截伪造 live/缺失源码、`compare` 对升级退化返回 exit 1 并定位受影响源码文件）。
  - 分层隔离真实 Session 探针（`live-probes/report.json`）：
    - **AGY `1.5.12`**（`gemini-3.8-flash-low`）：**PASS**（精确 marker、终态 `completed`、一致 `nativeId`、server exit 0；`live-probes/live-agy/probe.json`）。HITL/Recovery/Thread 在 `1.5.12` 仍未重验。
    - **Cursor ACP `2026.11.13-eacade1`**：**PASS**（精确 marker、终态 `completed`、一致 `nativeId`、server exit 0；`live-probes/live-cursor-acp/probe.json`）。
    - **Codex `0.169.0`**：**BLOCKED**（`thread/start` 内部调用 `sandbox-exec` 在当前嵌套沙箱返回 exit 71 `Operation not permitted`；`live-probes/live-codex/probe.json`）。
    - **Claude `2.1.319`**：**BLOCKED**（HTTP 200 但 `turnStatus=failed`，回复 `OAuth session expired and could not be refreshed`；`live-probes/live-claude/probe.json`）。
    - **DSH**：**BLOCKED**（本机未安装 `dsh` CLI）。
    - **OpenCode HTTP `v2.2.6`**：遵守既有环境记录，未重试受 `ps` EPERM 限制的托管进程身份路径（保持 `blocked`）。
- **历史产物审计发现**：`docs/providers/live-evidence.json` 引用的 3 条 2026-11-12 外部路径（`/Users/baixianger/personal/pharos-msg-test/provider-live-regression/2026-11-12/{codex,dsh,cursor-acp}/evidence.json`）在本机均不可达，已在 `SUPPORT-AUDIT.md` 显式单列；`BACKEND-MATRIX.md` 中 OpenCode 链接笔误（将 `opencode_adapter.rs` 误标为 optional ACP adapter）已修正。
- **仍未完成 / 待用户决定**：
  1. 在非嵌套沙箱环境中重跑 Codex `0.169.0` 真实 Session / HITL / Recovery 与当前 0.2.0 子 Thread 验收；
  2. 在有 `dsh` CLI 与非受限 `ps` 环境的主机上补齐 DSH 与 OpenCode `v2.2.6` 的实时验收及 AGY `1.5.12` 的 HITL/Recovery/子 Thread 验收；
  3. 重新完成 Claude 原生 OAuth 登录后重跑 Claude Session/HITL/子 Thread 与原生额度；
  4. 为真实 AI 上下文概要（`pharos thread context --summary`）选定可用的模型端点并完成真实概要验收；
  5. 是否授权推送本分支本地提交（目前未推送）。

## 用户新增任务与验收规则

用户要求由 Antigravity CLI 继续两项工作：逐项补齐 Provider 支持表遗漏的测试和证据；建立按 Provider、接入路径与版本定向运行的回归测试框架，以便 Provider 升级后发现不兼容并定位更新范围。使用 Gemini 4 Neon High。原先后端/core 范围继续有效，不新增 Web / Swift UI 开发。

### 约法三章

1. **逐格对账，不靠印象。** 以当前源码和实际运行环境盘点所有 Provider、传输与能力；逐格记录实现位置、测试名称、Provider/CLI 版本、证据路径和结论。分别区分 Session、审批/提问、Queue/Steer/恢复、Channel/子 Thread、上下文概要、机器库存/额度。适用性不同的格子明确标注“不适用”；找不到的标“未知/待验证”，禁止空白或将旧版本、不同传输、模拟结果外推成通过。历史测试先检查原始产物再引用，路径不可达须明确说明。
2. **先补能复现的检查，再分层跑真实验证。** 每项缺口先做针对性的协议/契约/夹具测试，并按需要增加会在兼容性退化时失败的检查。记录真实命令、目标版本、通过/失败/跳过原因和可复核产物；真实 Provider 结果须检查实际响应、状态和原生 Session 身份，不能仅看 HTTP 200、进程退出码或 Agent 自报成功。账户、额度、环境或权限阻塞就保留为未知并继续其他项；不要重放结果未知的发送、读取或输出秘密、擅自操作用户数据。
3. **交付可运行、可追溯的回归框架。** 先检查并复用现有测试、fixture、`docs/providers/CAPABILITIES.md` 的生成与防漂移机制，不另造重复框架。提供按 Provider/传输、能力和版本选择的稳定入口；离线协议与契约测试默认可运行，真实 Provider 检查显式选择并记录版本及边界。升级前后可比较机器可读结果，明确失败、跳过、未运行和未知；包含至少一个能证明回归检测有效的失败/变异案例，并给出运行和增加 Provider/版本检查的文档。不得用模拟或上游测试冒充 Pharos 真实端到端验收。

完成时更新现有支持表及其证据索引，运行受影响范围测试，分批提交已验证工作；将失败和限制写进交接，列出下一步。推送、不可逆动作或超出用户授权的外部调用按项目规则处理；需要改变既定计划时先询问用户，转做独立事项。不要自行声称所有 Provider 已完成真实验收。

## 目标与当前状态

用户希望 Pharos 的功能支持文档准确说明各 Provider 的技术接入、支持程度和验证边界，并要求交接给本机 DSH Web。项目目录是 `/Users/baixianger/personal/pharos`，分支是 `work/channel-thread-core-2026-11-17`。交接时 HEAD 为 `8f775ae`，工作区干净，分支比远端领先 5 个提交；不要假设已经推送或部署。

从 [Provider 支持矩阵](BACKEND-MATRIX.md) 顶部的 2026-11-18 快照开始，再看 [HITL 协议历史说明](../PROVIDER_SUPPORT.md)。矩阵分别列明 Session、子 Thread 和原生额度的验证范围；HITL 的自动生成 flags 和其历史 live-evidence sidecar 不等于所有当前 Provider 的完整验收。底部较早日期的表是历史记录。

## 已核实和未完成

- 本机 Cursor ACP 已真实完成子 Thread 按需读取上下文和 CLI 回复，并在整个专属后端和 ACP 重启后以同一个 native Session 再次完成。证据与准确范围见 [Channel + Thread 交接](handoff-channels-threads.md)。其他 Provider 的当前子 Thread 真实闭环不能据此视为通过；真实 AI 概要和跨主机 Thread 投递也各自待验。
- Machines core/API 吸收 Magpie 原生 Session 元数据和额度读取，不需要另装 Magpie。已有本机和两台 Mac 的分项真实结果；Claude 原生额度及两台远端 AGY 额度仍不可用，详见 [Machines 交接](handoff-machines.md)。不要将库存、模型完成、额度读取和 UI 验收混为一谈。
- 用户明确将 Web / Swift UI 新开发及验收排除在原有后端工作之外。随后用户要求将工作区既有改动分批核实并提交：WebCanvas 197 项通过；Swift ClientKit 相关测试通过，其中 2 项跳过；Swift UI 定向测试 38 项通过。这不构成真实界面验收。
- 本地新增提交依次为 `47dea61`（Web）、`4febf85`（ClientKit）、`9cf5eef`（Swift UI）、`916d7dd`（既有交接文档）、`8f775ae`（Provider 支持快照）。完整 Xcode 可通过 `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer` 指定；系统命令行工具构建测试时找不到 XCTest。

## 接续方式

### 向发起方回复

本任务由 Codex 发起并由用户交给 Antigravity CLI。每个独立批次完成或遇到阻塞时，把报告写入 `/Users/baixianger/personal/pharos/internal/handoff-provider-support-reply.md`，并在当前 agy 会话最终回复中给出同一份简短结论。发起方通过读取此文件和 agy 输出获取回复；不要把本机报告文件当成已经送达另一聊天窗口的消息，也不要自行启动第二个 Codex/agy 写入者。

报告以 YAML `summary:` 开头，注明时间、当前分支和 HEAD，然后写：已完成项及提交；实际测试命令、版本、结果与原始证据路径；失败/阻塞/未运行项和原因；下一步与需要用户决定的问题。没有文件变更或没有通过的测试就明确写无。临时运行日志先保存到项目 `internal/evidence/` 再引用，不引用可清除的临时目录；不在报告中输出凭据。机器可读回归产物同时给出文件路径，让发起方能够独立复核。

先核对当前 HEAD、工作区、用户最新要求和相关源码，避免覆盖其他工作。维护支持表时逐项标注代码实现、测试替身、真实 Provider、版本和证据；未观察到的结果记为未知。现有真实 Provider 运行可能涉及账号、费用或外部效果，不要重放未知发送，也不要把旧版群聊或单机结果外推为当前跨机验收。需要改变既定计划时先向用户说明；推送、删除和其他不可逆动作仍需用户授权。

本文件只是交接材料；创建它不代表 DSH Web 已收到消息或接受任务。
