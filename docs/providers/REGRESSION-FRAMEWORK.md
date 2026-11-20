---
summary: How to run targeted offline/live Provider regression checks, detect CLI version drift, compare upgrade reports, and extend coverage.
---

# Pharos Provider Regression Framework

This framework unifies Pharos's existing capability-drift gates, golden-frame
replays, offline adapter/contract tests, and opt-in live provider probes under
one machine-readable registry and CLI runner.

## Architecture & reused components

| Component | Role |
| --- | --- |
| [`docs/providers/regression-matrix.json`](regression-matrix.json) | Single machine-readable source of truth for all 11 Provider/Transport entries × 6 capability dimensions, provenance/evidence reachability, and registered regression checks. |
| [`docs/providers/SUPPORT-AUDIT.md`](SUPPORT-AUDIT.md) | Generated cell-by-cell audit doc; verified against drift in default `cargo test --workspace` via `rust/crates/pharos-hitl/tests/provider_matrix_doc.rs`. |
| [`docs/providers/CAPABILITIES.md`](CAPABILITIES.md) & [`live-evidence.json`](live-evidence.json) | Existing HITL capability flags & live-evidence sidecar (`rust/crates/pharos-hitl/tests/capabilities_doc.rs`). |
| [`docs/providers/SURFACE-CAPABILITIES.md`](SURFACE-CAPABILITIES.md) | Existing right-panel capability matrix (`rust/crates/pharos-protocol/tests/surface_capabilities_doc.rs`). |
| `rust/crates/pharos-hitl/tests/provider_fixtures.rs` | Golden real-frame replay suite (`tests/fixtures/providers/<provider>/<version>/`). |
| [`Scripts/provider-regression.py`](../../Scripts/provider-regression.py) | Targeted CLI runner (`list`, `versions`, `run`, `compare`, `verify-detection`). |
| [`scripts/provider-live-regression.sh`](../../scripts/provider-live-regression.sh) | Existing opt-in live HITL dialog induction suite (`PHAROS_LIVE_REGRESSION=1`). |

## Status taxonomy (strict separation)

Every check and matrix cell distinguishes these states:

- `passed` — Executed and verified against assertions (for live probes: actual response marker, terminal status `completed`, consistent non-empty `nativeId`, and clean owned server exit — never HTTP 200 alone).
- `failed` — Executed and failed assertions or protocol/version contract checks.
- `blocked` — Could not complete due to environment/OS permissions (e.g., `ps` EPERM), missing CLI binary, expired OAuth/sign-in, account quota exhaustion, or unacknowledged CLI version bump.
- `skipped` — Intentionally not applicable to the transport/component.
- `not_run` — Excluded by filter or mode (e.g., live probes when `--confirm-live` is not passed).
- `unknown` — Outcome indeterminate (e.g., mid-turn stream drop or missing version readout).

Offline/simulated tests **never** count as live provider acceptance, and older
CLI version evidence is tracked separately (`live_verified_older_version`) rather
than extrapolated onto newer installed CLIs.

## Common workflows

Before interpreting live results, inspect the recorded local artifacts:

```bash
python3 Scripts/provider-regression.py evidence --strict \
  --json-out internal/evidence/provider-artifact-audit.json
python3 -m unittest discover -s Tests/ProviderRegression -v
```

`repo_file` means a versioned fixture required in a fresh checkout;
`local_artifact` means an owned run under ignored `internal/`. Default Rust
contract gates validate its metadata without requiring another machine's private
run files. The explicit evidence audit hashes available files and exits 2 in
strict mode when any referenced artifact is unavailable. Existence alone does
not verify its conclusions. Run reports preserve source identity and refuse
nonempty output directories, including partial runs, so retries cannot erase
earlier evidence. Empty selections and invalid comparison inputs are errors.

For independent Thread summaries through OpenCode Go, configure the exact
`https://opencode.ai/inference/go/openai/v1/chat/completions` URL. The CLI sends
a stable `x-opencode-session` derived from the canonical Channel/Thread identity
on that host/path only. Go and pay-as-you-go have separate URLs, as documented by
[OpenCode](https://opencode.ai/docs/console/harnesses). This compatibility was
verified with one real `deepseek-v4.1-flash` summary of synthetic messages;
it does not establish managed OpenCode Agent acceptance.

### 1. Check installed CLI versions & detect version drift

```bash
python3 Scripts/provider-regression.py versions
# Fail with exit code 3 if any installed CLI differs from baselineVersion:
python3 Scripts/provider-regression.py versions --fail-on-bump
```

### 2. List checks by provider, transport, capability, or version

```bash
# List all offline checks for bumped CLIs:
python3 Scripts/provider-regression.py list --version bumped --mode offline

# List checks for a specific provider & capability:
python3 Scripts/provider-regression.py list --provider codex,agy --capability session,hitl

# List opt-in live probes:
python3 Scripts/provider-regression.py list --mode live
```

### 3. Run offline regression suite (default, safe, zero live calls)

```bash
# Full offline regression across all providers and shared contracts:
python3 Scripts/provider-regression.py run \
  --mode offline \
  --include-unselected \
  --output-dir internal/evidence/provider-regression/baseline

# Targeted offline run for one transport or bumped CLIs only:
python3 Scripts/provider-regression.py run --transport acp-stdio
python3 Scripts/provider-regression.py run --version bumped
```

### 4. Run explicit opt-in live session probes

Live probes are **never** run by default. They require `--mode live` plus
`--confirm-live` (or `PHAROS_LIVE_REGRESSION=1`), a built `pharos-web` binary,
and isolated temporary directories (never touching default user data or ports
`:3080` / `:8787`).

```bash
# Build pharos-web first:
cargo build --manifest-path rust/Cargo.toml -p pharos-web

# Probe one provider on a newly upgraded CLI (explicit version bump opt-in):
python3 Scripts/provider-regression.py run \
  --mode live \
  --confirm-live \
  --allow-version-bump \
  --provider codex \
  --output-dir internal/evidence/provider-regression/live-codex
```

For full HITL dialog induction (updating `docs/providers/live-evidence.json` and
`docs/providers/CAPABILITIES.md`), continue using the existing script:

```bash
PHAROS_LIVE_REGRESSION=1 ./scripts/provider-live-regression.sh --provider <id> --no-update
```

### 5. Compare before/after upgrade reports to locate update scope

```bash
python3 Scripts/provider-regression.py compare \
  internal/evidence/provider-regression/before/report.json \
  internal/evidence/provider-regression/after/report.json \
  --json-out internal/evidence/provider-regression/upgrade-diff.json
```

`compare` exits **1** if any previously `passed` check regresses, prints the
version changes and failing capabilities, and maps each regression to the exact
`impactedImplementationPaths` declared in `regression-matrix.json`.

Empty selections and invalid comparison reports exit **2**, rather than reporting
success without checks. Run output directories containing an existing report are
refused so that a retry cannot overwrite that evidence. Use a new directory for
each attempt.

### 6. Inspect evidence availability separately from code gates

```bash
python3 Scripts/provider-regression.py evidence --strict \
  --json-out internal/evidence/provider-regression/evidence-audit.json
python3 -m unittest discover -s Tests/ProviderRegression -v
```

Tracked fixtures use `repo_file`; private run artifacts under `internal/` use
`local_artifact`. Portable Rust contract gates require tracked fixtures, without
assuming another machine has this Mac's private logs. The explicit evidence audit
records availability and SHA-256 of files actually present; `--strict` exits **2**
for missing or historically unreachable evidence. Availability is distinct from
validating a file's contents or repeating its real-provider scenario.

New live Session probes require the stored history to contain the same completed
response marker for the target Session, as well as a clean server exit. Older
probe JSONs recording only `historyCount` remain historical observations; they
are not retroactively upgraded to this stronger persistence assertion. The
Python runner contract tests use controlled fake HTTP/process boundaries and
make no real model calls. A CI step runs them; CI execution on this branch has
not been observed locally.

### 6. Prove regression detection catches incompatibilities

```bash
python3 Scripts/provider-regression.py verify-detection
```

This runs three deterministic self-proofs:
1. Rust protocol-upgrade frame mutations (`provider_matrix_doc::protocol_upgrade_mutations_are_detected_not_silently_accepted`) covering Codex, DSH golden, Claude, Cursor ACP, and AGY gating.
2. Matrix honesty validation rejecting simulated-as-live promotion and broken source paths.
3. End-to-end `compare` check on a synthetic version-upgrade regression asserting exit code `1` and exact source-path localization.

## Adding a new Provider, transport, or version check

1. **Add offline protocol/contract tests** in the adapter crate (e.g., version gate, steer rejection/behavior, resume, disconnect/unknown handling).
2. **Capture real golden frames** (when available) under `rust/crates/pharos-hitl/tests/fixtures/providers/<provider>/<cli-version>/` with `manifest.json` and `SOURCE.md` — never invent synthetic goldens; keep `PENDING.md` until a real capture exists.
3. **Register the provider/cells/checks** in `docs/providers/regression-matrix.json` with exact `implementationPaths`, `offlineTests`, `baselineVersion`, and honest `offlineStatus` / `liveStatus`.
4. **Re-bless generated docs & verify drift gates**:

```bash
PHAROS_BLESS_PROVIDER_MATRIX=1 cargo test --manifest-path rust/Cargo.toml -p pharos-hitl --test provider_matrix_doc
cargo test --manifest-path rust/Cargo.toml -p pharos-hitl --test provider_matrix_doc --test capabilities_doc --test provider_fixtures
```

5. **Run offline regression + detection proof** before running any explicit opt-in live probe.


## Cross-device transport regression — 2026-11-20

Shared transport checks are registered in the same runner under `shared.session.mesh_tcp_transport`, `shared.session.mesh_tcp_private_key`, `shared.session.mesh_transport_errors` and `shared.machines_inventory_quota.tcp_config`. They exercise actual loopback TLS/TCP, paired public-key pinning and private-key proof, lost-response uncertainty and existing mesh-profile configuration. These checks require no provider login. Their success does not promote any provider's live support status.

The native `pharos-http` integration target `paired_session_startup` independently exercises ordinary startup through Iroh and through explicit TCP routes. It requires an environment supporting native Iroh endpoint binding; it uses owned temporary profiles and controlled Sessions. The test reads owner history, checks canonical Session identity after controls and inspects actual transport counters. Attempt counters include in-flight background machine observations, so they must not be equated with completed exchanges. Real-provider recovery and physical inter-host acceptance remain separate gates in the [cross-device plan](../2026-11-19_cross-device-core-plan.md).

Normal paired startup binds TCP with the existing endpoint key and paired allowlist. `<data-dir>/mesh/tcp-listen.json` can select a stable listener with `{"listen":"0.0.0.0:43127"}`; absent configuration uses an ephemeral IPv4 port. The existing paired record's optional `tcpAddress: {"host":"100.x.y.z","port":43127}` selects TCP; an absent address selects Iroh. Address hints never grant authority. `pharos-mesh-node save-peer` accepts `--peer-tcp-host` plus `--peer-tcp-port` for existing Core administration. This helper is not product CLI signed pairing. `ReplicaHandle::transport_status` and metadata-only correlated RPC completion logs expose observed transport activity; startup visibility alone does not prove remote reachability. There is no automatic cross-route retry. Normal owner CLI/API now reads/sets an existing paired route through `pharos pairing route --machine ID [--transport tcp --host HOST --port PORT | --transport iroh]`; unknown/revoked peers cannot be enrolled this way. Physical Tailscale TCP Session52 and LAN .local TCP main/two-child74 are recorded in CROSS-DEVICE-COMPATIBILITY.md E20–E22, alongside prior Iroh and offline proofs E15–E19. Address selection does not grant permission or retry an action. Bonjour service advertisement/discovery remains open; automatic cross-transport fallback is research only. The following Host Session receipt checkpoint supersedes the earlier in-memory action guard.


### Durable Host Session receipts

`shared.session.mesh_action_receipts` runs the portable `pharos-replica` receipt tests, including the frozen schema1 success/rejection fixture and a real owned child process exiting after a synthetic effect. The child entry point is ignored in ordinary test enumeration and invoked explicitly by its parent. The suite rejects effect/key conflicts, unsupported storage versions and duplicate execution after restart; it preserves unknown results after provider/write failure. A deliberate replay-bypass mutation failed the restart test, then source restoration returned the suite to green.

`<data-dir>/mesh/action-receipts.sqlite3` is private durable state, not an expendable cache. Keep it with the mesh identity across upgrades. There is no automatic expiry or repair of unknown/future schemas. Same-key known failures retain their original rejection; a genuinely new action needs a new key. Historical sends preceding ledger creation cannot be reconstructed safely. Generic older-peer action support does not promise this durability, and Runtime/Channel delivery actions are separate remaining work. No automatic cross-route retry is enabled. Native startup tests can retain SQLite/API observations when the owned test runner supplies `PHAROS_NATIVE_EVIDENCE_DIR`; default runs use temporary profiles. The [cross-device plan](../2026-11-19_cross-device-core-plan.md) records raw artifacts, source/binary hashes and real-provider limitations.


### Durable action negotiation and mixed versions

RPC/API0.2.2 requires `host-session-action-v2` plus `host-session-durable-actions-v1` for remote Session mutations. Requests use payloadVersion2; results remainv1 to preserve schema1 receipts. No automatic v1 downgrade is permitted. Update both backends for writes; older typed config can remain readable with mutation flags disabled. The registered shared transport-error checks exercise the admission policy, and protocol/receipt fixtures protect version/result compatibility.

The native `pharos-mesh` target `durable_action_negotiation` tests the actual caller against a mutual TLS/TCP fixture: missing support, wrong owner/service/protocol, incomplete capability sets, a receiver downgrade after hello and a functioning positive action. It also checks read-only config projection from a typed older owner. This requires native Iroh binding for the caller and is not real provider acceptance. `host_session_smoke`, `remote_session_bridge` and ordinary `paired_session_startup` provide the matching current-peer, preserved provider-error cause/no-duplicate and restart regressions. The old bridge assertion failure remains retained; the replacement requires the original cause, explicit uncertainty and exactlyone provider attempt for a stable request key.


### Scoped paired Chat operations

`shared.channel_thread.peer_chat_wire`, `peer_chat_scope`, `peer_chat_cli` and `peer_chat_gateway_auth` register portable wire validation/redaction, strict owning-store authorization/reply idempotency, executable CLI routing/input guards and bearer-gateway scope boundaries. Run the Channel/Thread selection after provider or Core upgrades; these checks do not prove real provider execution. Native `pharos-http --test paired_session_startup` runs ordinary startup separately for explicit TCP and Iroh, including paired Chat read/reply checks and owner/caller SQLite snapshots when `PHAROS_NATIVE_EVIDENCE_DIR` is configured. Native binds require an unrestricted host; do not treat a restricted-host bind failure as a protocol verdict. Neither native fixture replaces physical two-Mac acceptance or remote wake/provider completion.


Bonjour claim validation is registered as `shared.machines_inventory_quota.bonjour_claim_validation`. Its four offline cases validate untrusted advertisements and identity conflicts; the native multicast test is explicitly ignored in ordinary runs. Run that test with `--ignored --exact` in an owned native context, and inspect its exported observations and shutdown acknowledgments. The separate `pharos-cli --test pairing_live` native suite exercises owner API/CLI discovery, no enrollment or route mutation, then an explicit route and authenticated TCP query. Neither single-host fixture establishes physical cross-host or real-provider acceptance.
