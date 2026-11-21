---
summary: Backend support is maintained in the generated provider matrix, cross-device compatibility table and component register; the first-version hand-written matrix is historical.
---

# Current backend support

- [Provider/version/transport implementation, support and regression evidence](providers/SUPPORT-AUDIT.md)
- [Cross-device routes, Session recovery, Channel/Thread isolation and retained failures](CROSS-DEVICE-COMPATIBILITY.md)
- [Component implementation and upstream provenance](components.md)
- [API contracts](CLIENT-API.md), [HITL capabilities](providers/CAPABILITIES.md), [surface capabilities](providers/SURFACE-CAPABILITIES.md)

The generated provider table comes from `providers/regression-matrix.json` and is checked by `pharos-hitl --test provider_matrix_doc`. Update that registry and run its checks instead of creating another independent support table here.

The old hand-maintained Broker/Swift/early-runtime matrix is historical, not current deployment acceptance. Its original text remains at `510e557:docs/BACKEND-MATRIX.md` in Git history. Preserve failed and unknown attempts; discovery, provider completion, UI and cross-host acceptance remain separate.
