---
summary: Agent authority uses an independent PostgreSQL security domain, transaction-bound provenance, and separately scoped self-revocation and owner management.
---

# PostgreSQL Agent security domain

> 实现状态（2026-12-12）：`pharos_agents` 安全域已用于生产，Agent 凭证/绑定与撤销路径随 PG Host 切换验收。

Use a separate `pharos_agents` schema without changing Business V4 or adding cross-schema foreign keys to its strictly validated referential-integrity catalog. Bind the domain to the identity nonce, database and roles; a closed AgentTx on the same checked pool verifies authority within the transaction. Completion requires atomic provenance from the run and epoch to the operation. The trusted Host exclusively holds the application database role; strict ACLs restrict DDL and ownership, but do not protect against arbitrary SQL using a stolen application role. Raw SQL and pools are not exposed externally.

A currently valid identity in the same tenant and the original registering principal and membership instance may revoke its own credential, even after losing Channel ownership: this only reduces authority and cannot issue credentials. A current Channel owner may revoke an Agent's binding only for that Channel; this does not globally revoke the credential or affect its other Channel bindings. The original membership instance's self-revocation disables its own credential globally. Issuance, activation and configuration changes require current Channel ownership. Another membership instance or tenant cannot inherit either authority. Self-revocation lets a demoted registrant stop its own credential; expiry or membership removal immediately ends execution authority independently of physical credential revocation. Existing broad owner-only README wording and candidates must be adapted to this decision; it does not assert that the implementation or acceptance is complete.
