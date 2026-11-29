---
summary: Tenant projects use a versioned tenant SQLite registry; product main path is passive archival by Git remote (ADR-0003), while current APIs are still explicit create/attach with durable idempotency and separately authorized execution.
---

# Tenant projects

Product decision ([ADR-0003](../adr/0003-explicit-tenant-project-registry.md)): locations discovered on Nodes that share the same Git remote should passively join one Project; explicit create/attach is for missing and no-remote cases.

**2026-11-29 interim:** Node discovery + WSS mirror + Web grouping/Add-attach ship first. Server-side automatic registry writes from discovery remain deferred; the store and HTTP/CLI below stay explicit create/attach until that lands.

Each tenant owns its logical projects and host-qualified locations in its own SQLite database. A project has a server-generated stable ID and name. A location consists of a host ID and an absolute POSIX path. The same project may have several paths on one host and locations on different hosts. Within one tenant, a host and path belong to at most one project. Names do not identify or merge projects.

A successful registration stores explicitly submitted metadata. It does not establish that the host belongs to the tenant, that the path exists, or that a person or agent may operate there. Paths are checked lexically; the server does not access the filesystem, resolve symlinks or infer case equivalence. Access to the project registry requires the authenticated tenant authorization boundary. Execution requires its own independently checked Node authorization. Locations are shared tenant metadata and may disclose machine and directory names; only register them intentionally.

`TenantRuntime::projects()` opens the registry only for tenant schema version 2 and validates its expected tables and indexes. `ProjectStore::create` requires the authenticated principal, an idempotency key, a name and an initial location. The key is scoped to that tenant and principal for this operation and is retained without automatic expiry. An exact retry returns the original creation snapshot, even if more locations were later attached; reusing the key with a different request is a conflict. A different registration cannot claim an existing host/path. `attach` adds an explicitly selected location to an existing project and is idempotent for the same mapping. Project lookup remains within the selected tenant database.

Newly bootstrapped tenants use schema version 2; the separate tenant catalog remains version 1. Existing version 1 tenant databases remain openable for their existing operations, but the project registry returns unavailable until an operator explicitly invokes `TenantRuntime::upgrade_projects_v1_to_v2()`. The upgrade creates the registry and updates the tenant version in one SQLite transaction, preserving existing tables and provisioning markers. Conflicting existing objects cause rollback. Unknown versions are rejected. No read, tenant resolution or project request automatically upgrades a database; back up and inspect a real database before an authorized upgrade.

The implementation and tests are local workspace changes. Existing live hosts and databases have not been migrated, and deployment has not been performed.

## CLI

Use an explicit Server URL, a trusted frontend Origin configured on that Server, and an absolute path for the private session file. HTTPS is required except on loopback. Login defaults to device authorization: open the displayed URL and enter the displayed code after signing in. For password fallback, add `--method password --email EMAIL` and provide the password through standard input, never a command argument. The session file is created with mode 0600 and is bound to the chosen Server and Origin.

```sh
pharos identity login --base-url SERVER --origin TRUSTED_ORIGIN --cookie-file /absolute/private/session.json
pharos identity status --base-url SERVER --origin TRUSTED_ORIGIN --cookie-file /absolute/private/session.json
pharos project list --base-url SERVER --origin TRUSTED_ORIGIN --cookie-file /absolute/private/session.json --tenant TENANT_ID
pharos project create --base-url SERVER --origin TRUSTED_ORIGIN --cookie-file /absolute/private/session.json --tenant TENANT_ID --name NAME --host HOST_ID --path /remote/absolute/path --idempotency-key KEY
pharos project attach --base-url SERVER --origin TRUSTED_ORIGIN --cookie-file /absolute/private/session.json --tenant TENANT_ID --project PROJECT_ID --host HOST_ID --path /remote/absolute/path
pharos identity logout --base-url SERVER --origin TRUSTED_ORIGIN --cookie-file /absolute/private/session.json
```

`identity status` reports the authenticated principal and accessible tenant IDs. Select a tenant explicitly for each project command. Save the creation key and reuse it for an uncertain retry. Logout revokes the Server session and removes the local session file after success. Password fallback reads piped input only; it does not prompt interactively.
