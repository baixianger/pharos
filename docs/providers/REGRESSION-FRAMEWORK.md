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
| [`scripts/provider-regression.py`](../../scripts/provider-regression.py) | Targeted CLI runner (`list`, `versions`, `run`, `compare`, `verify-detection`). |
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

### 1. Check installed CLI versions & detect version drift

```bash
python3 scripts/provider-regression.py versions
# Fail with exit code 3 if any installed CLI differs from baselineVersion:
python3 scripts/provider-regression.py versions --fail-on-bump
```

### 2. List checks by provider, transport, capability, or version

```bash
# List all offline checks for bumped CLIs:
python3 scripts/provider-regression.py list --version bumped --mode offline

# List checks for a specific provider & capability:
python3 scripts/provider-regression.py list --provider codex,agy --capability session,hitl

# List opt-in live probes:
python3 scripts/provider-regression.py list --mode live
```

### 3. Run offline regression suite (default, safe, zero live calls)

```bash
# Full offline regression across all providers and shared contracts:
python3 scripts/provider-regression.py run \
  --mode offline \
  --include-unselected \
  --output-dir internal/evidence/provider-regression/baseline

# Targeted offline run for one transport or bumped CLIs only:
python3 scripts/provider-regression.py run --transport acp-stdio
python3 scripts/provider-regression.py run --version bumped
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
python3 scripts/provider-regression.py run \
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
python3 scripts/provider-regression.py compare \
  internal/evidence/provider-regression/before/report.json \
  internal/evidence/provider-regression/after/report.json \
  --json-out internal/evidence/provider-regression/upgrade-diff.json
```

`compare` exits **1** if any previously `passed` check regresses, prints the
version changes and failing capabilities, and maps each regression to the exact
`impactedImplementationPaths` declared in `regression-matrix.json`.

### 6. Prove regression detection catches incompatibilities

```bash
python3 scripts/provider-regression.py verify-detection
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
