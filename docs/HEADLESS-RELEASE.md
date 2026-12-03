---
summary: Build and inspect headless Mac/Linux CLI/API/Core archives with native discovery/quota sidecars, immutable manifests and no automatic installation or service restart.
---

# Headless release packages

These archives contain the Rust `pharos` CLI/daemon, the pinned `pharos-magpie-reader`, its metadata/license, and `pharos-magpie-quota-js` sources/licenses beside the executables. They contain no Web/Swift UI, credentials, machine identity, paired peers or user Session data. Provider CLIs must already be installed and authenticated on their owning machines. Node.js is required for the JavaScript quota readers; normal CLI/Core operation does not install it.

Supported build targets here are macOS Apple Silicon (`darwin-arm64`) and Linux glibc (`linux-arm64`, `linux-amd64`). Linux builds use Debian bookworm and require a compatible runtime, including CA certificates and the target architecture’s `libgcc_s.so.1` runtime (Debian package `libgcc-s1`). Native Linux verification and emulated amd64 verification are reported separately. Public macOS Node releases require Developer ID signatures and an Apple Accepted notarization receipt; use [Node installation](node-installation.md) for shell/Homebrew setup. Local packages built without `--notarization-receipt` remain ad-hoc development artifacts. macOS packages target Apple Silicon and macOS 13+, not Intel.

## Build

Build the CLI with the pinned project Rust toolchain and locked dependencies:

```sh
cargo build --locked --release --manifest-path rust/Cargo.toml -p pharos-cli
bash Scripts/build_linux_artifacts.sh arm64 /absolute/new/linux-arm64
bash Scripts/build_linux_artifacts.sh amd64 /absolute/new/linux-amd64
```

The Linux builder uses a narrow context containing committed `rust/` files and the Dockerfile, never the full personal checkout. It cross-links the target when the builder architecture differs. Existing output directories are refused; failed logs/contexts remain under `internal/`. It does not launch a daemon, install a service or prune shared Docker resources.

Build the immutable Magpie reader and JavaScript bundle with `Scripts/build_magpie_reader.py` and `Scripts/build_magpie_quota_js.py`. Go reader target builds must match their platform; the native adapter tests are not cross-platform execution proof. Package with `Scripts/package_core_release.py --help`. Each package has a `MANIFEST.json`, per-file `SHA256SUMS` and an archive checksum. Check the manifest's source, recipe and target before deploying. Component package version remains the workspace version; archive release labels also identify the source commit.

## Inspect and start manually

1. Verify the archive checksum, extract it to a fresh versioned directory, then verify `SHA256SUMS` inside it. Keep `bin/pharos-magpie-reader*` and `bin/pharos-magpie-quota-js/` beside `bin/pharos`.
2. Check `bin/pharos --help` and `bin/pharos --version`. The CLI component version is distinct from the archive release label and source commit in `MANIFEST.json`. A provider login or a successful help command alone is not daemon acceptance.
3. Preserve the existing Pharos data directory and identity during an upgrade. A clean directory creates a new logical node; copying another node's identity can produce duplicate logical identities. Run only one copy of a persisted identity and only one daemon per host.
4. Obtain the private owner-token file through the credential registry. Start the service only after the owner has approved replacing any existing daemon:

```sh
bin/pharos serve --addr 127.0.0.1:18790 \
  --data-dir /absolute/persisted/pharos-data \
  --owner-token-file /absolute/private/owner-token \
  --session-adapter auto
```

Use the same state and configuration for rollback; retain the old executable and back up the data before changing a deployment. Packaging does not authorize stopping an existing daemon, modifying account credentials, changing pairing or starting on another machine. No service auto-enablement is included.

## Native reader protocol

The native reader is a private JSON IPC adapter, separate from the JavaScript quota reader. For passive Session inventory, provide an absolute private profile path and a bounded Session limit:

```sh
printf '%s\n' '{"payloadVersion":1,"limit":5}' | \
  bin/pharos-magpie-reader --profile /absolute/private/reader-profile
```

The Session request does not accept `refresh`; a missing `limit` or unknown field is rejected with a redacted error. Native quota uses `--quota-profile` with `{"payloadVersion":1,"refresh":false}`. New reader builds expose `--help` and `--version` without touching a profile; previously packaged reader builds do not. An `unavailable` response proves neither a loader failure nor successful Session discovery; retain the exact invocation and use the correct request schema.

## Error records

The daemon writes tracing/error output to stderr. A supervisor must retain and rotate that output (for example journald on Linux or private log files managed by launchd on macOS). The executable does not currently create a rotating log file or upload crash/error reports. Some failures occur before tracing initializes, so capture plain stderr too.

Session history stores canonical turn outcomes; durable remote-action receipts record pending/known outcomes and request identity. A completed receipt means the result was stored, not that a provider succeeded. `cancelled`, `unknown` and pending outcomes must remain explicit; do not blindly retry an uncertain action. Optional Codex status tracing is documented in `docs/cli-daemon.md`; it is not a cancellation fix. Logs and data stores may contain personal information: keep them private and do not include them in a public release archive.

Empty approval/question stores may have no snapshot file until the first mutation. Startup enables file-backed storage; it does not prove an approval/question was written. Use an actual pending item, its persisted snapshot and restart recovery to verify durability.
