---
summary: pharos serve runs the shared Rust daemon without UI assets; a fixed host lock rejects every additional production daemon.
---

# CLI and daemon

The Rust Core owns Machines, Sessions, Channels and child Threads. Agents operate it through the CLI or API. Web and Swift UI are human clients of the same Core and state. The daemon does not require either UI.

Build and start:

```sh
cargo build --manifest-path rust/Cargo.toml -p pharos-cli
rust/target/debug/pharos serve --session-adapter claude --owner-token-file /private/path/owner-token
```

`serve` stays in the foreground for a user service manager to supervise. It defaults to `127.0.0.1:18790`. `--addr`, `--data-dir`, `--session-adapter` and `--owner-token-file` configure it. Non-loopback API listeners require a token. Use a private registry-backed token file; never put the token value in arguments. CLI clients use the same file:

```sh
pharos machine list --owner-token-file /private/path/owner-token
pharos session get --session peer:OWNER:SESSION --owner-token-file /private/path/owner-token
```

`PHAROS_ADDR`, `PHAROS_DATA_DIR` and `PHAROS_SESSION_ADAPTER` configure the headless entry. Web asset configuration is ignored. `/health` stays public; API routes retain the existing bearer/scoped-member authorization. `/` and `/workspace.html` do not expose a UI. Provider actions use the explicitly selected adapter; unsupported actions still fail.

The daemon acquires a fixed Unix host lock at `/tmp/me.pai.pharos.daemon.lock` before opening application data or starting provider/mesh work. The file contains no credentials. It is independent of HOME, TMPDIR, listener ports and data directories. The shared Mesh Core lease guards `pharos serve`, legacy `pharos-web` and diagnostic `pharos-mesh-node serve`. A second production daemon exits with `already running`; changing these options cannot bypass ownership. Never delete the lock file: replacing its inode would defeat mutual exclusion. The OS releases the lock after a crash. The implementation uses [Rust File locking](https://doc.rust-lang.org/std/fs/struct.File.html#method.try_lock); executable acceptance separately proves refusal, crash recovery and identity retention on the tested host.

The existing `pharos-web` executable delegates to the same startup and ownership path. It cannot run alongside `pharos serve`. A future `pharos web` should attach the human interface to the existing daemon; that UI entry is not implemented by this change. Unit/library router fixtures are not extra production daemons.

Ship `pharos-magpie-reader`, its license and the existing `pharos-magpie-quota-js/` assets beside the executable to retain native discovery/quota functionality. Keep their provenance and licenses. Do not transfer provider credentials between hosts.

Validation on a host/VM with no production daemon running:

```sh
cargo test --manifest-path rust/Cargo.toml -p pharos-cli --test headless_daemon
```

This intentionally cannot start a second production daemon on a machine already running one. Do not stop a user's daemon to make the test pass. The test starts real durable services without a provider, checks API/CLI behavior and absence of UI routes, rejects a different HOME/data-dir/port, kills only its own child and verifies restart with the same identity.
