---
summary: Accepted simplified edge identity: generate once, persist the complete node state, and reuse it after snapshot recovery or compute/IP replacement; no online ownership authority is introduced.
---

# Persistent identity for edge recovery

The owner selected a simpler product rule: the first ordinary Pharos initialization generates a machine ID and identity keys when no identity exists. Save the complete node state in storage included by the edge snapshot or persistent data volume. Every later startup or restored snapshot reuses that identity; different CPU, host resources or IP addresses do not create another registered machine.

Persist the complete identity and pairing state, not only a visible ID string or the project source checkout. Keep the existing partial/corrupt-identity recovery refusal: missing required keys are a recovery problem, not permission to silently generate a replacement identity. Provider-native Session persistence is separate from node identity.

Offline is a reachability state, not deregistration. Retain the logical machine ID, pairing/trust and timestamped cached inventory/history when its runtime is offline. Refuse new remote actions while unreachable; a recovered runtime with the same persisted identity reconnects as the original logical node. Removing the ownership-arbitration proposal does not remove these existing offline/identity rules.

The accepted recovery workflow runs one active copy of a registered identity. Stop the original before starting its recovered replacement. Two complete copies retain the same identity; global concurrent-clone arbitration is not implemented and is outside this simplified workflow. The earlier online-authority/lease/memory-instance proposal is superseded and its approval question is withdrawn. Do not add an always-online Mac, another ownership service, memory-only node identity or a new Session registry for this requirement.

The existing implementation already persists device identity and signing/Iroh keys. Physical sequential host migration and Linux container recreation verify the accepted behavior; see E43/E44/E48 in [the compatibility table](CROSS-DEVICE-COMPATIBILITY.md). E46 preserves the observed concurrent-clone limitation without claiming a distributed lock. Follow [the recovery runbook](cli-daemon.md#preserve-identity-during-edge-recovery).
