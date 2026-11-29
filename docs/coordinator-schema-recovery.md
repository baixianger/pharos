---
summary: Coordinator v2 requires an explicit offline, backed-up migration to v3; the command exists but release and real-data recovery remain unverified.
---

# Coordinator schema recovery

Coordinator v3 adds the private conversation source and visible-message tables to the existing tenant SQLite database. Opening an intact v2 Coordinator with v3 code returns `UnsupportedDatabase`; the worker reports `coordinator unavailable` and the HTTP surface reports unavailable. `init-coordinator` only initializes a tenant with no `sa_` objects. It is not a migration or recovery command and cannot be used to replace an existing Coordinator.

The tenant database also contains other tenant data. Replacing the whole database from an old backup can discard later Channel, task, or other writes. Do not delete tables, recreate the tenant, or restore a backup over a live database as a workaround.

## Migration boundary

The worker-enabled host provides an explicit operator command:

```text
pharos-server-host migrate-coordinator DATA_ROOT TENANT_ID NEW_BACKUP_FILE --old-binaries-stopped
```

The command and shared host lease are implemented. Synthetic tests have checked exact-schema rejection, backup preservation, v3 reopening, shared/exclusive lease conflicts, a subprocess stopping before transaction commit, fixture backup restoration, and committed WAL data in both snapshot and upgraded database. Full host composition and real-data recovery remain unverified; this is not authorization to migrate a real tenant. The flag records an operator assertion; it does not detect an older process. Stop and verify all older servers and workers using the service manager before any authorized migration. The operator procedure is:

1. Establish exclusive tenant maintenance access and prove all server/worker processes that can access the database are stopped. A lifecycle lease shared by every supported server/worker and taken exclusively by migration is required; a SQLite write transaction alone does not stop an old process from writing later. Existing binaries that do not participate in that lease require separate operator verification that they are stopped. Refuse migration when exclusivity cannot be established.
2. Resolve the tenant through the catalog and validate its identity and database marker. Reject symlinks, unsafe paths, unexpected sidecars, and unsupported, damaged, or partially migrated schemas. Compare all `sa_` tables, indexes and triggers with an immutable, exact v2 schema definition, and require the single v2 marker. Never infer v2 from the marker alone.
3. Create a new private backup at an operator-specified, previously nonexistent absolute path. Use a SQLite-consistent snapshot that includes committed WAL contents, sync the file and parent directory, and verify backup integrity and the exact v2 schema. This snapshot covers the **entire tenant database**, not only Coordinator tables. Hold the maintenance lease throughout. Before modifying the original, verify that it still matches the snapshot; reject concurrent changes.
4. In one SQLite transaction recheck identity, exact v2 schema, and consistency, create only the v3 private-source and private-message tables, and update the single version marker to 3. Preserve every preexisting row, identifier, status, operation receipt, delivery and model history. Roll back the transaction on any error.
5. The implementation compares the source and snapshot before the transaction, checks integrity within it, and reopens through the normal strict v3 Coordinator path after committing. On failure, stop and retain both the original and backup for inspection; do not automatically overwrite the original. Independent verification of post-commit data and durable state is still required before release.
6. Exercise rollback on a separate fixture copy: with exclusive access, restore the snapshot, verify exact v2 schema and data, and verify that the v2 reader opens it. A real rollback must explicitly account for **all** writes since the snapshot; a whole-tenant restore is unsafe if any later data must be preserved.

The backup path must be absolute and previously nonexistent. Automatic upgrades during `serve`, normal reads, or worker startup are not part of this design.

## Required verification

Fixture tests must cover successful migration and v3 reopen, preservation of every existing table and receipt, backup reopen and rollback, unknown or modified schemas, interrupted transactions, existing backup path, failed integrity checks, WAL-backed writes, and a competing process or lease holder. They must prove that rejection leaves the original untouched and that supported lease-aware processes cannot access the store across the maintenance boundary. Older binaries do not honor the lease and must be stopped and checked independently. Existing direct conversations are v3 data; migration from v2 must not invent them.

`NodeStore::migrate_v1` has examples of private backup creation, `VACUUM INTO`, schema comparison, and transaction revalidation. Its current lease behavior is not evidence that the tenant Coordinator maintenance requirement is met. Node credentials have their own independent schema and migration; this document does not alter or authorize that migration.
