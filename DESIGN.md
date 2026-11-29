---
summary: Historical launcher/SwiftUI design notes; current architecture is Server + Node with apps/web and apps/ios.
---

# Pharos — Design notes (historical)

**Current architecture:** Rust **Server + Node** (two-tier). Human clients are **[apps/web](apps/web)** and **[apps/ios](apps/ios)**. Future desktop is Tauri wrapping apps/web — see [docs/desktop/design.md](docs/desktop/design.md) and [ADR-0023](docs/adr/0023-desktop-tauri-shell.md).

**Current collaboration model:** [Channel + Thread](docs/2026-11-17_channel-thread-design.md). Component map: [docs/components.md](docs/components.md). Cleanup inventory: [docs/cleanup/legacy-removal-2026-11-29.md](docs/cleanup/legacy-removal-2026-11-29.md).

The former root design (SwiftPM macOS launcher, SwiftUI + Liquid Glass shell, WebKit/WKWebView hosting a local Node web UI) is **abandoned and removed**. Do not implement or revive a Node-local web server wrapped by a macOS Swift WebKit app. Older wording that described that stack lived in git history only.
