---
summary: Machines core/API uses pinned native Session and quota readers in combined and split Node startup; deploy both reader artifacts beside the backend and preserve source observation reasons.
---

# Machines core and HTTP contract

This pass implements backend/protocol behavior only. Web, Swift, Widget and CLI source changes are excluded. Existing Sessions and Threads work is preserved. The later real local Cursor Thread context/reply/restart proof is recorded separately in [handoff-channels-threads.md](handoff-channels-threads.md); it does not close Machines remote-owner transport or cross-host acceptance.

## Current Goal amendment — 2026-11-18

Core and API only; Web/Swift/Widget/CLI UI remain deferred. The user approved direct reuse of suitable Magpie implementations in the remaining Machines feature instead of architecture-only imitation. Inspect and pin upstream source, callable contracts, license and tests; count actual upstream behavior/tests as evidence while independently verifying Pharos integration and owner/freshness semantics. Current research revision: `88b65d7584a542222dd6314298a467375c6823af`. Source inspection is not an upstream test pass or a Pharos integration result. Existing host trust and identity remain Pharos's authority; do not invent a parallel pairing system. [Active work and acceptance checklist](handoff-machines.md#active-goal--machines-coreapi-only-2026-11-18).

### Capabilities absorbed into Pharos

The user's clarification requires native integration: users install Pharos, not a separate Magpie app or service. Reuse pinned libraries/plugins behind the existing Pharos core API, with licenses and reproducible builds. Native account sources stay on their owning machine; remote callers use Pharos's paired transport.

| Magpie capability | Pharos decision and boundary |
| --- | --- |
| Native Session discovery, current storage formats and deduplication | Embedded pinned Go library helper; implemented and committed. Metadata only, read-only snapshots, explicit unknown completeness. |
| Native resume command/read-only capability | Persist upstream capability as metadata; implemented. Listing never runs a resume action or migration. |
| Observed Session tokens | Preserve optional source observations; implemented. They do not become account billing or quota. |
| Native account quota, plan, windows, resets and balance | Active implementation through embedded library and current Cursor plugin; no external Magpie daemon dependency. Passive reads use private Pharos cache; explicit refresh reads only the selected native sources. |
| Current Cursor quota implementation | Reuse `@magpie-community/opencode-cursor-auth`0.2.48 at community revision `62645eceb78daf84e95e41acb1ddaf02b403daae`; upstream retired its built-in. Do not re-enable the deprecated implementation. |
| Quota cache, original source time, typed units and failure state | Preserve these semantics at Pharos's boundary and test independently. Never stamp an old reading with response time. |
| Incremental native inventory cache | Reuse the library's cache under the Pharos profile; preserve existing Pharos tombstones and identities. |
| Hardware and remote ownership | Existing verified Pharos implementation remains authoritative; no second machine registry or remote credential forwarding. |
| Native conversation history/search and detailed account call history | Candidates for a separate scoped task; no new endpoint or content collection is implied by this Machines integration. |
| Model gateway/routing, account switching, credential import/migration, auto-reset/spending and plugins unrelated to supported providers | Outside this backend Machines task. No normal Magpie CLI startup or provider catalogue discovery is used as a shortcut. |

Native quota source is committed through `3645b6d`, including current AGY support, cancellation/reason fixes,935Rust passes and49/49physical checks; the gateway evidence below remains valid only for that earlier adapter. The Cursor upstream tests run with a documented Node test/assert import adapter and the original offline guard:55tests pass; the initial adapter's two assertion-compatibility failures are retained separately. This is upstream behavior evidence, not Pharos runtime acceptance.

## Hardware checkpoint — 2026-11-18

Source `40ac1e9` uses one requested interval of per-processor Mach CPU counters instead of summed process averages. The CPU percentage includes every logical processor’s user/system/nice/idle tick deltas and is already normalized across the host; optional `cpuSampleWindowMs` carries actual elapsed time, normally at least250ms. No tick progress, missing/changed topology or an invalid interval produces no CPU value. There is no persistent sampler, process enumeration or weakened PID guard. Legacy imported CPU samples without an interval remain readable without implying interval semantics.

Memory used is active+wired+occupied compressor pages, with the actual VM page size and checked arithmetic; missing components or used greater than physical total are unavailable. This is not Activity Monitor App Memory. GPU values must be finite within0..100. Disk used is root-filesystem total minus available, with checked byte conversion; APFS shared-container semantics still apply. Passive requests reuse a sample and explicit refresh obtains a new one.

Exact-source verification:919Rustpasses,0failed/ignored,15known environment filters,90harnesses; strict workspace Clippy, fmt and normal backend build pass. `internal/evidence/2026-11-18_machines-core-api/hardware-final-verification.json` records source and binary hashes plus preserved1241UI/client files and77unrelated WIP paths. Updated exact-binary actual mac-mini/mac-air acceptance passes31/31checks, including both CPU intervals/sources and independent memory/disk totals,194/96native Session records, owner transport, refresh, durable disconnect cache, both restarts, reconnection and unpaired refusal. Every owned backend exits0 and both original worktrees remain unchanged. Physical result: `two-host-acceptance/owned-machines-20261118-203507-e8236c07/result.json` under the same evidence root. Primary bindings were checked against SDK27.2 Mach headers; the macOS-only dependency is mach2 0.7.0.

The discovery audit separately runs24pinned upstream tests and identifies CLI startup migrations/account probes and inventory truncation. That feasibility helper was subsequently integrated as the pinned native reader described below. The audit remains upstream/feasibility evidence in `discovery-interface-audit.json`.

## Native Session discovery reuse — implementation checkpoint

The backend invokes the private `pharos-magpie-reader` process, built against Magpie `88b65d7584a542222dd6314298a467375c6823af`, instead of duplicating current vendor parsers. `Scripts/build_magpie_reader.py` archives that exact Git object, overlays the small Pharos entry point/storage-access seam, runs its tests, then builds with the upstream module sums and no toolchain download. The binary, adjacent MIT license and provenance manifest are build artifacts. Its native parser source remains upstream; the overlay routes live SQLite reads through upstream snapshots, scopes temporary cleanup to its own directory, and skips account/provider alias/pricing resolution. It never runs normal Magpie CLI startup, configuration migration or vendor/model calls.

Build from the repository with Go1.26.8+ available:

```sh
python3 Scripts/build_magpie_reader.py
```

An existing Git checkout containing the pinned object can be supplied with `--source-dir /absolute/path/to/magpie`; only that object's archive is built, including when the checkout has unrelated dirty files. `--go /absolute/path/to/go` selects an installed toolchain. The default output is beside the debug backend at `rust/target/debug/pharos-magpie-reader`; use `--output` beside a different backend build when needed. The normal backend discovers this sibling or accepts the explicit absolute executable `PHAROS_MAGPIE_READER`. A configured invalid path fails startup; a missing optional sibling retains legacy bounded records with `partial` status and `magpie_session_reader_not_installed`, rather than claiming current-format completeness.

Only the owning reachable machine invokes its local reader. One on-demand process runs at a time, with bounded IPC, a30second deadline and owned-child cleanup. A slow owner remains subject to the remote transport's separate12second deadline; a first local inventory read can warm its incremental cache before remote reads. Magpie's supported portable mode keeps its own settings/cache under this backend profile, using a verified executable copy; native HOME/XDG roots are unchanged. Account discovery is disabled before process startup and by the private settings policy. The reader permits only Claude/Codex/DSH/Cursor/AGY/Antigravity/OpenCode, representing the six existing Pharos providers. It emits metadata, optional observed tokens and native resume capabilities, never conversation bodies.

At most2000rows are returned, and requesting2001from the upstream listing detects truncation explicitly as `magpie_session_limit_reached`. Upstream listing provides no provider-health/completeness result; successful inventory is therefore `partial`, with all six provider completeness states unknown and the reason `upstream_listing_does_not_report_provider_health`. Missing rows do not certify deletion: authorized cached records remain until a tombstone or an authoritative future inventory can remove them. A reader failure returns explicit unavailable metadata and retains prior records/capabilities. Session IDs remain in their stable local discovery namespace; canonical owner IDs are assigned at the API/transport boundary.

An additive transactional lifecycle migration stores optional authoritative resume commands. Existing rows retain legacy derivation; a new native explicit null remains null across cache/restart. In particular, Cursor editor and Antigravity read-only histories receive no fabricated CLI resume command. Native commands are metadata and are not executed by discovery. Tombstones are checked before cache writes and after restart.

Committed discovery source `769d617` and reason-preservation follow-up `fbee3bb` pass928Rust tests,0failed/ignored,15known environment filters,90harnesses, strict workspace lint, fmt and normal backend build. Six Rust reader integration cases plus lifecycle schema/restart/tombstone coverage, private portable policy and live-WAL source-byte checks pass. Eight pinned upstream current-format fixture groups pass with snapshot access enabled, separately from the earlier24upstream tests.

Actual normal-backend API acceptance in `discovery-api/owned-native-aab90103f80f/result.json` passes12checks:415records,413stable metadata matches,7read-only capability matches, independent OpenCode SQLite identity, stable owner and an owned tombstone across restart; both owned backends exit0. Physical replay `two-host-acceptance/owned-machines-20261118-214009-c7c82885/result.json` passes37/37checks against557and439native records on mac-mini/mac-air, including source/partial reason fidelity, interval hardware, refresh, disconnect/cache, caller and owner restarts, reconnect, actual unpaired refusal and original worktree preservation. Every owned backend exits0. Evidence root: `internal/evidence/2026-11-18_machines-core-api/`. These results bind the committed discovery checkpoint; native quota WIP needs its own verification.

## Routes and ownership

| Route | Behavior |
| --- | --- |
| `GET /api/v1/hosts` | Persisted mesh device identity plus registered peers from `mesh/peers.json`; peers start unreachable until transport verifies them. |
| `GET /api/v1/hosts/{hostId}` | One descriptor; unknown ID returns 404. |
| `GET /api/v1/hosts/{hostId}/agents` | Cached installation/auth-presence probes; `refresh=1` requests a new probe. Presence checks stat known paths or check environment-variable existence, without reading secret values. |
| `GET /api/v1/machines/{hostId}/sessions` | Merge this Host's managed Sessions and discovered Sessions; owner availability and discovery failures are explicit. |
| `GET /api/v1/machines/{hostId}/usage` | Provider observations and hardware for that Host. Explicit refresh resamples local hardware and reads native account quota through the embedded library/plugin; ordinary quota reads use Pharos's retained cache. An explicitly configured Magpie gateway is optional interoperability. |

Existing Bearer authentication protects these routes in `pharos-web`; Thread member capabilities do not grant machine administration access. Unknown machine IDs return 404 unless existing Session metadata identifies that Host, in which case the synthetic descriptor is **unreachable**, not evidence of a live remote connection. Session backend failures propagate instead of becoming a successful empty list.

Only a reachable local descriptor may read local telemetry files or sample local hardware. Remote descriptors cannot borrow the local discovery root, `.pharos/usage.json`, cached hardware or local account observations. A registered descriptor alone is not a remote transport: current remote responses retain known owner-specific Sessions with stale/unavailable metadata and omit hardware. Persisted registration and the local identity are now connected as described below; authenticated remote observation transport and real cross-machine acceptance remain open. `local` is a routing alias, not a globally unique device identifier.

### Persisted identity and selected-owner reads — 2026-11-18

Source commit `bd12e70d9e79334f0e250282776199aad3b7f245`. Full Rust verification:878passed,0failed/ignored,15known environment-dependent filters across80harnesses. Strict workspace Clippy, formatting and backend build pass; inspected evidence is `internal/evidence/2026-11-18_machines-core-api/identity-owner-verification.json`. These exclusions do not establish mesh runtime acceptance.

Real backend startup now opens the existing mesh identity and paired-peer records. A fresh data directory creates one mesh identity, serialized across concurrent starts. Startup validates its signing-key match; corrupt, partial or mismatched material fails instead of rotating ownership. Explicit mesh initialization also refuses to overwrite existing identity material. Existing trust-group and membership epoch are retained.

The HTTP `local` alias resolves to the canonical device ID. Host descriptors and Machines responses return that ID; newly managed Sessions are created with it. A display-name change does not change ownership. Discovery Session IDs remain opaque and stable in the local database namespace, preserving existing bindings and archive/delete tombstones; `machineId` identifies their canonical owner independently. This is a storage namespace, not a second device identity.

Registered-owner Machines reads dispatch to the selected Session source before any all-host aggregation. An unrelated peer failure therefore cannot fail the selected owner. Remote source ownership is assigned from the selected source, and a foreign/malformed remote Session namespace is rejected. The general all-host Session inventory still reports peer failures. This routing change does **not** connect the production remote observation transport or establish remote freshness; those acceptance items remain open. Unknown metadata-only owners retain the historical fallback.

Controlled evidence: `internal/evidence/2026-11-18_machines-core-api/identity-red.log`, `identity-green.log`, `http-identity-red.log`, `owner-scope-red.log` and `owner-scope-green.log`. These include real local SQLite/router state reconstruction and simulated remote sources; they are not a two-machine runtime result.

Actual protected HTTP/process evidence: `internal/evidence/2026-11-18_machines-core-api/local-http-restart/result.json`. Anonymous access was rejected, alias and canonical responses agreed, and an owned backend process restart retained the stored owner ID. A second owned local process/data directory had a distinct ID. All three owned processes exited and the task-only API credential was removed. This ran on one physical Mac and made no UI or vendor requests.

### Embedded native quota — verified core implementation

Split Node and combined-host startup both initialize these readers. Split Node profiles live under its `NodeOptions.data_dir`; combined-host profiles remain beside `mesh/`. `cargo build` builds Rust binaries only: build and deploy both reader artifacts alongside the executable (or set the existing explicit reader/runtime paths). A profile directory named `magpie-quota-reader` is a private cache, not a reader executable. CLI installation probes check executable files in user/Homebrew locations even when launchd omits them from PATH, and recognize both `agent` and `cursor-agent` for Cursor. A missing reader or failed discovery retains its actual observation reason instead of claiming that every vendor store is unreadable.

When no `PHAROS_MAGPIE_URL` is configured, the normal backend selects its embedded quota readers. It does not look for an installed/running Magpie. Build the Go helper with `Scripts/build_magpie_reader.py` and the current Cursor plugin bundle with `Scripts/build_magpie_quota_js.py`; both builders pin immutable Git objects and retain MIT attribution/provenance. Cursor requires Node.js, discovered beside the backend, in common native installation locations or on PATH; `PHAROS_NODE` can select an explicit runtime. A missing Cursor runtime/bundle reports that source unavailable while the other native sources still work.

Native quota has its own private profile, separate from account-disabled Session metadata policy. The Go seam enters only Claude/Codex: native CLI status/profile plus the upstream noninteractive no-model Claude `/usage` reader, and Codex's existing sign-in as kept plus the upstream usage parser. It never calls broad `Accounts`/`All` discovery, account remembering, credential repair/migration, Codex token rotation or normal Magpie CLI startup. The JavaScript bundle reuses the current Cursor plugin through narrow read-only exports and `auth.usage`, without its login, key exchange, CLI-renewal, config/model or agent hooks. It also reuses current AGY CLI direct quota/usage modules. `Scripts/build_magpie_quota_js.py` replaces the earlier Cursor-only builder; build output is `pharos-magpie-quota-js`. Rebuild that bundle beside the backend/helper after upgrading. The established private projected JS cache directory is retained, so this build-artifact rename does not discard earlier source times. Tokens remain inside owning helpers and never cross IPC.

Ordinary reads use only projected Pharos-owned quota cache. Explicit refresh enters native/vendor sources on demand. Cache files are0600inside0700profiles, bounded and atomically replaced; shared/symlink cache files are rejected. Original `readAt` survives passive reads, transient vendor-read errors, process restart and helper binary upgrades. Retained readings are stale. Sign-out, account change or access refusal clears that account, including contradictory cached values. Malformed/future/unknown times never become usable quota. Account Session counts/token totals remain unknown; legacy platform presence fields are separate from actual dated account observations.

Helper requests serialize per owning quota client, use bounded private JSON and deadlines, and isolate provider failures. Unix child groups contain only the owned helper/descendants; exit is observed with `waitid(WNOWAIT)` before cleanup/reaping, so a reused unrelated PID cannot be killed. Timeout and leader-exits-first regressions verify no delayed-writing descendant survives. Remote quota requests still enter only their authenticated selected owner and preserve original source time; callers never read their own local accounts as a fallback.

Final source `3645b6d` passes935Rust tests, strict workspace lint, fmt and normal build; provider/cache/process regressions, actual native API/cache/restart and actual two-host gates pass independently. Exact artifacts and limits are in [the handoff](handoff-machines.md#inspected-acceptance). Six selected Go upstream tests and55current Cursor upstream tests pass; the latter use a documented Node assertion import adapter with the original offline guard. Five unmodified upstream AGY direct quota/auth tests also pass. AGY integration now reuses that module in forced direct mode: it runs only CLI version inspection and native quota reads, with temporary OAuth refresh in memory and no stored-token write, prompt or sign-in path. Its quota windows establish no verified account name or plan, so those fields stay unknown. Actual direct helper acceptance reads5AGYwindows alongside native Codex/Cursor quota; the final normal API verifies10checks with actual Codex/Cursor/AGY data and cache/restart; the final two-Mac replay passes49/49checks. Native Claude remains explicitly unavailable locally, and remote AGY has no successful source reading. These limitations are not counted as fresh account observations. Do not infer that source inspection or an upstream test is Pharos runtime acceptance.

### Optional Magpie gateway interoperability checkpoint — 2026-11-18

**Requirement clarified by the user:** integrate suitable Magpie capabilities into Pharos; installation or a running Magpie service is not required. The gateway implementation below is an optional interoperability checkpoint, not the completed native quota architecture. Native Session discovery is already embedded. Native quota integration is now implemented and independently verified above, using Pharos-owned private settings/cache and explicit provider scope, without normal Magpie CLI startup or account migration. Original freshness, unknowns and owner authorization remain required. Web/Swift/Widget/CLI UI remains deferred.

Source commit `05b5eb75c1b3cdffa06a25753bffc805b5e1b48b`. Current verification:890Rustpasses,0failures/ignored,15known environment filters across84harnesses; strict workspace Clippy, fmt and backend/probe builds pass. Inspected evidence: `internal/evidence/2026-11-18_machines-core-api/quota-verification.json`.

`pharos-http::magpie::MagpieQuotaClient` calls Magpie's supported `GET /v1/magpie/quotas` interface instead of implementing vendor login, quota parsing or credential migration. Configure the local backend with `PHAROS_MAGPIE_URL`, an explicit loopback origin such as `http://127.0.0.1:3425`. It stays disabled when that setting is absent. An optional `PHAROS_MAGPIE_TOKEN` comes through the credential registry; an explicitly empty/invalid token is rejected. Magpie also documents keyless access for its owning loopback client. A configured key that is refused is never retried anonymously. No user app/configuration was switched to this backend during verification.

Ordinary reads use `?kept=1`, which asks no vendor. Explicit refresh uses Magpie's normal quota endpoint and respects its caching/read policy; it does not guarantee a newly collected sample. No reset, spend, login, configuration or account-migration endpoint is called. There is no background collector. The client accepts loopback origins only, disables proxies and redirects, bounds response size and request duration, and excludes cards whose upstream `from` names another Magpie. Remote Machines requests cannot use the local Magpie reader: their observations must come through their authenticated owner transport.

Account rows carry `provider`, `quotaKind`, account/plan labels when supplied, optional reported balance and typed windows. They are separate from platform Session totals. Account Session counts and tokens are absent when attribution is unknown; those totals never become an account quota. Percentage windows retain numeric `usedPercent`. Counted windows preserve `usedAmount`, `limitAmount` and `unit`; unlimited, text and wallet windows omit meaningless percentages. `group` names a lane and `sharedPool` retains a shared pool. Do not sum card balances or allowances into a machine total: upstream accounts can share funds/pools.

`readAt`/`asOf` supply the original sample time; report assembly time and `lastServedAt` never replace it. An upstream retained/deferred reading is stale even if young. Missing, malformed or future sample times make quota values unavailable. Invalid window fields are omitted with partial metadata. Provider error text is normalized without reflecting credentials or URLs. A transient gateway failure retains known values with their original time and a stale reason; denied gateway access clears cached account cards. Account `loggedIn` reflects a successful dated source observation, not a new login check; unavailable/unknown authentication is absent. Legacy platform rows still describe stat-only native presence, not verified account authentication.

**Consumer migration:** `MachineUsageWindow.usedPercent`, `MachineProviderUsage.sessionCount` and `loggedIn` are now optional. Existing percentage/count/bool payloads retain their numeric/bool JSON shape. Consumers must handle absent values as unknown and support units, unlimited/text windows and account rows; do not default them to zero/false. Web/Swift/ClientKit adaptation is deferred, and their source was not changed or accepted here.

Evidence distinguishes three scopes. Nine selected upstream tests at revision `88b65d7584a542222dd6314298a467375c6823af` passed. `magpie-interop/` runs a Pharos-owned overlay against the actual pinned gateway and an authenticated synthetic vendor: passive reads triggered no vendor request; one explicit read supplied a dated balance; owned temporary configuration was removed. `magpie-live-cached/` compares the actual installed/running Magpie **0.1.4473** with the actual Pharos client: three real cached account observations matched identity, plan, values/windows and source times. Names/users/plans are omitted from retained evidence. Its exact installed source tag is `5cf1d3846ae4458160fe0ef7ae162e369b5e2574`; its loopback and retained-report contracts were checked before reading. All three samples were correctly reported stale. This is live cached interoperability, **not** proof that Pharos made a new authenticated vendor request or completed two-machine acceptance.

### Authenticated machine observation protocol — 2026-11-18

Source commit `089ed13c76cd9fc7c7dec7ea574a03f887255709`. Final verification: 900 Rust tests passed, 0 failed/ignored, with 15 known environment filters across 87 harnesses; strict workspace Clippy, workspace fmt and backend build pass. Source hashes and scoped acceptance are inspected in `internal/evidence/2026-11-18_machines-core-api/machine-transport-verification.json`. The 1241 frozen UI/client files and 77 unrelated inherited WIP paths are unchanged.

The core transport now exposes the additive `host.machine.query.v1` operation
and `host-machine-query-v1` capability. Its versioned request selects exactly
one canonical owner and either Sessions or usage, with an explicit usage
refresh flag. Unknown commands/fields are rejected. It carries no arbitrary
runtime command, Session action or message delivery. The usage payload reuses
the canonical quota/hardware DTO; response receipt never replaces source time.

`HostMachineService` checks the authenticated transport endpoint against the
persisted paired-peer allowlist, group, membership epoch, request envelope and
exact owning device before invoking its asynchronous application hook. An
absent/empty peer list rejects access for this new surface; legacy Session
authorization compatibility does not grant machine observation access.
Response owner, data kind and nested Session ownership must match the request.
`open_handle_with_services` composes this hook with existing Session handlers
on one ReplicaHandle; existing callers retain their previous helper.

Two supporting guards bind the application request to actual transport:
`PeerDial` rejects a stored address whose endpoint ID differs from the selected
peer before dialing, and ReplicaHandle correlates response IDs, operations,
groups, epochs, versions and disposition before consuming success or error.
Existing synchronous Session handlers are unchanged; the separate async hook
can await owning-machine native quota helpers or the optional configured gateway without nesting a runtime.

Reproduce the socket-independent contract and authorization checks from the
repository root:

```bash
cargo test --manifest-path rust/Cargo.toml \
  -p pharos-protocol --test host_machine_contract \
  -p pharos-replica --test host_machine_authority \
  -p pharos-iroh --test peer_identity
```

**Acceptance boundary:** local protocol/authorization/negative-routing checks
pass. HTTP application hook/source composition, remote observation caching and
reachability, and actual two-host exchange/restart/disconnect/reconnect remain
open. The existing loopback fixture also failed at netmon creation in one
reviewed host-permission run; its terminal failure is retained in
`internal/evidence/2026-11-18_machines-core-api/mesh-host-permissions-loopback.log`.
No unchanged network probe is retried or bypassed. This is not a worker
scheduler or UI implementation.

### Physical owning-machine acceptance — 2026-11-18

Normal frozen backend `a61c032` (SHA256 `42cdb166ff1e80a6d6b11da3fa0a5137efc3375c86d0699f63d54cbba6ab6f38`) passes25checks on actual mac-mini/mac-air using independent owned profiles and the existing signed invitation/acceptance APIs. Metadata matches all194/96stable native Sessions respectively; each owner's hardware snapshot matches its remote response. Passive reads retain samples, explicit remote refresh replaces them, disconnect preserves old values/source time with truthful unavailable state, caller restart restores the durable cache, and owner restart reconnects using unchanged identities/peers and ID-only routing. A genuine third unpaired endpoint with the correct group/epoch is refused. Both owned backends exit0; original remote WIP is unchanged.

Evidence: `internal/evidence/2026-11-18_machines-core-api/two-host-verification.json`. The first run's worktree instrument wrongly included test-owned untracked files on Mac-air; its original result is retained alongside a read-only preservation recheck and a corrected25/25independent replay. These fixtures use SSH control and loopback HTTP without a bearer token; actual cross-host authorization is the paired Iroh connection. No default profile/app deployment, user daemon replacement, physical interface/firewall change or fresh live vendor quota call is claimed. CPU values still reflect normalized process averages, whose semantics remain a separate open item.

### Interrupted read and invalid-response distinction — 2026-11-18

Follow-up source `a61c032` preserves authorized stale machine observations when the actual PHM1 frame reader receives an interrupted response. This read-only classification does not turn an interrupted Session mutation acknowledgement into a known failure or justify replay. Wrong frame direction is a typed protocol error; malformed/oversized responses clear both observation kinds for that owner. Retained provider rows explicitly become unreachable or stale. Socket-free actual frame-reader tests and expanded HTTP/cache regressions reproduce the failures before their fixes. Final locked workspace result: **916 passed, 0 failed/ignored, 15 known environment filters, 90 harnesses**, with strict lint/format/backend build and preserved UI/WIP hashes. Evidence: `internal/evidence/2026-11-18_machines-core-api/owner-edge-verification.json`. The new backend hash supersedes the prior checkpoint binary for subsequent physical acceptance.

### HTTP owner composition and derived cache — 2026-11-18

Source commit `542e9e4ce5fc451e9535b327d6aab20410dee891`. Final locked Rust verification: **914 passed, 0 failed/ignored, 15 known environment filters across 90 harnesses**. Strict workspace Clippy, workspace fmt and backend build pass. `internal/evidence/2026-11-18_machines-core-api/owner-http-verification.json` records 18 source hashes, the frozen backend binary hash and unchanged 1241 UI/client files plus 77 unrelated inherited paths.

Registered remote Machines requests choose the owning transport before generic Session aggregation. They never fall through to local discovery, telemetry, hardware or Magpie. `MachineOwnerHandler` reuses that owner's real Session/discovery/usage services asynchronously. Controlled tests exercise the owning real AppState, paired authorization boundary, caller router and SQLite; they are not socket or physical-host acceptance.

The real backend starts the machine-observation endpoint when its existing profile has paired peers. An unpaired profile binds no mesh listener and opens no remote cache. Startup freezes the same identity/peer records for authorization and caller bindings, validates stored endpoint/address consistency and rejects a pairing change during async bind. An OS file lease permits one process per persisted transport identity. It never stops or replaces an existing daemon. Registry and endpoint callbacks use weak ownership to avoid retaining stopped application state.

**Deployment boundary:** this listener advertises machine reads; it does not advertise unsupported Session actions or runtime delivery. An existing daemon that already owns the profile's endpoint causes explicit startup failure. Run one endpoint owner or compose the required hooks into that owner before a live migration. No LaunchAgent, installed app, default data directory or running user daemon was changed here.

`<data-dir>/mesh/machine-observations.sqlite3` stores derived responses under owner + endpoint + trust group + membership epoch. Separate contact records preserve actual contact time. Backend restart begins unreachable even with a cached response; a new authenticated reply establishes liveness, which expires after 60 seconds without polling. Source sample times and the owner's response assembly time are preserved. Disconnect can return only that binding's old data with stale/unavailable metadata; a missing cache returns explicit unavailable data rather than invented zero-count provider rows.

An authorization refusal returns `403 ownerAccessDenied`; a foreign/malformed response returns `502 invalidOwnerObservation`. Both clear that binding's inventory and usage caches. Other owners remain independent. A valid owner-side data error can return cached data while retaining reachable status and an `owner_data_unavailable` reason. Requests to one owner serialize within a shared 12-second deadline, including queue wait; exhausted queue wait returns `503 ownerBusy` without inventing a contact result. There are no automatic retries or background collectors.

Caller reads validate timestamps and numeric fields again as samples age. Unknown/future/undated quota or hardware data is unavailable, and raw provider errors are normalized. Passive usage preserves the owner's cache semantics; explicit refresh is forwarded only to that owner. Owning-host Magpie integration retains its original `readAt`/`asOf`, typed units and unknown authentication/count fields. Optional wire `provenance`, `nativeId` and `resumeCommand` now preserve discovered Session metadata; older payloads still deserialize with those fields absent.

Reproduce application checks from the repository root:

```bash
cargo test --locked --manifest-path rust/Cargo.toml -p pharos-http \
  --test remote_machine_observations --test machine_owner_composition \
  --test machines_core_api --test magpie_quota
cargo test --locked --manifest-path rust/Cargo.toml -p pharos-session --test remote_metadata
cargo test --locked --manifest-path rust/Cargo.toml -p pharos-iroh \
  transport::tests::persisted_endpoint_lease_excludes_duplicates_and_releases_without_deletion -- --exact
```

The original local Iroh netmon gate remains failed and was not retried. The two distinct physical environments now pass actual normal-backend exchange/restart/disconnect/reconnect, identities and owner observations in the checkpoint above. Existing remote worktrees and credential/host-key configuration remain unchanged. Current-format discovery, supported account freshness and hardware semantics remain in the active Goal. [Iroh's N0 preset](https://docs.rs/iroh/1.4.1/iroh/endpoint/presets/struct.N0.html) configures DNS/Pkarr lookup and default relays; actual reconnection evidence is recorded above, separately from that documented capability.

## Observation metadata

`MachineSessionsResponse`, `MachineUsageSnapshot`, `MachineProviderUsage` and `MachineSystemMetrics` add an optional `observation`:

```json
{
  "status": "partial",
  "source": "local_os_commands",
  "sampledAt": "2026-11-17T12:30:33Z",
  "reason": "one_or_more_metrics_or_quota_sources_unavailable"
}
```

`status` is `available`, `partial`, `stale` or `unavailable`. Missing metadata means **unknown**, including older payloads; consumers must not infer fresh data from an omitted field. Sources are set by the backend, not copied from telemetry claims. Aggregate usage combines independently sampled sections, so its observation has no single `sampledAt`. `updatedAt` remains response assembly time. Hardware and provider sections retain their actual source sample times.

Hardware samples older than 60 seconds are marked stale on read, without creating a new sample or background timer. Invalid, missing or more-than-five-seconds-future timestamps make externally supplied numeric metrics unavailable; reading a file never stamps it as a new sample. Percentages outside 0–100 and used capacities exceeding total capacity are omitted. Old valid cached values remain available with stale metadata until explicit refresh. A missing metric is unknown/unavailable, not zero.

Local `.pharos/usage.json` is an explicit discovery-root telemetry fixture/import seam, not a provider quota collector. Provider records require its top-level `sampledAt` to retain quota/token values. Hardware uses `systemMetrics.sampledAt`; malformed/unreadable metric telemetry is unavailable. Invalid quota percentages are omitted. Pharos never derives quota from credential contents or copies a different Host's local fixture. The configured Magpie adapter reads its owning-host quota API.

## Discovery and usage semantics

Discovery visits known provider stores at fixed depth, reads bounded head/tail slices, and uses the existing lifecycle SQLite cache. It does not recursively scan the whole home directory or modify vendor data. Root symlinks are not followed; unreadable roots, entries, parse failures and cache failures mark the corresponding provider stale. If a provider becomes unreadable, its last known records are retained, filtered by existing deletion tombstones; a successful absence does not resurrect a missing file. One provider's error does not mark another provider's discovered Sessions stale.

An unreadable or invalid file cannot create a new resumable Session by filename alone: a recognized identity must be present in parsed JSON. Multiple files describing `(machine, normalized provider, native ID)` coalesce into one logical record. Metadata selection is deterministic by file mtime/size/path; token observations use the largest observed value for that logical Session rather than adding duplicate files. The logical SQLite cache is updated to match that result, not directory traversal order. Existing managed Sessions retain their IDs and runtime state when matching discovered metadata is merged.

Session counts and token observations cover only discovered local data. They are **not** authenticated account usage, balance, remaining quota or a billing total; head/tail sampling and vendor formats can omit activity. Default results therefore contain no invented quota windows, account labels or subscription plans. The compatibility `loggedIn`/`connected` presence fields indicate local auth/config presence, not a successful authenticated quota request. Refer to `observation` and the actual quota data source.

No periodic machine sampler or network quota poller was added. Each sessions request checks permitted local stores on demand. Passive hardware requests reuse their cached sample; explicit refresh replaces it. Duplicate native IDs can still require rereading secondary files because the inherited lifecycle cache is logical-Session keyed, not a complete per-file index. AGY's SQLite catalog is read on demand; full per-file/provider incremental indexing remains a limitation.

## Current source matrix and acceptance limits

| Data | Implemented source | Current acceptance |
| --- | --- | --- |
| Claude / Codex / DSH / Cursor / AGY / OpenCode Sessions | Pinned embedded Magpie library, current JSON/JSONL/SQLite parsers, private snapshots and Pharos lifecycle cache | Eight snapshot-enabled current-format fixture groups; actual normal API417records/415stable matches/7read-only histories; actual remote557/439record matches. Completeness remains explicitly unknown. |
| Native account quota | Named Go library sources plus current Cursor/AGY direct JS sources; no external Magpie service | Actual normal API reads fresh Codex/Cursor/AGY quota and preserves source times across passive reads/restart. Mini Codex/Cursor and air Cursor match source/owner transport. Claude and remote AGY limitations are explicit. |
| CPU | On-demand per-processor Mach interval and actual `cpuSampleWindowMs` | Arithmetic/unknown-state tests and actual two-host source, interval, refresh and recovery checks pass. |
| GPU | macOS IOAccelerator counters | Observed where supported; invalid/unreadable values remain absent. |
| Memory | Actual `hw.memsize`, VM page size and active/wired/compressor counters | Both real16GiBhost totals independently checked; missing/inconsistent values unavailable. |
| Disk | Checked `df -k /` capacity/available byte arithmetic | Actual OS totals and selected-owner values match; APFS shared-container semantics apply. |
| Remote host | Persisted existing identity/trust, authenticated owner RPC and authority-scoped durable cache | Final49/49actual two-Mac checks, including quota/inventory/hardware, refresh, disconnect/cache, both restarts, reconnection, unpaired refusal and preservation. |
| UI / installed user app | Deferred | No Web/Swift/Widget/product CLI UI or user-app/default-profile cutover claimed. |

The scoped Machines core/API work is complete at `3645b6d`. Final exact-source verification is935Rust passes,0failed/ignored,15known restricted local cases filtered,90harnesses, strict lint/fmt/build; actual native quota API10checks, inventory API12checks and final two-host49checks all pass. Evidence and source/binary bindings: `internal/evidence/2026-11-18_machines-core-api/native-agy-verification.json`. UI, deployment and unavailable native account environments remain separate acceptance boundaries. Native AGY quota has no verified account name/plan; Session totals never become account quota or billing.

Upstream source/contracts/tests are part of the evidence, with independent Pharos mapping, authorization, freshness, persistence and actual runtime verification. Relevant pinned sources: [Magpie quota contract](https://github.com/yetone/magpie/blob/88b65d7584a542222dd6314298a467375c6823af/internal/provider/quotas.go), [current Cursor implementation](https://github.com/magpie-community/plugins/blob/62645eceb78daf84e95e41acb1ddaf02b403daae/packages/cursor/index.mjs), [current AGY direct quota implementation](https://github.com/magpie-community/plugins/blob/62645eceb78daf84e95e41acb1ddaf02b403daae/packages/agy-cli/usage.mjs). Magpie's optional older gateway interoperability remains a historical checkpoint, not a dependency of native operation.
