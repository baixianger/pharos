---
summary: Upgrade a PostgreSQL business v8 database offline to add Channel message roots for child Threads.
---

# Business v9 migration

The upgrade and operator CLI have passed isolated PostgreSQL 18 checks, including drift refusal, row preservation and a post-upgrade catalog comparison. The operator backup restoration procedure remains to be verified before production use.

Stop every old Server writer on every host and take and verify an independent PostgreSQL backup and restore before migration. The local maintenance lease protects only processes using the same data root; it does not stop remote writers. Keep the backup until the migrated database has passed validation.

Run `pharos-server-host migrate-pg-business-v9 DATA_ROOT PRIVATE_CONFIG_FILE --old-writers-stopped`. The absolute private config file must be owned by the operator, mode 0600, and contain a compact JSON object with `app_url` and `migration_url`; obtain credentials through the credential registry, not command arguments. The command checks the identity binding, exact v8 catalog and manifest, locks business tables, adds the nullable root relationship, changes the version, checks the v9 catalog, and commits atomically. Existing Threads retain a null root.

An unknown commit outcome requires inspecting the exact catalog and manifest version before retrying. Do not start either old or new writers until the result is resolved. Restore from the verified backup through the PostgreSQL operator's recovery procedure if validation fails; do not overwrite the only backup or guess a root from matching identifiers. A successful schema upgrade alone does not prove provider execution or cross-machine operation.
