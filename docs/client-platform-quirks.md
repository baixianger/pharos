---
summary: Pharos shares one CLI/Node core; platform quirks cover install ownership, private files and background services, with macOS observations separated from unfinished Linux/Windows adaptation.
---

# Client platform quirks

**Quirks** means platform-specific behavior that the local client must accommodate: paths, permissions, processes, installation and startup. This file records those constraints; release support still requires native acceptance. Agent protocol and Session ownership quirks are maintained separately in [Session access quirks](providers/session-access-quirks.md). One core and version line serves every platform ([ADR-0023 §9](adr/0023-desktop-client-and-local-first-data-routing.md#9-三平台发布与非阻断升级提示2026-12-03-已接受待实现)).

The public local-client channel currently covers Apple Silicon macOS; the [latest release](https://github.com/baixianger/pharos/releases/latest) and `pharos update --check` identify its version. Platform-specific acceptance rows retain their dated source boundaries; Linux and native Windows release acceptance remain open. See [installation and upgrade](node-installation.md) for current commands.

## Shared installation and upgrade behavior

| Quirk | Required behavior |
| --- | --- |
| Multiple installation channels can coexist on PATH | Record the installation owner and stable executable entry point. Upgrade Homebrew through Homebrew; standalone installs through their own updater. Reject ambiguous ownership. |
| Package installation is not account authorization | Package managers install without opening a login flow. Explicit `pharos-node setup` handles user sign-in, Node enrollment and background startup. |
| Background Node can be executing work | An update notice must preserve stdout, JSON and exit status and must not pause current work. Apply only after explicit consent; defer while Node holds its runtime lease. Use `pharos update` to confirm and apply; `pharos update --check` checks availability without applying. The former `--apply` flag remains accepted. |
| Node data outlives an installed package | Preserve identity, policies, execution records and project files across upgrades and service removal. Never create a replacement identity merely because the package version changed. |
| Login startup differs from boot without login | Default to the user's account. Unattended operation requires separate configuration and acceptance; do not silently switch to root or LocalSystem. |

## macOS — observed

| Quirk | Pharos handling / acceptance |
| --- | --- |
| Existing combined-runtime data conflicts with a nested Node root | Default to `~/Library/Application Support/PharosNode`, separate from legacy `Pharos`; retain overlap rejection. Default-root startup and Homebrew enrollment passed. |
| Application Support paths contain spaces | Quote all paths and encode LaunchAgent XML values. Shell and Homebrew setup use the same private data root. |
| Changing XDG_CONFIG_HOME also changes Homebrew's trust/config namespace | Set it only on Pharos subprocesses, never globally around `brew`. Regression: `Tests/Deployment/test_node_service_environment.py`. |
| Homebrew may require Formula trust | Trust only `baixianger/pharos/pharos` when required, not the entire tap; never disable the trust check. Actual Homebrew 7.0.16 acceptance passed. |
| Homebrew service labels vary by version | Acceptance observed `sh.brew.pharos`; older versions use `homebrew.mxcl.pharos`. The helper checks both before allowing shell setup; the label regression fails on the previous helper and passes on the corrected helper. That regression was found after 2.0.2; use the current installer, not the historical 2.0.2 helper. |
| LaunchAgents start in a user login domain | Shell setup uses `gui/<uid>`; Homebrew delegates to `brew services`. Background survival and forced reconnect passed; physical logout/login was not exercised. |
| Publisher signature and Apple notarization are separate from Pharos login | Release Mach-O files require Developer ID Application and Apple Accepted notarization. Shell/JS helpers use package checksums. No `.pkg`/`.dmg` claim. |
| GUI services do not inherit an interactive shell setup | Persist a usable service PATH. JavaScript quota readers need Node.js; provider CLIs need their own installed binaries and accounts. |
| Setting a timeout on a closed socket can fail even after the Server handled a request | HITL command/read claim endpoints have no request body in OpenAPI; send them without JSON. Keep JSON on read responses, answers and owner actions. On macOS 27.2 with ureq 2.12.1, a real worker reached TCP CLOSED before setting SO_RCVTIMEO and received EINVAL; Hyper 1.12 can close when a handler drops an unread request body. This mechanism was reproduced locally, but the original CI failure's exact close branch was not traced. Never retry a possibly applied answer to conceal a transport error. |

## Linux — native service accepted; release pending

| Quirk | Required handling / current boundary |
| --- | --- |
| A Linux binary is not a portable static binary by default | Current builds use Debian bookworm/glibc and need matching architecture, CA certificates and `libgcc_s.so.1`. Native CI builds passed; musl/Alpine support is not established. |
| systemd user services depend on a user manager | Use `systemctl --user`; detect missing systemd/session bus rather than claiming startup succeeded. At source `35ddfa8e`, Ubuntu 24.04 CI accepted real device pairing, authenticated service presence after setup exited, recovery after connector termination, and service removal preserving Node identity. Public signed-channel installation remains unaccepted; reproduce with `Tests/Deployment/linux_service_acceptance.py`. |
| User services may stop after logout | Explain optional `loginctl enable-linger` for unattended hosts; never enable it silently. Login startup and lingering are separate promises. |
| Homebrew exists on Linux but the current Formula is macOS-only | Shell installation is the primary target. Do not send Linux users to the current arm64/macOS Formula or require Homebrew. |
| Unix ownership/mode checks protect Node credentials | Preserve private roots and no-follow file access; verify actual service execution under the intended user. |

## Windows — native adaptation pending

| Quirk | Required handling / current boundary |
| --- | --- |
| POSIX uid/mode bits do not express Windows private access | `pharos-platform` owner/DACL, broad-grant rejection and junction/device-path tests passed on native Windows at a35e433d. Node private-root/token integration passed on Mac/Linux; the complete Windows Node remains unfinished. Do not substitute read-only attributes or no-op checks. |
| Unix sockets and process groups are not a native Windows lifecycle | Keep supervisor control in-process through bounded typed channels on all platforms; no Windows pipe is needed for two threads in the same Node. Owned child cleanup uses Windows Job Objects. At source `629faae9`, Windows Server 2025 passed 214 CLI tests (1 ignored), three gated-wrapper tests and two Node LAN TLS tests. Missing-gate and missing-target checks verify fixed-stage/numeric-error diagnostics without logging paths, arguments or environment. An earlier readiness failure with empty output was not reproduced in this run; its cause remains unknown. User-service installation and end-to-end enrollment remain unaccepted; these process tests do not close those gates. |
| Windows does not provide the existing Unix journal's directory-fsync contract | Worker/HITL journals use a narrow SQLite WAL + FULL adapter; Unix keeps its existing JSON journal. Require SQLite 3.51.3 or later, verify scope/schema/settings, persist started state before external effects, and reconcile unknown results. An existing journal lock with a missing database is an error. Process-crash/reopen tests are not physical-power-loss acceptance. SQLite documents WAL + FULL as ACID, while a Windows VFS directory-entry durability report remains unresolved; losing both lock and database cannot be distinguished from first initialization by this local adapter. See the [synchronous contract](https://www.sqlite.org/pragma.html#pragma_synchronous) and [upstream report](https://sqlite.org/bugs/forumpost/72c5e8631e733aea). |
| LocalSystem sees a different home and credentials | Default to a current-user login task, with explicit executable, working directory and environment. Actual login/restart acceptance is pending. |
| Drive letters, backslashes, Unicode and spaces affect paths | Use path APIs and argument arrays; test non-ASCII and spaced user directories. Reject state paths using device names (`NUL.txt`, `COM¹`) or alternate data streams before opening. Do not build commands by shell concatenation. |
| An executing executable cannot be replaced like a Unix symlink target | Plan staged replacement after Node stops; verify the new executable and preserve rollback files. Native update acceptance is pending. |
| PowerShell, WinGet and Scoop are distinct install owners | Provide a native entry, then route upgrades to the owner. Public WinGet index acceptance is separate from GitHub Release publication; Scoop is optional. No Windows channel is published yet. |
| Apple signing does not sign Windows executables | Windows public release needs its own Authenticode identity. Credentials and CI injection are not yet configured. |

## References and evidence boundaries

- [Node installation](node-installation.md) and [release runbook](HEADLESS-RELEASE.md): current public entry points and signing procedure.
- [Homebrew services](https://docs.brew.sh/Formula-Cookbook#service-files), [systemd user lingering](https://www.freedesktop.org/software/systemd/man/latest/loginctl.html#enable-linger%20USER%E2%80%A6), and [Syncthing startup patterns](https://docs.syncthing.net/users/autostart.html): background-manager behavior.
- [Windows Job Objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects) and [Windows security descriptors](https://learn.microsoft.com/en-us/windows/win32/secauthz/security-descriptors): native ownership and lifecycle mechanisms; these references are not Pharos implementation proof.
- [Windows file naming](https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file): reserved device names, extensions and superscript digits still affect state paths.
- Project-private raw acceptance: `internal/evidence/node-installer-20261203/`; native compilation/update behavior: `internal/evidence/client-distribution-20261203/` and CI artifacts. Preserve exact candidate/platform boundaries when updating this file.
