---
summary: Deploy pinned linux/amd64 images with verified source and offline business-store migrations; prefer CI, with an owner-authorized Linux-container lane for the current test server.
---

# Pharos Server Deploy Ops Standard

This runbook defines the standard build, verification, distribution, migration, cutover, and rollback workflow for `pharos-server-host` (`ghcr.io/baixianger/pharos-server`).

## Rule 1 — Prefer native Linux CI builds

Never compile Linux release images on small test/production servers (constrained 2-vCPU boxes) or copy a macOS executable into a Linux image (macOS links ICU 79 while the Debian Bookworm runtime requires ICU 72 via `RUST_ICU_MAJOR_VERSION_NUMBER=72` and `libicu72`).

The normal release path is [server-image.yml](../../.github/workflows/server-image.yml) on GitHub Actions `ubuntu-latest`:

- Runs natively on `linux/amd64` with 4 vCPUs (`CARGO_BUILD_JOBS=4`) and BuildKit GitHub Actions layer cache (`type=gha`).
- Packages the working-tree source closure via [package_source.py](../../Deploy/pharos-server/package_source.py) before building, preserving the same secret-checked file allowlist and `SOURCE-MANIFEST.json` verification as manual releases.
- Local builds of [Dockerfile](../../Deploy/pharos-server/Dockerfile) retain `ARG CARGO_BUILD_JOBS=1` as a safe default for constrained hosts.

For the current owner-authorized test deployment, building with Linux Rust inside a `linux/amd64` Docker container on the Mac and transferring a verified image archive is also allowed. This is a test-ready lane, not a production-readiness claim. Verify archive/image/ELF hashes, architecture, runtime libraries and the actual running executable; preserve the active worker mounts and an image-only rollback.

Feed the reviewed source archive into this lane and verify its SHA256 and every manifest entry **inside the compilation stage** before compiling. Frozen local directory contexts have retained same-size baseline files in this environment despite a matching host-side manifest. Compare the compiled Linux API export and the public `/openapi.json` with the intended snapshot; a Cargo exit code alone is insufficient. Preserve the source archive, manifest, build recipe and verification results with the deployment record.

API 0.5.0 requires Node stream v2. Upgrade and restart the Node before the Server; the Server rejects older Hello frames before registration or dispatch. A temporary Super Agent grant is separate authority: if it has expired, preserve its journal and remove it from the ordinary Node connection command, or explicitly provision a fresh scoped grant through the normal owner flow. Do not silently extend the old grant.

## Rule 2 — Pre-push verification gate

No image may be pushed to GHCR until [verify_linux_server_image.py](../../Scripts/verify_linux_server_image.py) passes on the built `linux/amd64` candidate image.

The CI workflow enforces this order:

1. Build `pharos-server:ci-candidate` (`load: true`, `push: false`) and confirm `linux/amd64` and runtime user `10001:10001`.
2. Run `Scripts/verify_linux_server_image.py` against the loaded `sha256:...` image ID in a clean diagnostic root outside `/srv` (covering `bootstrap`, `/health`, `/ready`, Host/Origin rejection, SPA vs API 404 separation, signup denial, sign-in/session cookie flags, Project persistence across graceful stop/restart, and logout revocation).
3. Push to `ghcr.io/baixianger/pharos-server` only after step 2 succeeds, emitting the immutable `@sha256:<digest>` reference in `$GITHUB_STEP_SUMMARY`.

## Rule 3 — Pull only by immutable `@sha256:` digest

On any test or production host, pull and deploy **only** the pinned digest emitted by the workflow summary—never mutable `:latest` tags.

### GHCR pull authentication

Provision a fine-grained GitHub PAT scoped strictly to `read:packages` in the central credential registry (`credential-registry` skill). Never hardcode tokens in Compose files, shell history, scripts, or command arguments. Log in non-interactively via stdin before pulling:

```sh
# Read the read:packages PAT from credential-registry into stdin without echoing it:
docker login ghcr.io -u <github-user> --password-stdin
```

### Pull and inspect

```sh
IMAGE_REF="ghcr.io/baixianger/pharos-server@sha256:<digest>"

sudo -n docker pull "$IMAGE_REF"
sudo -n docker image inspect --format '{{.Id}} {{.Os}}/{{.Architecture}} {{.Config.User}}' "$IMAGE_REF"
# Expected: sha256:... linux/amd64 10001:10001
```

When validating a new image on a staging host before cutover, optionally run the server-side synthetic diagnostic against a fresh directory outside `/srv` and an unused loopback port:

```sh
IMAGE_ID="$(sudo -n docker image inspect --format '{{.Id}}' "$IMAGE_REF")"
python3 Scripts/verify_linux_server_image.py \
  --image-id "$IMAGE_ID" \
  --diagnostic-root "/tmp/pharos-diag-$(date +%Y%m%d-%H%M%S)" \
  --port 18799
```

## Rule 4 — Offline store initialization and migrations

`pharos-server-host serve` opens already initialized business stores and never bootstraps or migrates their schemas at startup. The private auxiliary owner-operation journal can create its empty database under the held Host lease; existing incompatible or damaged journals are rejected, not repaired. Follow [offline-store-upgrade.md](../operations/offline-store-upgrade.md) whenever a release adds business stores or bumps a schema version:

1. **Stop all writers**: Stop the `server` container (`docker compose ... stop server`) and independently verify via `docker ps` / process list that no `pharos-server-host` or worker processes remain running against `/srv/pharos/data`.
2. **Back up persistent state**: Create a private backup of `/srv/pharos/data` (including SQLite `-wal` and `-shm` files) before running any mutation command.
3. **Run only required offline commands** via one-off `--rm --no-deps` containers using the pinned new image (`$IMAGE_REF`) with `/srv/pharos/data:/var/lib/pharos` mounted (initialized Server root is `/var/lib/pharos/data`):

```sh
# Node store migration (when upgrading legacy v1 node registry; revokes legacy Node credentials):
sudo -n docker run --rm --user 10001:10001 \
  -v /srv/pharos/data:/var/lib/pharos \
  -v /srv/pharos/backups:/var/lib/pharos-backups \
  "$IMAGE_REF" \
  migrate-node-store /var/lib/pharos/data /var/lib/pharos-backups/node-store-v1-backup.sqlite --old-binaries-stopped

# Missing store initializers (run only what is missing for the target tenant/root):
sudo -n docker run --rm --user 10001:10001 -v /srv/pharos/data:/var/lib/pharos "$IMAGE_REF" \
  init-directory /var/lib/pharos/data <TENANT_ID> --old-binaries-stopped

sudo -n docker run --rm --user 10001:10001 -v /srv/pharos/data:/var/lib/pharos "$IMAGE_REF" \
  init-collaboration /var/lib/pharos/data <TENANT_ID>

sudo -n docker run --rm --user 10001:10001 -v /srv/pharos/data:/var/lib/pharos "$IMAGE_REF" \
  init-invitations /var/lib/pharos/data

sudo -n docker run --rm --user 10001:10001 -v /srv/pharos/data:/var/lib/pharos "$IMAGE_REF" \
  init-agent-registry /var/lib/pharos/data <TENANT_ID>
```

4. **Start the service** only after every required offline command exits `0` and store integrity is confirmed.

## Rule 5 — Cutover, verification, and rollback

Keep non-secret image pins and operational overrides under `/opt/pharos/operations/production/`, separate from frozen release bundles under `/opt/pharos/releases/<release-id>/` and persistent state under `/srv/pharos/`.

1. **Record release state before cutover**:
   - Update `/opt/pharos/operations/production/compose.image-locked.yaml` to pin `server.image` to `ghcr.io/baixianger/pharos-server@sha256:<digest>`.
   - Update `/opt/pharos/operations/production/current-release.json` with the new image digest, exact startup command, and exact rollback command pointing to the previous verified digest and backup path.
2. **Cut over without building or implicit pulling**:

```sh
sudo -n docker compose --env-file /dev/null \
  -f /opt/pharos/releases/<release-id>/Deploy/pharos-server/compose.yaml \
  -f /opt/pharos/operations/production/compose.image-locked.yaml \
  -f /opt/pharos/operations/production/compose.all-images-locked.yaml \
  up -d --no-build --pull never
```

   Include optional overrides (such as `compose.worker.yaml`) only when explicitly enabled.
3. **Verify post-cutover**:
   - Confirm the live `server` container runs the exact pinned image ID (`docker inspect`).
   - Confirm `/health` and `/ready` both return HTTP `200` with `Host: pharos.constpi.com` locally and over public HTTPS (`https://pharos.constpi.com`).
   - Exercise real owner sign-in, an authenticated tenant/project read, and logout revocation.
4. **Rollback**:
   - Stop `server` and independently verify all writers stopped.
   - If Rule 4 migrations altered store schemas, restore the coherent pre-cutover backup per [offline-store-upgrade.md](../operations/offline-store-upgrade.md).
   - Restore the previous pinned digest in `/opt/pharos/operations/production/compose.image-locked.yaml` (using the exact rollback command recorded in `current-release.json`) and run `docker compose ... up -d --no-build --pull never`.
   - Re-verify `/health`, `/ready`, and owner sign-in.
