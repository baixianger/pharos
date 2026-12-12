---
summary: Install and upgrade the signed Apple Silicon CLI, Node and TUI on macOS 13+, preserving the Node identity and service data.
---

# Install Node

Apple Silicon, macOS 13 or later. Pick one installation method. This installs the Pharos CLI, Node and TUI, including the managed update command. Provider CLIs and their accounts remain separate.

## Shell

```sh
curl -fsSL https://raw.githubusercontent.com/baixianger/pharos/main/Scripts/install.sh | sh
```

The script verifies the archive checksum, internal file checksums and Apple Developer ID signatures, installs under `~/.local/share/pharos`, and links `pharos` and `pharos-node` into `~/.local/bin`. It then runs setup using the terminal for interactive input. Add `~/.local/bin` to your shell's `PATH` if needed. If login is interrupted, continue with:

```sh
~/.local/bin/pharos-node setup
```

For download/install only, set `PHAROS_INSTALL_ONLY=1` on `sh`; setup remains required.

## Homebrew

```sh
brew install baixianger/pharos/pharos
brew trust --formula baixianger/pharos/pharos
pharos-node setup
```

The Formula installs the same signed release, with Node.js for the JavaScript quota readers. It does not authenticate or start a service during `brew install`. Setup starts the service through `brew services`.

On Homebrew versions that require tap trust, trust only this Formula before setup. Explicit installation can succeed while later service commands reject an untrusted Formula. This is permission to load the Homebrew recipe, separate from Apple's executable signature and Pharos account sign-in. Do not disable Homebrew trust checks or trust the whole tap as an installation workaround. Older Homebrew versions without `brew trust` can omit that command. Node configuration stays separate from Homebrew's configuration and trust store.

## First setup

Setup opens the Server's device sign-in page and prints a short verification code. Sign in, approve that code, then confirm enrolling this machine in the terminal. The default Server is `https://pharos.constpi.com`. With several workspaces, specify `pharos-node setup --tenant ID`.

The service starts at login, restarts after a crash and reconnects after network loss. Closing the terminal leaves it running. Setup reports online only after local health, an authenticated Server heartbeat and a Server credential check pass. The first heartbeat can take about 45 seconds. A failed or pending setup is not an online Node.

This Server-connected installer uses outbound WSS and does not start the separate paired-machine control transport. Remote capabilities and authorized directories keep their existing local policy; setup enables none. The service policy is `~/Library/Application Support/PharosNode/node-policy.json`. Provider and macOS permissions remain explicit. Shell installations need an existing `node` executable on their service `PATH` for JavaScript quota readers; other Node functions do not require Node.js.

## Upgrade

Older 2.0.4 clients check upgrades with `pharos update --check`. Their updater cannot replace a running Node automatically. Version 2.0.2 has no update command. For this one-time transition, finish current work, stop the Node, upgrade through the original installer, then start it again. Homebrew uses `brew upgrade baixianger/pharos/pharos`; shell recovery uses the installation entry with `PHAROS_INSTALL_ONLY=1`. Keep the existing data directory and pairing.

Version 2.0.28 continues the 2.0.8 managed-service handoff on macOS. Real shell launchd and Homebrew upgrades verified the running executable, unchanged identity and service configuration, and authenticated Server heartbeat. Shell installation failure after stopping restored the original service; a subsequent retry succeeded. Once both the installed CLI and Node support this protocol, the routine entry is:

Real 2.0.8 to 2.0.9 Shell and Homebrew upgrades verified retained v4 data and backup, v5 migration, identity and authenticated heartbeat. An initially stopped Node stayed stopped.

When a newer Node first starts with a version 4 lifecycle database, its service helper prepares version 5 before starting the daemon. It retains a separate version 4 backup in the Node runtime directory. An active old Node or a failed migration prevents startup; inspect `node.log` and preserve the database and backup before recovery. Older binaries cannot read the migrated store, so rollback requires restoring its matching backup while the Node is stopped.

```sh
pharos update --check
pharos update
```

In 2.0.9, `pharos update` asks for confirmation and installs; `--check` only checks availability. Installed 2.0.8 still needs `pharos update --apply` for its first upgrade. The updater uses the installation receipt to keep the original channel and paths: Homebrew upgrades the original Formula; a shell installation updates its original root and command links. The installer records `installRoot` and `binDir`; older shell receipts are accepted only when their original links can be proved. Unknown ownership, a foreign service or ambiguous locations are refused. `--yes` is for approval already obtained. `--to X.Y.Z` explicitly selects a newer immutable version, including a release being validated before latest promotion; it does not permit downgrades.

The updater downloads and verifies before stopping a service. A shared task lease and exclusive update lease fence new work; any active or unresolved managed task defers automatic handoff. A supported owner status response alone is not an idle guarantee. After acquiring the exclusive lease, the updater rechecks durable turn/request/queue state and unacknowledged owner-operation receipts, stops only its verified service, waits for the host daemon lease, applies the prepared package, and verifies the installed version/checksum/channel/location. It then restores the previously running service and checks the same identity, credentials and authenticated Server heartbeat. A previously stopped Node stays stopped. Failed installation attempts restore the previously running service when possible and report recovery failure explicitly.

After confirmation, interactive terminals show the current upgrade stage: index refresh/download, installation, verification and service restoration. Homebrew index refresh can take several minutes. Progress uses terminal stderr; redirected output and the final JSON result keep their existing format. These stage messages do not report a download percentage or completion before verification.

A process replacement has a brief reconnect; it is not uninterrupted execution of active Agent work. Older or unavailable Nodes without the maintenance protocol defer; use the one-time stopped-service transition. The updater does not reconcile or delete unresolved operations. When a Node was already manually stopped, its package can be replaced while its records remain untouched and its service remains stopped. Linux/Windows managed handoff has not been released or accepted. Homebrew/systemd service identity checks do not imply logout/reboot acceptance.

Shell installations can set `PHAROS_INSTALL_ROOT` and `PHAROS_INSTALL_BIN_DIR` on initial installation; both must be absolute, owned locations. Routine upgrades reuse those recorded paths. Changing install channels or moving the service/data directory is a separate migration.

### Recovery for older Homebrew updaters

Upgrade directly to the latest release; intermediate versions are not required. In 2.0.13 and 2.0.14, retained Homebrew kegs can enlarge package metadata beyond the old updater's capture limit and produce `Homebrew package identity unavailable`. Version 2.0.15 corrects that capture. Updaters through 2.0.15 also depend on GitHub's anonymous REST API for version discovery; a shared IP can exhaust its rate limit and produce `Version check unavailable`.

At an idle point, bypass the affected updater once through the original Homebrew installation:

```sh
brew update
HOMEBREW_NO_INSTALL_CLEANUP=1 brew upgrade baixianger/pharos/pharos
pharos-node restart
```

Wait for reconnection, then check `pharos --version` and `pharos-node status`. This briefly restarts the Node; it is a manual recovery, not the managed updater's task-admission handoff. Keep the existing identity and service configuration; do not rerun setup or delete old kegs to evade metadata errors. The signed 2.0.13 to 2.0.15 package upgrade and retained identity/service were verified in a task VM using a local candidate tap; public asset/tap verification is separate.

Current version discovery falls back from the REST API to the fixed official latest-release manifest. Both responses have bounded size/time; only validated stable versions are used. No GitHub token is required. See [GitHub release links](https://docs.github.com/en/repositories/releasing-projects-on-github/linking-to-releases) and [REST API rate limits](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api).

## Manage

```sh
pharos-node status
pharos-node restart
pharos-node stop
pharos-node start
pharos-node uninstall
```

`uninstall` removes/stops the service and preserves Node identity, operation journals and data. For Homebrew, stop the service with `pharos-node uninstall`, then `brew uninstall pharos` to remove executables. Shell installation files remain under `~/.local/share/pharos` and links under `~/.local/bin`.

Identity, private owner token, configuration, runtime data and private `node.log` live under `~/Library/Application Support/PharosNode/`. This default is separate from the legacy combined `Pharos` data root; nesting a Node runtime under that root is rejected. Logs do not rotate automatically. Keep them private and remove old logs only while the service is stopped. Back up this directory before resetting the identity.

Rerunning setup reuses and checks its saved Node credential. It refuses to overwrite an unrelated executable or start over an unknown Node on port 18790. A legacy manual deployment needs an explicit state/service migration first. Stop the previous manager before switching between shell and Homebrew; both use the same new service data directory.

## Release

The release includes CLI/daemon, native Magpie reader, JavaScript quota bundle, licenses and immutable checksums. Developer ID Application signs the executables with hardened runtime and an Apple secure timestamp. `Scripts/sign_core_release.py` uses `rcodesign` and `notarytool`; its Apple Accepted receipt binds the exact executable hashes. `Scripts/package_core_release.py --notarization-receipt FILE` rejects mismatched binaries, incorrect signing identities and an accidentally raised minimum macOS version.

Signing keys and the notarization API key are injected from the credential registry, never committed or embedded in packages. Keychain import is not required. The signed standalone executables use Apple's online notarization lookup; standalone Mach-O files cannot carry stapled tickets. Native `.pkg`/`.dmg` and desktop installers remain separate future delivery work. See [headless packaging](HEADLESS-RELEASE.md) for builds and Linux targets.
