---
summary: Upgrade existing Server stores only with all writers stopped, a validated private backup, an exclusive maintenance lease, and a tested rollback plan.
---

# Offline Server store upgrades

These commands are operator actions. They never run on startup. Before upgrading, identify the exact Server data root, tenant, store versions, binary versions and affected Nodes. Take a consistent private backup of all related stores and configuration and rehearse restoration with the matching old binary on an isolated copy. Preserve any outstanding work and external-effect receipts.

Stop all Server processes and workers, including old binaries, on every machine that can write the data root. Verify process termination independently using the service manager and process list. The exclusive maintenance lease blocks cooperating current binaries only; it cannot detect or stop older binaries. Do not treat an acknowledgement flag as proof of termination.

For an existing tenant that lacks the directory component, after stopping all
Server binaries, initialize it explicitly with `pharos-server-host
init-directory DATA_ROOT TENANT_ID --old-binaries-stopped`. Unknown or damaged
directory schemas require investigation, not automatic repair.

For supported exact v1 stores, with absolute paths to new backup files in private directories:

```text
pharos-server-host migrate-projects DATA_ROOT TENANT_ID NEW_BACKUP_FILE --old-binaries-stopped
pharos-server-host migrate-node-store DATA_ROOT NEW_BACKUP_FILE --old-binaries-stopped
pharos-server-host migrate-collaboration-v3 DATA_ROOT TENANT_ID NEW_BACKUP_FILE --old-binaries-stopped
```

The commands acquire the root's exclusive maintenance lease and retain their private backup. Node registry migration revokes legacy Node credentials; enroll each Node again. Inspect errors and preserve both source and backup before retrying. A failed command can have committed before a final validation error; determine actual store version and integrity before choosing any recovery step.

After migration, validate store integrity and expected data, start the matching new binary, and verify tenant access and Node re-enrollment. Do not open unsupported or unrecognized versions by reinitializing them. Hosted chat migration accepts only its explicitly recognized prior schema variants; inventory unknown versions and stop rather than trying to initialize or overwrite them.

For rollback, stop and independently verify all writers again. Preserve the post-upgrade stores and relevant logs separately, then restore the previously validated coherent backup and matching old binary and configuration into an isolated location first. Check integrity and expected records before any production restoration. Restoring an old snapshot discards later writes and does not undo external side effects; reconcile those effects and obtain authorization before rollback. SQLite backups must include committed WAL data, rather than copying only the main file while writers are active.

For a v3 collaboration store, run `pharos-server-host migrate-collaboration-v4 DATA_ROOT TENANT_ID NEW_BACKUP_FILE --old-binaries-stopped` with a separate new backup. Run v3 first only for supported older schemas; the unversioned command refuses to choose a target.


## Native Human queue v1 to v2

Existing Native Human queues are upgraded explicitly, with the same stopped-writer and backup requirements:

```text
pharos-server-host migrate-native-human-v2 DATA_ROOT TENANT_ID NEW_BACKUP_FILE --old-binaries-stopped
```

The command takes the root's exclusive maintenance lease and validates the existing v1 schema before creating a private, non-overwriting backup. The v2 schema adds an explicit ephemeral-transit capability and transit mode. Existing grants retain that capability disabled; existing durable records remain durable. Enabling ephemeral transit requires a separate Node grant and explicit Host configuration. It does not follow from migration.

Fresh tenant provisioning and explicit initialization of a missing Native Human queue create v2 directly. Serving an existing tenant does not migrate its queue. A v1, unknown or damaged queue is not replaced or adopted as a fresh store. Before enabling Native Human for an existing tenant, perform the offline upgrade and validate retained grants, cards and outstanding transit records as well as the schema. A version number alone does not establish a successful restore. A Native Human enabled Host requires every ready tenant queue to be valid v2 at startup and holds the exclusive Native Human lease even when ephemeral transit is disabled. Two Native Human enabled Hosts cannot share that root; stop and drain the active Host before offline maintenance. A Host with Native Human disabled does not require the queue upgrade.

For an existing tenant with no Native Human queue, use the explicit initialization command after stopping and independently verifying all writers:

```text
pharos-server-host init-native-human DATA_ROOT TENANT_ID --old-binaries-stopped
```

Initialization also takes the exclusive maintenance lease. It is not a substitute for upgrading an existing v1 queue with `migrate-native-human-v2`.
