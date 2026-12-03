---
summary: Package reproducible Server and Web sources, keep runtime credentials outside images, and use the deployment runbook for verification, cutover and rollback.
---

# Pharos Server deployment package

For the release workflow and acceptance requirements, follow [Deploy Ops](../../docs/deployment/deploy-ops.md). Scope: `https://pharos.constpi.com` → Caddy on host ports 80/443 → Server at `127.0.0.1:18791`. Both containers use Linux host networking; do not configure published `ports`. Caddy forwards the incoming Host and Origin to the HTTP upstream. The Server only accepts its configured public HTTPS origin. `/health` is liveness, `/ready` checks stores; both must be requested with the production Host. Caddy's data/config mounts retain its certificates. DNS must point the domain directly to the intended origin and ports 80/443 must be available.

## Freeze and package

After all authors freeze the working tree, review the included files and scan the intended source for embedded credentials without printing secret values. From the repository root:

```sh
python3 Deploy/pharos-server/package_source.py /absolute/new/path/pharos-source.tar.gz
```

The script collects Rust workspace Cargo manifests, lock and crate `src` (`.rs`, `.sql`), build scripts, the Web and isolated Session build inputs, the pinned DSH vendor snapshot, and the container configs. It includes only explicitly reviewed example/test target source files required for Cargo manifest parsing, listed in `SOURCE-MANIFEST.json` as `source_only_cargo_targets`; they are not compiled or run by the selected host build. It excludes all other tests and fixture directories, `.git`, `target`, `internal`, `node_modules`, generated dist and credential-like paths; unknown source file types and symlinks fail closed. `SOURCE-MANIFEST.json` in the archive records each file's SHA-256. Collection checks multiple snapshots and verifies archive contents, but does not lock concurrent writers or prove source text has no secrets. Inspect the resulting manifest, verify the printed archive digest, and run a clean native amd64 build; do not use `git archive` as a replacement for the WIP snapshot.

Extract only a verified bundle to a new immutable `/opt/pharos/releases/<release-id>` directory. Compose build context is the extracted root; Docker uses the Dockerfile-specific `Dockerfile.dockerignore` there. Do not run `docker compose build` against the live or dirty working tree; build only from the verified extracted bundle. Releases contain source and Compose configuration; persistent data, credentials, and certificates remain separately under `/srv/pharos` and are not placed in the release. The Dockerfile builds the isolated Session entry from the pinned, checked vendor files, then builds the Web app with `npm ci` and `VITE_PHAROS_PROFILE=production`. It builds the standalone host using `cargo build --locked --release -p pharos-server-host --features worker -j 1`. This compiles worker capability; it does not enable or configure the worker. The Server build stage sets `RUST_ICU_MAJOR_VERSION_NUMBER=72` for its existing ICU 72 bindings; this is build-stage configuration and does not enter the runtime image. Its base image tags, Debian ICU 72 runtime dependency, available disk, toolchain and package supply must be verified on the target; each release must pass the native Linux amd64 image diagnostic before distribution. It does not run the synthetic loopback fixture or create accounts during image build.

## Initial provisioning and runtime

The Server runs as UID/GID 10001. Before first use, an operator must arrange `/srv/pharos/data` as an empty, mode-0700 writable parent owned by 10001:10001 and `/srv/pharos/secrets/auth-secret` as an owned regular file with mode 0600, no symlink, at least 32 bytes. Provision password separately as an owned mode-0600 regular file; never place either secret in the source bundle, image, environment, command arguments, or logs. `/srv/pharos/data/data` must not exist before bootstrap. Keep Caddy's `/srv/pharos/caddy/data` and `/srv/pharos/caddy/config` persistent and writable by its container user. Confirm all ownership, mount paths, ports and available space on the actual target before proceeding.

From `Deploy/pharos-server` in the extracted release, after preparing the private files, use a one-off container with the password file mounted read-only at `/run/pharos/password`:

```sh
docker compose run --rm --no-deps --volume /srv/pharos/secrets/bootstrap-password:/run/pharos/password:ro server bootstrap /var/lib/pharos/data /run/pharos/secret /run/pharos/password EMAIL NAME ORG_NAME ORG_SLUG
```

Replace the non-secret identity placeholders with the intended owner and organization. Bootstrap only accepts a new root and does not start a listener. The password file must be removed from the server according to the operator's credential policy after bootstrap; the auth secret and data root must be retained. Normal `serve` opens an initialized root only; it does not bootstrap or migrate it. Compose defaults to the confirmed arguments and sends SIGTERM with a 30-second grace period.

## Optional worker

The base `compose.yaml` supplies no worker configuration; startup reports `worker disabled: configuration missing`, and no worker is scheduled. To opt in, provision an operator-owned worker JSON file outside the source and image. It must be a regular, non-symlink file at an absolute path, owned by UID 10001, mode 0600, and at most 1 MiB. Set the non-secret host path `PHAROS_WORKER_CONFIG_FILE` to that file through the deployment environment, then explicitly select the override:

```sh
docker compose -f compose.yaml -f compose.worker.yaml up -d
```

The override mounts the file read-only at `/run/pharos/worker.json` and passes that path as the optional final `serve` argument. It refuses to create a missing host source. Invoking the base Compose file alone never references this path. Do not put credential values in the JSON, source bundle, image, command arguments, or logs.

Worker JSON uses `version: 1`, `enabled`, `pollSeconds`, `bindings`, and optional `subscriptions`. Binding `instructions` must be nonempty and at most 8192 UTF-8 bytes; LF, CR and TAB are allowed, while other control characters are rejected. Identifiers and secret-reference names retain their stricter control-character checks. Each binding names its tenant, channel, principal, membership instance and Agent; model and budget settings; and `agentSecret` and `modelSecret` references. Secret references use either `{"kind":"environment","name":"UPPER_CASE_NAME"}` or `{"kind":"file","path":"/absolute/private/path"}`. Subscription webhook credentials use the same reference shape. Supply environment values through the deployment's credential-registry workflow, or explicitly bind private credential files to the referenced container paths using an operator-managed override. File references must be regular non-symlink files, owned by UID 10001, mode 0600, at most 8192 bytes; never copy them into the image. The worker config itself is read under the same ownership and permission rules. The host supports `modelRef` `opencode-go`; use registered, authorized bindings and existing initialized stores.

With `enabled: false`, startup reports `worker disabled by configuration`. With `enabled: true`, startup reports `worker enabled; validating configuration`; the host resolves references and checks live authority and stores before starting polling. A missing/invalid file, reference, binding or preflight causes startup failure; inspect the non-secret error and correct the deployment input. The validation message alone and `/health` or `/ready` alone do not establish worker readiness or a successful model turn. Verify the worker's authorized status and a separately scoped end-to-end event before calling it operational.

Before declaring release, retain target-native x86_64 evidence for CPU architecture, `rustc --version`, ICU version (`pkg-config` or `icu-config`), and binary `ldd` output. A Mac or emulated build does not establish the target Debian Bookworm toolchain or ICU ABI. Verify native x86_64 image build and actual ICU linkage, host-only Server listener, public TLS and unchanged Host/Origin, health/readiness with correct Host, owner sign-in and tenant/project reads, restart persistence, clean graceful stop, and absence of synthetic fixture users. A running UI, container exit status or successful build alone is not release acceptance.

Docker host networking and context behavior: [Docker Compose networking](https://docs.docker.com/compose/how-tos/networking/), [Docker build contexts](https://docs.docker.com/build/concepts/context/). Reverse proxy header behavior: [Caddy reverse_proxy](https://caddyserver.com/docs/caddyfile/directives/reverse_proxy).
