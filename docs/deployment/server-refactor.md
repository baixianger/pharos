---
summary: The public Server foundation is deployed; collaboration and configured SuperAgent workflows have bounded local acceptance and still require current release and external-environment validation.
---

# Server refactor deployment

The accepted daemon entry remains the combined `pharos serve` configuration. A client-only CLI can connect to an existing daemon; it cannot host one. The separate `pharos-server-host` identity and Project foundation is deployed on the operator's Linux host at `https://pharos.constpi.com`; this does not release the complete three-role architecture or tenant collaboration product. The Node role entry and v2 shutdown ownership have passed bounded source/fixture verification; independent Node production process and transport acceptance remain open. See [runtime responsibilities](../architecture/runtime-layout.md) for the intended boundaries.

| Target | Intended operation | What blocks deployment |
| --- | --- | --- |
| Node-only | Host Sessions and providers without central collaboration | A real Node runtime must use independent Node storage and start without creating or opening a collaboration database. Preserve pairing, identity and Session control. |
| Self-hosted | Run a Server under the operator's control with one or more Nodes, potentially on one host | The identity/tenant Project foundation has native Linux, actual operator public HTTPS and graceful restart acceptance. Complete collaboration and Node runtime remain separate gates. Existing stores are not automatically migrated. Server runs without provider credentials or discovery. |
| Hosted | Run a multi-tenant Server with independently authorized Nodes | The self-hosted gates plus tenant isolation, operational controls and recovery must be proven in the hosted environment. A tenant directory alone is not HTTP authentication. |

The NodeStore library supports offline extraction from a legacy snapshot and a new control-only constructor uses it; the accepted combined daemon still uses the legacy composition. Offline signed pairing passed, but authenticated network control has not passed in this environment. The catalog alone is not an HTTP tenant boundary; the separate Server identity bridge authenticates principals and resolves live organization membership for implemented tenant/Project and Node-registration routes. The optional Rig SuperAgent and configured Host workflows have local synthetic acceptance for authorization, automatic intake, task execution, human review and source return. These are implemented local capabilities, not evidence that the current source is deployed or that a real model/provider completed the workflow. Current-image, real-model, physical multi-host and external webhook acceptance remain separate release gates. A client-only build is a client, not a Node-only runtime.

## Separate Server entry

`pharos-server-host` assembles the lightweight `pharos-server-http` adapters without the combined daemon's providers or mesh. For proxied deployments, `PHAROS_PUBLIC_ORIGIN` is one exact HTTPS origin shared by authentication, device verification and write checks; the default is `https://pharos.constpi.com`. `serve` binds only a loopback address and opens an already initialized private root. It neither creates accounts nor migrates existing databases. `bootstrap` accepts a nonexistent root, initializes versioned stores, creates the first owner and organization through the native identity API, provisions the tenant and revokes the bootstrap session without opening a listener. Incomplete roots fail closed and cannot be adopted by retrying with an email.

Public signup is disabled. Native device authorization signs the CLI in as a full user session; it does not itself enroll a machine. Separate Node enrollment requires a signed challenge and returns a distinct revocable machine credential. Registration does not upload Session history or grant execution. The versioned identity schema is now v2; existing v1 roots are rejected rather than automatically upgraded.

For a single machine, use `bootstrap-local` and `serve-local` with `PHAROS_PUBLIC_ORIGIN` set to an exact HTTP loopback origin and explicit port, for example `http://127.0.0.1:49391`. Allowed hosts are `localhost`, `127.0.0.1`, and `[::1]`; the listen address must match the configured host and port. Use private owner-only files for the auth secret and bootstrap password. The browser and Server use that same origin; Host and write Origin checks remain exact. `serve` and `bootstrap` retain the HTTPS origin requirement for proxied deployments. The local mode does not expose the Server on a LAN. See [the local origin decision](../adr/0004-local-loopback-server.md).

`/health` reports process liveness. `/ready` rechecks persistent stores and the persisted tenant mapping and Project store availability. Unknown `/api` paths return an API 404 rather than SPA HTML. Exact public Host validation and SIGTERM/SIGINT shutdown are implemented. Local synthetic HTTP tests cover these boundaries and device-to-Node registration with live membership revocation; they do not prove the public TLS proxy or target Linux runtime.

Build and operator commands, private-file requirements and persistent/release directory separation are in the [deployment package](../../Deploy/pharos-server/README.md). For the standard CI image build, GHCR digest deployment, offline store initialization/migration, and rollback workflow, follow the [Deploy Ops Standard](deploy-ops.md). Its working-tree bundle is deliberately independent of Git HEAD so uncommitted implementation is included. Native amd64 construction and final source/image acceptance must precede production use. No supported migration or complete tenant Session/Channel/SuperAgent service is implied by this entry.

For Bookworm, the locked identity dependency selects pre-generated ICU bindings through the compile-time `RUST_ICU_MAJOR_VERSION_NUMBER`; the build sets it to72 and checks the installed ICU major. Runtime ICU libraries must match. An isolated target-native probe has exercised ICU72 version reporting, character conversion and collation, but that does not establish a working Server image or identity runtime.

The operator diagnostic [verify_linux_server_image.py](../../Scripts/verify_linux_server_image.py) accepts only an immutable image ID, a new private diagnostic root outside `/srv` and an unused loopback port. It creates explicit synthetic bootstrap data and checks authenticated HTTP behavior plus Project persistence across restart. The native Linux/amd64 image has passed this diagnostic, including Host/Origin refusals, SPA/API separation, logout revocation and restart persistence. It never initializes the formal service's persistent root or uses its credentials. Separately, the real deployment has passed public TLS, intended operator/personal tenant authentication, Secure/HttpOnly/Lax cookies, exact-Origin refusals, logout revocation and graceful restart persistence. No synthetic account or Project was seeded into the production root.

The initial operator is `baixianger@gmail.com`; the default organization is `personal`. The central credential record `pharos-production-bootstrap-operator-password` holds the account password. Its temporary bootstrap file is removed from the server after successful initialization; the central record remains. The independent runtime auth secret is `pharos-production-server-auth-secret`. Credential values must be injected through the central registry, never placed in commands, reports or source files. Organization rename remains a product requirement; this deployment does not establish a management UI for it.

On the registered `nearto-staging` host, persistent data is `/srv/pharos/data` (the initialized root is its `data` child), secrets are `/srv/pharos/secrets`, and Caddy state is `/srv/pharos/caddy`. Release files are frozen at `/opt/pharos/releases/candidate-20261123-517f8b5aa53d`; non-secret image overrides live separately at `/opt/pharos/operations/production`. The current Server image is `sha256:98b05fffbbf9ba6ef6f63fe95588929e6a1ca765e43fa4eba4ae83b22007ce2e`; its Web-only release is `/opt/pharos/releases/web-overlay-20261123-3356e06c3b7f` and its backend binary is unchanged from the foundation image; Caddy is `sha256:c3d7ee5d2b11f9dc54f947f68a734c84e9c9666c92c88a7f30b9cba5da182adb`. `/opt/pharos/operations/production/current-release.json` records the current image, startup command and rollback command. Use the frozen Compose file and all three operations overrides for future startup; do not rebuild implicitly:

```sh
sudo -n docker compose --env-file /dev/null \
  -f /opt/pharos/releases/candidate-20261123-517f8b5aa53d/Deploy/pharos-server/compose.yaml \
  -f /opt/pharos/operations/production/compose.image-locked.yaml \
  -f /opt/pharos/operations/production/compose.all-images-locked.yaml \
  -f /opt/pharos/operations/production/compose.web-20261123-98b05fff.yaml \
  up -d --no-build --pull never
```

After any intentional restart, inspect the actual container image IDs and `/ready`, then exercise login and logout. Native CLI device login has passed through the public browser approval page, survived the formal Server's graceful restart with the same principal and tenant, and revoked the saved old bearer on logout. The formally installed client-only CLI has additionally passed public device authorization with API approval, real local identity enrollment and status, machine-credential revocation, and user logout. Both retained old credentials returned 401 after revocation/logout; test registration and credentials were removed, and local identity metadata was unchanged. This establishes the public enrollment lifecycle, not an independently running Node or remote Session control. Full tenant Session/Channel/SuperAgent functionality remains unavailable; the production Web profile now exposes the real account, organization and Project workspace; Session, Channel and SuperAgent modules remain disabled. Browser pixel acceptance remains open.

Legacy `LifecycleStore` initialization applies `PHASE0_DDL`, which creates `rooms` and `messages`, and its lifecycle migration creates `thread_kanban_cards`. The separate Node constructors now use dedicated lifecycle/goals schema; retained real SQLite fixtures have no collaboration tables. The NodeState/NodeRuntime/router fixture and combined regressions passed with a deterministic provider adapter. That library evidence does not establish the independent product process, host lease, network authentication, real provider, migration or deployment. Avoiding the replica database alone is insufficient; inspect every initialized database for the selected role.

## Shared operator SSH identity

The operator's own machines share the central credential `ssh-pharos-production-server` for Server deployment. It is an Ed25519 private file registered as personal / project `pharos` / production / deployment. Its target is `159.69.195.5`, Hetzner server `172406788`, hostname `nearto-staging`, user `baixianger`; the standard SSH alias is `pharos-server`. Do not generate another deployment key per Mac. This key is not a Pharos Node identity and must not be distributed through tenant membership or invitations.

The public attachment is `attachments/ssh-pharos-production-server.pub` under the central registry. Its public fingerprint is `SHA256:HE61WtHmR+GWg7IDZ7yQ6NGEZI2PUoKGQU/nMJ52FhE`. As of 2026-11-23, generation, central registration and the Mac Pro's private local copy are verified. The correct Hetzner project also contains the public key as `pharos-production-server`, cloud key ID `132982211`, with matching public-key readback. **`server_installed=true`**: the deployment public key was appended through the owner-authorized console session, and a fresh strict SSH connection succeeded. The Server host public key was read through that console and centrally registered at `attachments/ssh-pharos-production-server-known_hosts`; materialize this verified pin with the private working copy. The root console was logged out after verification. A client key alone does not establish trust in the Server's host key.

Hetzner registers selected keys into the OS at Server creation; adding a project SSH key later does not install it on a running Server. Existing Servers require an authenticated OS session to append the public key. A requested VNC console session does not bypass the OS login. See the [Hetzner Server FAQ](https://docs.hetzner.com/cloud/servers/faq/) and [console login instructions](https://docs.hetzner.com/cloud/servers/getting-started/vnc-console/).

On each operator machine, use its canonical credential registry helper to materialize a private working copy and obtain its actual path:

```sh
python3 ~/brainstorm/skills/credential-registry/scripts/credential_registry.py \
  --root ~/brainstorm/.credentials local pull ssh-pharos-production-server \
  --project-dir /absolute/path/to/pharos --file-var PHAROS_SERVER_SSH_KEY_FILE
python3 ~/brainstorm/skills/credential-registry/scripts/credential_registry.py \
  --root ~/brainstorm/.credentials local path ssh-pharos-production-server \
  --project-dir /absolute/path/to/pharos
```

The helper records provenance in the ignored `.credentials.local/mapping.json`; the local object path is generation-specific, so do not copy another machine's path. Keep private copies at mode `0600` and their containing directory private. Never put private bytes in Git, chat, command arguments or reports. Central credential sync and local materialization distribute this identity only to the operator's own machines.

After independently verifying the Server host key and installing the public key through an already authorized connection, configure the alias using the actual local key path and a pinned known-hosts file:

```sshconfig
Host pharos-server
    HostName 159.69.195.5
    User baixianger
    IdentityFile /absolute/local/credential/path
    IdentitiesOnly yes
    UserKnownHostsFile /absolute/path/to/verified/pharos-known-hosts
    StrictHostKeyChecking yes
```

The known-hosts file must contain the independently verified Server public host key; an unauthenticated `ssh-keyscan` result alone is insufficient. Installation appends the deployment public key without replacing existing authorized keys. Verify a new connection with this identity before switching deployment tools; retain existing access. Update the central metadata with the verified Server pin and installation result after that check.

## Current commands

From the repository root, build the existing combined CLI and inspect its actual options:

```sh
cargo build --locked --release --manifest-path rust/Cargo.toml -p pharos-cli
rust/target/release/pharos --help
rust/target/release/pharos serve --help
```

The existing combined daemon runs in the foreground. The documented launch command and client connection instructions are in [CLI and daemon](../cli-daemon.md). There is one host-wide daemon lease, even across different data directories and ports. Do not start a second daemon or modify its lock to run these checks. Non-loopback listeners require an owner token; obtain the private token file through the credential registry. Do not place token values in arguments.

For the implemented Node role, configuration validation requires `--role node`, `--node-data-dir PATH` and `--owner-token-file PATH`; combined `--data-dir` is rejected. The owner token must be a private regular file, and the Node root must be private and valid for Node use. Control is enabled by default; `--disable-control` explicitly selects local-only operation. These configuration and fixture checks do not establish deployment or transport acceptance.

## Gates before a role deployment

- Provision separately controlled, private persistent roots for Node identity/state and Server catalog/tenant data. Verify ownership and permissions; no Node deployment may implicitly initialize collaboration storage, and a Server must not read personal provider credentials.
- Bootstrap tenants explicitly, bind requests to an authenticated principal and tenant, and test cross-tenant denial. The standalone host's first-owner bootstrap is an operator action; the catalog library by itself does not confer authorization or provide a general tenant provisioning endpoint.
- Before any migration, establish a consistent backup of the existing combined state, identity and relevant SQLite data, test restoration, and retain the old binary and a rollback path. No supported migration CLI or live cutover protocol exists yet; offline snapshot extraction does not stop a writer or transfer authority.
- Define a single-writer fence and cutover/rollback procedure, verify exact identities, pairing and pending operations, then independently test restart and recovery. Obtain operator authorization before changing live data or services.
- Verify each actual release artifact and process for its role: opened files, data roots, provider independence, authenticated transport, permissions and failure behavior. Test real hosts and clients separately; CI fixtures do not establish deployment or cross-host acceptance.

## Current regression coverage

The `rust-contracts` CI matrix is configured to exercise the catalog, independent Node libraries and authority marker loss, Node Session composition, real-router Kanban samples and independently installed schema validators on Linux and macOS. Kanban checks cover both generated authentication profiles, serialized DTOs and captured error responses with drift controls; four operations are complete, while 137 of 142 operations remain partial. Schema validation does not express every raw HTTP wire constraint. The matrix also checks the default tenant and client-only normal dependency closures, builds the optional SuperAgent feature and runs its deterministic fixtures. The closure check has negative controls; it checks the named forbidden dependencies, not every possible future provider. The offline Node control fixtures do not establish authenticated network transport: the Iroh network test has encountered a netmon/AF_ROUTE permission error locally and remains a separate acceptance gate.

The matrix has not yet run on Linux or macOS runners. These fixtures are not evidence of a deployed Server, Node process, provider completion or cross-host acceptance. CI uses stable Rust; the workspace declares Rust 1.95 but that minimum has not been verified by these gates. API schema coverage remains partial; see [API contracts](../architecture/api-contracts.md).

Published macOS client 2.0.9 uses Node lifecycle **v5**, adding immutable native-source bindings and one-submit queue receipts. Version 2.0.8 uses v4. Stop all Node processes, including old binaries that do not hold the lifecycle lease, and independently verify they have stopped. With the new binary, run `pharos node-store migrate-lifecycle --db ABSOLUTE --backup NEW_ABSOLUTE --confirm-stopped` for v1, `migrate-lifecycle-v2` for v2, `migrate-lifecycle-v3` for v3, or `migrate-lifecycle-v4` for v4, with the same arguments. Each migrates directly to v5, retains a private source-version backup, verifies schema and retained data, and takes the lifecycle lease exclusively. Direct daemon startup does not migrate the database; the managed service helper prepares v4 stores before launching the daemon. Existing sessions receive no proof of being unsubmitted and cannot be freshly started without a real native ID.

The new updater invokes `node-store prepare-upgrade --db ABSOLUTE --backup NEW_ABSOLUTE --confirm-stopped` only after a verified managed service stops. Its JSON report distinguishes `current` v5 from `migrated` v4; an absent store is not valid for a previously running service. Any interrupted or failed migration may already have committed: keep the service stopped and preserve the backup until binary/database compatibility is established. An old binary rejects v5; rollback requires a stopped Node and the matching old database backup, with SQLite sidecars handled safely. Never overwrite new writes silently. Real 2.0.8 to 2.0.9 Shell and Homebrew service upgrades verified v4 data, retained backup, v5 migration, identity and heartbeat; an initially stopped Node remained stopped. The new service helper also prepares the store before daemon startup, covering the installed 2.0.8 updater and direct package-manager replacement; failures leave the daemon unstarted. An initially stopped installation updates without opening an unverified data directory and remains stopped; preparation occurs when its service next starts. The installed 2.0.8 lifecycle lease was checked with a real isolated old Node and refused concurrent migration. These checks do not establish Windows or Linux public-package acceptance.
