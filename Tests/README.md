---
summary: Use the backend regression navigator for requirements and fast contract discovery; provisioned CI gates and explicitly authorized live checks provide separate evidence.
---

# Backend regression entry

`Tests/Backend/requirements.json` maps key backend requirements to existing suites and states their real-environment boundaries. It is not a list of every test. `partial` means the mapped suite alone does not close the requirement. `list` and `validate` do not execute tests:

```sh
python3 Scripts/backend-regression.py list
python3 Scripts/backend-regression.py validate
python3 -m unittest discover -s Tests/Backend -p 'test_*.py' -v
python3 Scripts/backend-regression.py run --profile contracts --output internal/evidence/backend-contracts-<unique-run>.json
```

With the CI Python 3.12 and the pinned dependencies from `Tests/Contracts/requirements-kanban.txt`, the contracts profile runs Python's native discovery for all `Tests/Contracts/test_*.py`, `Tests/Deployment/test_*.py`, provider-runner and backend gate checks, captures collected and executed IDs, checks named critical anchors and rejects missing reports, skips, failures and empty collection. Output must be a new path; a PASS applies only to those suites, never the entire backend. The report records the commit, tracked diff and untracked file hashes before and after the run, failing if they differ; binary/image identity is separate and must be preserved with native CI evidence. The profile also runs its own negative controls.

`run --profile native` reports BLOCKED: its entries require provisioned environments and are intentionally not run by this wrapper. In CI use the existing `Scripts/ci_server_gates.sh` and `Scripts/ci_native_typed_gate.sh`, with their prerequisites, plus `Scripts/ci_backend_joint_gate.sh`. See `.github/workflows/ci.yml` for actual configured commands and features. For provider-specific selection use `python3 Scripts/provider-regression.py list` and its documented offline/live modes; do not treat runner self-tests as adapter tests. Required ignored tests need explicit native `--ignored` execution and measured results, not just `--list`.

Rust private module tests remain next to implementation because moving them would change visibility; Rust integration targets remain under each crate's `tests/` because Cargo discovers them there. `Tests/` contains cross-cutting contracts, deployment and runner controls. Do not copy all discovered test IDs into this file. During implementation of native profiles, compare native Cargo `--list` IDs for the exact package/features against required anchors and executed results; a zero match or ignored-only result is not a pass.

Node restart regressions run with `cargo test --locked --manifest-path rust/Cargo.toml -p pharos-session --lib` and the CLI unit suite. The session suite must protect never-started Claude recovery and refuse ambiguous history; `node_worker::cancellation_tests` must cover exact-request reconciliation, unchanged grant/policy checks, legacy journal isolation and pending WSS receipt retry. CI executes the full session library suite and the CLI unit suite. Their local protocol peers are controlled test doubles; separately restart the real Node connection during a real provider action, check the same operation/attempt and exactly one effect, and verify an acknowledged cancellation after the original action deadline. A completed model run without a matching tool/task receipt does not satisfy this live check.

Full release evidence additionally needs the same candidate's exact binary/image identity, owned DB migration and recovery, and authorized real Linux Server–Mac Node, provider, SA, Channel and integration workflows. Historical evidence is version-scoped. Linear external delivery is blocked without an authorized personal token; cloud MCP OAuth is reserved; DSH exact turn cancel is unsupported and must fail safely; inventory with `sourceComplete=false` is partial. Unknown, blocked, skipped, missing or stale results cannot satisfy a required profile. Keep credentials and raw sensitive material out of reports.

Native entries are explicit, provisioned operations, not automatic results from this navigator:

- Device login/Node recovery: `Tests/CLI/run_identity_acceptance.sh ABSOLUTE_CLI ABSOLUTE_NEW_ROOT` requires a built CLI and a new isolated root; it runs an ignored Cargo integration and checks captured source/binary hashes.
- PG identity/migration: in the `rust/` directory, `python3 ../Scripts/ci_pg_identity_gate.py` requires the disposable CI PostgreSQL service and identity job environment shown in `.github/workflows/ci.yml`. Other PG business migration fixtures remain separate and may be blocked.
- Linux image: `python3 Scripts/verify_linux_server_image.py --image-id <immutable-image-id> --diagnostic-root <new-absolute-private-root> --port <unused-loopback-port>` requires Docker and a candidate image. Its diagnostic smoke is not the full real-stack workflow.
- Worker and WS joint gate: `Scripts/ci_backend_joint_gate.sh` requires its declared CI prerequisites and executes the selected ignored tests.

These mappings are suite-level navigation, not proof every promise is covered. Inspect each native result and separately perform the live checks recorded in the catalog.
