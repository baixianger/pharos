---
summary: Machines core/API owner transport passes actual two-Mac recovery; interval CPU and strict hardware parsing pass919tests; current discovery integration and fresh account quota remain open.
---

# Machines core and HTTP contract

This pass implements backend/protocol behavior only. Web, Swift, Widget and CLI source changes are excluded. Existing Sessions and Threads work is preserved. The later real local Cursor Thread context/reply/restart proof is recorded separately in [handoff-channels-threads.md](handoff-channels-threads.md); it does not close Machines remote-owner transport or cross-host acceptance.

## Current Goal amendment — 2026-11-18

Core and API only; Web/Swift/Widget/CLI UI remain deferred. The user approved direct reuse of suitable Magpie implementations in the remaining Machines feature instead of architecture-only imitation. Inspect and pin upstream source, callable contracts, license and tests; count actual upstream behavior/tests as evidence while independently verifying Pharos integration and owner/freshness semantics. Current research revision: `88b65d7584a542222dd6314298a467375c6823af`. Source inspection is not an upstream test pass or a Pharos integration result. Existing host trust and identity remain Pharos's authority; do not invent a parallel pairing system. [Active work and acceptance checklist](handoff-machines.md#active-goal--machines-coreapi-only-2026-11-18).

## Hardware checkpoint — 2026-11-18

Source `40ac1e9` uses one requested interval of per-processor Mach CPU counters instead of summed process averages. The CPU percentage includes every logical processor’s user/system/nice/idle tick deltas and is already normalized across the host; optional `cpuSampleWindowMs` carries actual elapsed time, normally at least250ms. No tick progress, missing/changed topology or an invalid interval produces no CPU value. There is no persistent sampler, process enumeration or weakened PID guard. Legacy imported CPU samples without an interval remain readable without implying interval semantics.

Memory used is active+wired+occupied compressor pages, with the actual VM page size and checked arithmetic; missing components or used greater than physical total are unavailable. This is not Activity Monitor App Memory. GPU values must be finite within0..100. Disk used is root-filesystem total minus available, with checked byte conversion; APFS shared-container semantics still apply. Passive requests reuse a sample and explicit refresh obtains a new one.

Exact-source verification:919Rustpasses,0failed/ignored,15known environment filters,90harnesses; strict workspace Clippy, fmt and normal backend build pass. `internal/evidence/2026-11-18_machines-core-api/hardware-final-verification.json` records source and binary hashes plus preserved1241UI/client files and77unrelated WIP paths. Updated exact-binary actual mac-mini/mac-air acceptance passes31/31checks, including both CPU intervals/sources and independent memory/disk totals,194/96native Session records, owner transport, refresh, durable disconnect cache, both restarts, reconnection and unpaired refusal. Every owned backend exits0 and both original worktrees remain unchanged. Physical result: `two-host-acceptance/owned-machines-20261118-203507-e8236c07/result.json` under the same evidence root. Primary bindings were checked against SDK27.2 Mach headers; the macOS-only dependency is mach2 0.7.0.

The discovery audit separately runs24pinned upstream tests and identifies CLI startup migrations/account probes and inventory truncation. A headless library feasibility helper builds with explicit provider scope, isolated Magpie-owned cache/config, accounts disabled and unknown source completeness. It has not been shipped/integrated; see `discovery-interface-audit.json`.

## Routes and ownership

| Route | Behavior |
| --- | --- |
| `GET /api/v1/hosts` | Persisted mesh device identity plus registered peers from `mesh/peers.json`; peers start unreachable until transport verifies them. |
| `GET /api/v1/hosts/{hostId}` | One descriptor; unknown ID returns 404. |
| `GET /api/v1/hosts/{hostId}/agents` | Cached installation/auth-presence probes; `refresh=1` requests a new probe. Presence checks stat known paths or check environment-variable existence, without reading secret values. |
| `GET /api/v1/machines/{hostId}/sessions` | Merge this Host's managed Sessions and discovered Sessions; owner availability and discovery failures are explicit. |
| `GET /api/v1/machines/{hostId}/usage` | Provider observations and hardware for that Host. Explicit refresh resamples local hardware and requests the configured local Magpie gateway's normal quota report; ordinary quota reads use its retained report. |

Existing Bearer authentication protects these routes in `pharos-web`; Thread member capabilities do not grant machine administration access. Unknown machine IDs return 404 unless existing Session metadata identifies that Host, in which case the synthetic descriptor is **unreachable**, not evidence of a live remote connection. Session backend failures propagate instead of becoming a successful empty list.

Only a reachable local descriptor may read local telemetry files or sample local hardware. Remote descriptors cannot borrow the local discovery root, `.pharos/usage.json`, cached hardware or local account observations. A registered descriptor alone is not a remote transport: current remote responses retain known owner-specific Sessions with stale/unavailable metadata and omit hardware. Persisted registration and the local identity are now connected as described below; authenticated remote observation transport and real cross-machine acceptance remain open. `local` is a routing alias, not a globally unique device identifier.

### Persisted identity and selected-owner reads — 2026-11-18

Source commit `bd12e70d9e79334f0e250282776199aad3b7f245`. Full Rust verification:878passed,0failed/ignored,15known environment-dependent filters across80harnesses. Strict workspace Clippy, formatting and backend build pass; inspected evidence is `internal/evidence/2026-11-18_machines-core-api/identity-owner-verification.json`. These exclusions do not establish mesh runtime acceptance.

Real backend startup now opens the existing mesh identity and paired-peer records. A fresh data directory creates one mesh identity, serialized across concurrent starts. Startup validates its signing-key match; corrupt, partial or mismatched material fails instead of rotating ownership. Explicit mesh initialization also refuses to overwrite existing identity material. Existing trust-group and membership epoch are retained.

The HTTP `local` alias resolves to the canonical device ID. Host descriptors and Machines responses return that ID; newly managed Sessions are created with it. A display-name change does not change ownership. Discovery Session IDs remain opaque and stable in the local database namespace, preserving existing bindings and archive/delete tombstones; `machineId` identifies their canonical owner independently. This is a storage namespace, not a second device identity.

Registered-owner Machines reads dispatch to the selected Session source before any all-host aggregation. An unrelated peer failure therefore cannot fail the selected owner. Remote source ownership is assigned from the selected source, and a foreign/malformed remote Session namespace is rejected. The general all-host Session inventory still reports peer failures. This routing change does **not** connect the production remote observation transport or establish remote freshness; those acceptance items remain open. Unknown metadata-only owners retain the historical fallback.

Controlled evidence: `internal/evidence/2026-11-18_machines-core-api/identity-red.log`, `identity-green.log`, `http-identity-red.log`, `owner-scope-red.log` and `owner-scope-green.log`. These include real local SQLite/router state reconstruction and simulated remote sources; they are not a two-machine runtime result.

Actual protected HTTP/process evidence: `internal/evidence/2026-11-18_machines-core-api/local-http-restart/result.json`. Anonymous access was rejected, alias and canonical responses agreed, and an owned backend process restart retained the stored owner ID. A second owned local process/data directory had a distinct ID. All three owned processes exited and the task-only API credential was removed. This ran on one physical Mac and made no UI or vendor requests.

### Direct Magpie quota reuse — 2026-11-18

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
can await the local Magpie gateway without nesting a runtime.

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
| Codex / Claude discovered Sessions | Known local JSONL stores and existing cache | Actual local discovery exercised; malformed files and duplicate identities covered. Partial token observations only. |
| AGY discovered Sessions | Known JSON/JSONL stores plus read-only `conversation_summaries.db` | Fixture coverage exists; current actual scan reports a stale AGY source, so completeness is unverified. |
| DSH / Cursor / OpenCode discovered Sessions | Existing known JSON/JSONL paths | No supported local rows observed in this audit; modern vendor database layouts and actual resume capability still need adapter-specific validation. |
| Account quota / remaining balance | Optional owning-host Magpie quota gateway; no vendor parsers/auth stores duplicated | Actual cached Claude/Cursor/Codex observations compared; original stale/deferred samples preserved. Actual gateway refresh exercised with an authenticated synthetic vendor. A new live vendor read is not claimed. |
| CPU | One on-demand interval over per-processor Mach counters, plus actual `cpuSampleWindowMs` | Exact-source arithmetic/unknown-state checks and919Rustpasses; final committed binary passes31actual two-host checks including CPU intervals, native OS totals, passive reuse, refresh and recovery. |
| GPU | macOS IOAccelerator utilization counters | Actual local values observed; unsupported/unreadable counters remain absent. |
| Memory | macOS `hw.memsize` and `vm_stat` | Actual16GiBtotals and computed used values observed on both remote Macs, matching owner transport; original local constrained surface remains unavailable. |
| Disk | `df -k /`, bytes and used fraction | Actual local sample observed. macOS shared-volume capacity semantics apply; not per-project storage usage. |
| Remote Host | Persisted registration, paired machine RPC, real owning HTTP hook/caller and scoped durable observation cache | Controlled tests and25actual two-host checks pass, including source-preserving hardware/inventory, restart/disconnect/reconnect and unpaired transport refusal. Live remote account quota remains separate. |
| Widget / UI | Excluded | No visual or installed Widget acceptance claimed. |

The broader Machines feature is not complete. Persisted identity/registration, selected-owner dispatch and direct Magpie cached quota reuse are connected with evidence above. Owning-host HTTP transport/cache composition and actual cross-machine identity/exchange/restart/disconnect/reconnect are verified in the frozen checkpoint. Remaining work includes fresh authenticated quota acceptance where supported and current-format discovery/direct reuse. Hardware semantics and final-source two-host verification pass at40ac1e9.

Research: [OpenTelemetry Host conventions](https://opentelemetry.io/docs/specs/semconv/resource/host/) distinguish persistent unique host identity from descriptive host names; this supports the next transport's identity requirement, but does not make the current `local` alias globally unique. Magpie reuse is evidenced above against the actual gateway/client. The installed [gateway quota implementation](https://github.com/yetone/magpie/blob/5cf1d3846ae4458160fe0ef7ae162e369b5e2574/internal/gateway/gateway.go) and [quota data contract](https://github.com/yetone/magpie/blob/5cf1d3846ae4458160fe0ef7ae162e369b5e2574/internal/provider/quotas.go) support its loopback/retained-report semantics; source inspection and runtime/test evidence are recorded separately.
