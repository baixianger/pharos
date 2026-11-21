---
summary: Persisted node identity preserves registration across compute replacement; concurrent restored copies require explicit ownership arbitration, which is not implemented or approved yet.
---

# Restored node identity and exclusive ownership

Pharos persists its machine identity and signing/Iroh keys. Sequential physical migration and Linux container recreation retain that identity and pairing. A provider-none duplicate-container probe confirms that two restored copies of the same test identity can both start; local OS locks and paired authentication do not provide distributed ownership arbitration. Evidence and exact limits are maintained as E43–E46 in [the compatibility table](CROSS-DEVICE-COMPATIBILITY.md).

Proposed product rule: the first admitted, healthy instance keeps ownership; a later conflicting instance is rejected, without evicting the current holder. Crash/disconnection needs adjudicated lease expiry before takeover. Stable logical node identity and a fresh, memory-only running-instance key are different concepts. This proposal is not enabled behavior, and merely putting persisted identity in RAM would lose continuity after restart.

Tailscale's [Auth Key](https://tailscale.com/docs/features/access-control/auth-keys) authorizes registration; a reusable key can register multiple devices. Its [memory state mode](https://tailscale.com/docs/features/ephemeral-nodes), `--state=mem:`, creates ephemeral nodes; it does not promise the same fixed node identity after restart. Pharos currently has no equivalent memory-state/enrollment mode.

Strict ownership admission adds an availability/protocol decision. The [reviewable working proposal](../internal/reviews/2026-11-21_node-ownership-fencing-proposal.md) uses an explicitly chosen existing paired Mac as online authority, denies new mutating Pharos actions when authority is unavailable, and separates request fencing from an Agent's already-running external side effects. It requires owner confirmation before implementation. No second Session directory, automatic authority failover or default-profile cutover is approved.

The [etcd fencing example](https://github.com/etcd-io/etcd/blob/main/contrib/lock/README.md) and [lock transaction API](https://etcd.io/docs/v3.4/dev-guide/api_concurrency_reference_v3/) explain why a TTL alone is insufficient and ownership must be checked at the protected operation. This is design guidance, not a decision to install etcd.
