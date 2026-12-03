---
summary: Build and inspect headless Mac/Linux CLI/API/Core archives with native discovery/quota sidecars, immutable manifests and no automatic installation or service restart.
---

# Headless release packages

These archives contain the Rust `pharos` CLI/daemon, the pinned `pharos-magpie-reader`, its metadata/license, and `pharos-magpie-quota-js` sources/licenses beside the executables. They contain no Web/Swift UI, credentials, machine identity, paired peers or user Session data. Provider CLIs must already be installed and authenticated on their owning machines. Node.js is required for the JavaScript quota readers; normal CLI/Core operation does not install it.

Supported build targets here are macOS Apple Silicon (`darwin-arm64`) and Linux glibc (`linux-arm64`, `linux-amd64`). Linux builds use Debian bookworm and require a compatible runtime, including CA certificates and the target architecture’s `libgcc_s.so.1` runtime (Debian package `libgcc-s1`). Native Linux verification and emulated amd64 verification are reported separately. Public macOS Node releases require Developer ID signatures and an Apple Accepted notarization receipt; use [Node installation](node-installation.md) for shell/Homebrew setup. Local packages built without `--notarization-receipt` remain ad-hoc development artifacts. macOS packages target Apple Silicon and macOS 13+, not Intel.

## Cross-platform distribution plan

Accepted direction, not a claim of released support: one package contains both the CLI and the local Node. macOS shell/Homebrew installation is verified. Linux binaries have native CI build checks, but the public one-command service installer remains to be implemented. Native Windows compilation, private file access, process ownership, service startup and packaging remain to be implemented and verified on Windows. The existing macOS installer must not advertise these platforms as supported yet.

| Platform | Installation direction | Default background manager |
| --- | --- | --- |
| macOS | Existing shell installer and personal Homebrew tap | Per-user LaunchAgent; Homebrew uses `brew services` |
| Linux | Shell installer first; Linux Homebrew may be added to the same Formula after validation | `systemd --user` |
| Windows | Native PowerShell/installer entry; WinGet manifest after a verified signed release; Scoop remains optional | Current-user login task through Task Scheduler |

Homebrew supports Linux and WSL2, but that does not make Pharos's current macOS-only Formula or service helper portable. Do not require Linux users to install Homebrew just to install Pharos. Windows WinGet is Microsoft's package manager; publishing a package to its public index requires manifest submission and validation, separate from publishing a GitHub Release. A self-owned Scoop bucket is a lighter alternative for direct distribution, not an additional first-release requirement.

Package installation must work without interactive account login. The explicit `setup` flow handles sign-in and enrollment, then starts the user's background service. The standalone script may hand off directly to this interactive flow; package-manager installation prints the setup command instead. Neither route defaults to a machine-wide privileged service. Per-user startup does not promise operation before login or after logout; Linux lingering and machine-wide unattended service accounts are separate operator choices.

Ordinary branch pushes run checks. A version-tag push (`vX.Y.Z`) invokes a separate release workflow, builds the tagged source on the supported native runner matrix, verifies the exact packaged binaries, signs them, and publishes only after all required targets pass. Release signing credentials belong in the central registry and approved CI secret injection, never in artifacts. A GitHub artifact is a build result; GitHub Release publication and Homebrew/WinGet index updates are separate outcomes and must be reported separately. Do not overwrite released version assets.

Updates follow installation ownership: Homebrew/WinGet/Scoop installations use that manager's update command; standalone installations use the planned `pharos update` entry. That command dispatches to the recorded installation owner: Homebrew to `brew upgrade`, WinGet/Scoop to their respective managers, and standalone scripts to the verified standalone updater. Record provenance at installation rather than guessing from whichever executable happens to be on PATH; refuse unknown or conflicting ownership instead of overwriting another manager’s files. Version detection and installation are separate operations. The planned CLI update notice is non-blocking, uses fixed product-owned text, leaves stdout/JSON and exit status intact, and directs Agents to continue their current task before asking the user about upgrading. No reply is not approval. Confirmed upgrades wait for an idle Node; an update must not interrupt active Agent work. No update checker, notice or self-updater has shipped yet. Policy: [ADR-0023 §9](adr/0023-desktop-client-and-local-first-data-routing.md).

Official references checked 2026-12-03:

- [Tailscale Linux installation](https://tailscale.com/docs/install/linux): shell entry and distribution packages; static binaries remain an alternative.
- [Ollama Windows](https://docs.ollama.com/windows): per-user installation delivers both a command and a background process without requiring Administrator.
- [Syncthing automatic startup](https://docs.syncthing.net/users/autostart.html): distinguishes user login from machine startup and documents Task Scheduler, launchd and systemd choices.
- [Homebrew on Linux](https://docs.brew.sh/Homebrew-on-Linux) and [Formula service files](https://docs.brew.sh/Formula-Cookbook#service-files): Linux support and native service integration.
- [WinGet](https://learn.microsoft.com/en-us/windows/package-manager/winget/) and [manifest submission](https://learn.microsoft.com/en-us/windows/package-manager/package/winget-validation): installer distribution and index validation.
- [Scoop manifests](https://github.com/ScoopInstaller/Scoop/wiki/App-Manifests): versioned archive URLs, checksums and command shims.
- [uv installation and upgrades](https://docs.astral.sh/uv/getting-started/installation/): shell/PowerShell entry points; self-update belongs only to standalone installations.
- [GitHub workflow triggers](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#push): branch and tag pushes can select different workflows.

## Release terminology / 发布术语

These names describe delivery steps, not proof that every platform or channel is already released. Product-specific definitions live in [GLOSSARY.md](../GLOSSARY.md#local-client-delivery--本地端交付).

| English | 中文 | Meaning for Pharos |
| --- | --- | --- |
| Platform / architecture | 平台／架构 | Operating system and CPU target, such as macOS / arm64 or Linux / amd64. |
| Build | 构建 | Compile the tagged source into binaries for a target. |
| Artifact | 产物 | The resulting binary, archive or evidence file; a CI artifact is not automatically a public release. |
| Release / version tag | 发布版本／版本标签 | A release groups verified public packages; a Git tag such as `v2.1.0` selects its source. |
| CI (Continuous Integration) | 持续集成 | Checks run on ordinary pushes and pull requests. |
| CD (Continuous Delivery / Deployment) | 持续交付／持续部署 | Preparing releasable packages / actually installing a version into an environment. Building a Server image does not deploy it. |
| Installer / standalone installer | 安装器／独立安装器 | The shell or PowerShell entry that installs the local package without a package manager. |
| Package manager | 包管理器 | Homebrew, WinGet or Scoop owns installation and upgrades made through that channel. |
| Homebrew tap / Formula | Homebrew 配方仓库／配方 | Our `baixianger/pharos` tap contains the `pharos` Formula; this spelling is **tap**, not tab. |
| WinGet manifest / Scoop bucket | WinGet 软件清单／Scoop 清单仓库 | Package-index metadata pointing to a verified release; index acceptance is separate from uploading the package. |
| Background service / login startup | 后台服务／登录自启 | Keep Node running under the user's account and start it on login. This does not promise operation before login or after logout. |
| LaunchAgent / systemd user service / scheduled task | macOS 用户服务／Linux 用户服务／Windows 计划任务 | The respective per-user background managers selected for Pharos. |
| Code signing / notarization | 代码签名／公证 | A signature identifies the publisher; Apple's notarization is an additional macOS check. These do not sign a Node into Pharos. |
| Checksum / provenance | 校验和／来源记录 | Verify package contents / record which source and installation channel produced the installed copy. |
| Update / rollback | 升级／回滚 | Install a newer / retained earlier package while preserving identity and user data, subject to data compatibility. |

## Build

Build the CLI with the pinned project Rust toolchain and locked dependencies:

```sh
cargo build --locked --release --manifest-path rust/Cargo.toml -p pharos-cli
bash Scripts/build_linux_artifacts.sh arm64 /absolute/new/linux-arm64
bash Scripts/build_linux_artifacts.sh amd64 /absolute/new/linux-amd64
```

The Linux builder uses a narrow context containing committed `rust/` files and the Dockerfile, never the full personal checkout. It cross-links the target when the builder architecture differs. Existing output directories are refused; failed logs/contexts remain under `internal/`. It does not launch a daemon, install a service or prune shared Docker resources.

Build the immutable Magpie reader and JavaScript bundle with `Scripts/build_magpie_reader.py` and `Scripts/build_magpie_quota_js.py`. Go reader target builds must match their platform; the native adapter tests are not cross-platform execution proof. Package with `Scripts/package_core_release.py --help`. Each package has a `MANIFEST.json`, per-file `SHA256SUMS` and an archive checksum. Check the manifest's source, recipe and target before deploying. Component package version remains the workspace version; archive release labels also identify the source commit.

## Personal Apple release identity

Pharos publishes under the owner's personal Apple Developer team **Xiang Bai (`TN7ZDD72P2`)**, with bundle identifiers under `me.pai.pharos`. Use this personal identity, never an employer's certificate or account. The decision is recorded in [ADR-0023 §8](adr/0023-desktop-client-and-local-first-data-routing.md#8-个人发布身份与安装授权分层2026-12-03-已接受).

The credential registry holds the authoritative records:

| Record | Purpose |
| --- | --- |
| `pharos-personal-mac-pro-developer-id-key` | Developer ID Application private signing key |
| `pharos-personal-mac-pro-developer-id-cert` | Matching public certificate for the personal team |
| `pharos-personal-notary-api` | App Store Connect team Developer API key and its public key/issuer metadata |

The notary key has team-wide Developer scope, not Pharos-only scope. Resolve these records through the central `credential-registry` skill, materialize private working copies under ignored `.credentials.local/`, and inject file paths with its `local run` command. Do not copy secret values into commands, docs, Git, release assets or logs. Keychain import is not required by the current signing implementation.

For a new native executable build:

1. Build the target CLI, reader and quota bundle. Preserve the reader metadata and license.
2. Run `Scripts/sign_core_release.py --help`, then invoke it through the registry with the three records above. It signs both native executables with `rcodesign`, requires hardened runtime and an Apple secure timestamp, and submits them with `notarytool`. Obtain key ID and issuer from registry metadata.
3. Require an Apple `Accepted` receipt. Keep the signing output and complete receipt privately under `internal/releases/`; the receipt binds the hashes of the exact signed executables.
4. Package with `Scripts/package_core_release.py --notarization-receipt FILE` and a new release version/source commit. It verifies the personal team signature, exact notarized hashes and macOS minimum version; include licenses, manifest and checksums. Inspect those files before publishing.

The two Mach-O executables carry Developer ID signatures. Shell helpers and JavaScript sidecars are covered by package checksums; they are not separately Apple-signed executables. Standalone Mach-O files cannot carry stapled tickets, so Gatekeeper uses Apple's online notarization lookup. A helper-only patch may reuse the unchanged signed executables and their matching Accepted receipt; publish a new archive version with fresh checksums instead of replacing an existing release's assets. Future `.pkg` delivery additionally needs Developer ID Installer signing.

These release credentials do not authenticate an installed Node to Pharos. Homebrew Formula trust and the user's CLI device sign-in/Node enrollment are separate installation steps in [Node installation](node-installation.md).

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
