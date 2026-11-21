---
summary: Current connectivity uses the locked native Rust Iroh dependency; first-version Swift FFI library packaging instructions are retired.
---

# Native Rust Iroh dependency

The current CLI/API/Core release links Iroh through [the Rust workspace](../rust/Cargo.toml); [Cargo.lock](../rust/Cargo.lock) is authoritative for the resolved version. See [transport implementation/provenance](components.md), [observed cross-device routes](CROSS-DEVICE-COMPATIBILITY.md), and [the bounded path-selection study](2026-11-21_transport-adaptation-research.md).

The first-version Swift FFI library build/copy instructions do not apply to the headless packages. TCP and Iroh remain independent authenticated routes. Iroh's own internal path selection does not provide automatic Pharos TCP-to-Iroh fallback.

The original FFI dependency record remains available in Git at `510e557:docs/IROH-DEPENDENCY.md`.
