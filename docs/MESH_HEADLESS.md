---
summary: The first-version Swift Mesh/Linux and automatic APT instructions are retired; current headless setup uses pharos serve and verified release archives.
---

# Headless backend setup moved

Use [headless release packages](HEADLESS-RELEASE.md), [CLI/daemon and pairing](cli-daemon.md), and the [current compatibility table](CROSS-DEVICE-COMPATIBILITY.md).

The old `pharos-mesh distributed sync-serve`, Swift runtime library and APT/systemd examples do not describe the current Rust CLI/API/Core. Do not use them to deploy a new node or replace a user's service.

Original first-version instructions remain in Git history at `510e557:docs/MESH_HEADLESS.md`. Current release building does not auto-install packages, enable services or transfer credentials.
