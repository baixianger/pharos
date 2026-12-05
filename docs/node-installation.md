---
summary: Install and upgrade the signed Apple Silicon CLI, Node and TUI on macOS 13+, preserving the Node identity and service data.
---

# Install Node

Apple Silicon, macOS 13 or later. Pick one installation method. This installs the Pharos CLI and Node; the 2.0.4 package also includes the TUI and update command. Provider CLIs and their accounts remain separate.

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

Version 2.0.2 does not have `pharos update`. To upgrade to 2.0.4, complete current work and stop the Node, then use the original installation method. For Homebrew, run `brew upgrade baixianger/pharos/pharos`. For a shell installation, run:

```sh
curl -fsSL https://raw.githubusercontent.com/baixianger/pharos/main/Scripts/install.sh | PHAROS_INSTALL_ONLY=1 sh
```

Then run `pharos-node start` and `pharos-node status`. Preserve the existing Node data and identity. New shell and Homebrew packages record their installation owner.

From 2.0.4 onward, check without changing the installation:

```sh
pharos update --check
```

When you have chosen to upgrade and current work has finished:

```sh
pharos-node stop
pharos update --apply
pharos-node start
pharos-node status
```

`--apply` asks for confirmation and uses the recorded installation method. If the Node is running or its offline state cannot be proved, the update is deferred; it does not stop or restart the service for you. `--apply --yes` is available after explicit approval.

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
