---
summary: Third-party provenance and license notices for incorporated Pharos code, assets and backend integrations.
---

# Third-Party Notices & Attributions

Pharos incorporates design patterns, token schemas, color palettes, and procedural geometry inspired by or ported from open-source software.

---

### Terminal color palettes

The Rust TUI uses the official `catppuccin` Rust crate **2.9.1** for its Mocha palette (https://github.com/catppuccin/rust, MIT). Its optional Nord preset uses color values from the official Nord palette (https://www.nordtheme.com/docs/colors-and-palettes, MIT). These are color palettes, not copied interface components. Pharos owns the Ratatui rendering and interaction code.

Catppuccin license:

```
MIT License

Copyright (c) 2022 Catppuccin

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

Nord license:

```
MIT License (MIT)

Copyright (c) 2016-present Sven Greb <development@svengreb.de> (https://www.svengreb.de)

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### blob-avatar (2.2.0)

Pharos renders procedural animated agent, member, and session avatars using `blob-avatar` (`https://github.com/c0le0ni/blob-avatar`), bundled at `(historical; removed with root webui/)` (adapted from `blob-avatar@2.2.0`).

```
MIT License

Copyright (c) 2026 Michel Coleoni, Coleoni Soluções Digitais (https://coleoni.com)

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### DeepSeek Harness and Markdown-it

The Session transcript chrome now reuses the DeepSeek Harness web client directly (see the DeepSeek Harness (dsh) frontend section below). The bundled Markdown-it 15.0.2 browser build carries its MIT license in `markdown-it.LICENSE.txt`. The workspace also uses `(historical layout CSS; product shell is apps/web)` for the 3-pane workbench shell.

### DeepSeek Harness (dsh) frontend

Portions of the Sessions-tab center pane (and, in later phases, the right pane) are vendored from the
DeepSeek Harness web client. The left sidebar is Pharos-native and does **not** reuse dsh code or assets.

- **Source Reference**: DeepSeek Harness `0.2.2-rc.1`, https://github.com/deepseek-ai/deepseek-harness
  (MIT; default branch `master`, release commit `c59d10a`). The vendored client bundles under
  `apps/web/vendor/dsh/plugins/` are byte-identical copies of the published npm packages
  `@deepseek-ai/dsh-client-*`, `@deepseek-ai/dsh-api-*` and `@deepseek-ai/dsh-typert-registry` at
  `0.2.2-rc.1` (registry: https://registry.npmjs.org). The platform/shell libraries
  `@deepseek-ai/dsh-client-web`, `-store`, `-ui-slots`, `-ui-primitives`, `-ui-dockkit`,
  `@deepseek-ai/cordis` 4.1.0, `@deepseek-ai/cordis-plugin-{loader,include,group,timer}` and
  `@deepseek-ai/cosmokit` are consumed as npm dependencies and compiled into `apps/web/dsh-session-build` isolated Session bundles
  by `apps/web/dsh-session-build/vite.config.ts`. Exact per-file package/version/sha256 manifest:
  `apps/web/vendor/dsh/MANIFEST.json`; verbatim per-package MIT texts:
  `apps/web/vendor/dsh/LICENSES/<package>/LICENSE`.
- **Components Ported / Adapted**:
  - The Sessions center conversation shell (hero/empty state, composer chrome) and — in later phases —
    the transcript/message-part renderers and right panel; drawn by the unmodified dsh React components
    and their CSS Modules.
  - Theme tokens (`--dsw-*` / `--dsh-*`), CSS Modules stylesheets, icons and locale dictionaries.
  - The `window.__ModuleLoader__` lazy-CJS module table, boot graph format, and Cordis client-plugin
    composition (`apps/web/vendor/dsh/boot-facade.js`, `boot-graph.js`).
  - **Local modifications** (MIT permits; each is marked in the source):
    - `apps/web/dsh-session-build/vite.config.ts` replaces the Cordis Loader's `new Function` YAML-`!!js` evaluator with a
      throwing stub so the shipped page needs no `'unsafe-eval'` CSP (Pharos never sends `!!js` configs).
    - `apps/web/dsh-session-build/src/shims/node-builtins.ts` aliases the Node built-ins that the Loader imports for its
      Node half; the browser half never executes those paths (`loader.internal = modules`).
    - The boot facade and boot graph are shipped as external classic scripts because `isolated-session` CSP
      keeps a CSP without `'unsafe-inline'`.
- **Notices**:
  - dsh packages: MIT License, Copyright (c) 2026 DeepSeek. Full text below.
  - The vendored bundles also inline third-party code under its own licenses (kept byte-for-byte, including
    their `@license` comments): React / React DOM / `use-sync-external-store` (MIT, Meta), Lexical `0.49.0`
    + `@lexical/*` (MIT), `clsx` (MIT), `mime` (MIT), `diff@9.0.0` (BSD-3-Clause), `dompurify@3.4.16`
    (MPL-2.0 OR Apache-2.0, only in `dsh-client-ui-sidebar-documentpreview`).
  - Shell build dependencies compiled into `apps/web` / dsh-session bundles retain their own licenses:
    `shiki`, `katex`, `anser`, `micromark-*`, `mdast-util-*`, `zustand`, `immer` (MIT),
    `simple-icons` (CC0-1.0), `@tanstack/react-virtual` (MIT), `zod` (MIT).
  - Not vendored: `dsh-client-ui-brand-official` (DeepSeek trademark assets are not licensed by MIT) and
    the left-sidebar packages (`dsh-client-ui-sidebar`); Pharos keeps its own sidebar.

```
MIT License

Copyright (c) 2026 DeepSeek

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### Rust backend connectivity

The locked Rust backend uses these libraries for identity-addressed connectivity and authenticated TCP. This is separate from the Pharos Session ownership, scoped Chat authorization and durable action-receipt protocols. Exact packages and checksums are recorded in `rust/Cargo.lock`.

- Iroh **1.4.1**, [n0-computer/iroh](https://github.com/n0-computer/iroh), **MIT OR Apache-2.0**.
- Rustls **0.23.46**, [rustls/rustls](https://github.com/rustls/rustls), **Apache-2.0 OR ISC OR MIT**.
- Tokio-rustls **0.26.6**, [rustls/tokio-rustls](https://github.com/rustls/tokio-rustls), **MIT OR Apache-2.0**.

Existing native metadata/quota overlays retain separate MIT provenance and license files at `Tools/MagpieReader/provenance.json`, `Tools/MagpieReader/LICENSE.magpie`, `Tools/MagpieQuotaJS/provenance.json` and `Tools/MagpieQuotaJS/LICENSE.magpie-community`. These overlays reuse the named readers, not the complete Magpie gateway. Component decisions, regression entry points and acceptance boundaries are linked from [the backend component register](docs/components.md).

### Optional SuperAgent model adapter

The optional `pharos-server/superagent` feature uses Rig (`rig-core` **0.44.0**), [0xPlaygrounds/rig](https://github.com/0xPlaygrounds/rig), **MIT**. The published crate metadata declares Rust 1.95.0; exact package checksums and transitive versions are in `rust/Cargo.lock`. Rig supplies model/message/tool protocol support; Pharos owns coordination, authorization and durable operation receipts. This dependency notice does not claim that the SuperAgent business integration or minimum toolchain has passed acceptance.

## Better Auth RS identity (optional)

The optional Server identity integration uses `better-auth` and `better-auth-seaorm` from [better-auth-rs/better-auth-rs](https://github.com/better-auth-rs/better-auth-rs), revision **23c89f4e51999fe5767804879c82c60249cf9f84** (`1.0.0-alpha.5`), **MIT OR Apache-2.0**. The application's identity models and initial schema are generated by that revision's CLI with the `organization` plugin, then formatted with rustfmt; Pharos owns its private database initialization, version manifest and validation. The generated schema is not the upstream private test migrator. Exact dependency revisions remain in `rust/Cargo.lock`; the default tenant catalog and lightweight CLI do not enable this integration. Local identity verification used ICU **79.1** and matching Rust ICU bindings; this notice does not establish a deployment package, ICU 78 equivalence or cross-platform acceptance. See [the storage decision](docs/adr/0002-versioned-generated-identity-store.md).

## Windows platform bindings

The Windows-only private-state adapter uses `windows-sys` **0.61.2**, [microsoft/windows-rs](https://github.com/microsoft/windows-rs), **MIT OR Apache-2.0**. This retains the workspace's existing locked SDK version and supplies Win32 bindings for SID/DACL and file-handle operations; Pharos owns the privacy policy and platform tests. It does not imply a released native Windows client. MIT notice:

```text
    MIT License

    Copyright (c) Microsoft Corporation.

    Permission is hereby granted, free of charge, to any person obtaining a copy
    of this software and associated documentation files (the "Software"), to deal
    in the Software without restriction, including without limitation the rights
    to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
    copies of the Software, and to permit persons to whom the Software is
    furnished to do so, subject to the following conditions:

    The above copyright notice and this permission notice shall be included in all
    copies or substantial portions of the Software.

    THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
    IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
    FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
    AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
    LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
    OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
    SOFTWARE

```

## Rust terminal client

The foreground TUI uses Ratatui **0.30.2** ([ratatui/ratatui](https://github.com/ratatui/ratatui), MIT) and Crossterm **0.29.0** ([crossterm-rs/crossterm](https://github.com/crossterm-rs/crossterm), MIT). They provide rendering and terminal input/mouse control. The `time` **0.3.55** crate ([time-rs/time](https://github.com/time-rs/time), MIT OR Apache-2.0) parses Session timestamps using the existing workspace dependency. Exact versions and checksums remain in `rust/Cargo.lock`; dependency license files accompany their crate distributions. Pharos owns the UI, data routing, authorization and durable-send behavior. Codex and Mistral Vibe were design references only; no source was copied from them. See [the TUI contract](docs/tui.md).

Orca ([stablyai/orca](https://github.com/stablyai/orca/tree/eabca2649d6035d4d0b9aaf5e06ef014c3d1f18d), MIT, reference snapshot `eabca2649d6035d4d0b9aaf5e06ef014c3d1f18d`, inspected 2026-12-05) informed the remote-runtime ownership and per-device authorization comparison. It is a design reference, with no incorporated source or runtime dependency. Pharos uses its own stricter same-account LAN authorization; see [ADR-0023 §10](docs/adr/0023-desktop-client-and-local-first-data-routing.md).

### Shared terminal Markdown renderer

`pulldown-cmark` **0.13.6** ([source](https://github.com/pulldown-cmark/pulldown-cmark), MIT) parses CommonMark events for Pharos-owned Ratatui transcript rendering. The exact distribution and checksum are locked in `rust/Cargo.lock`; its crate license accompanies the source distribution. No HTML execution or automatic link opening is enabled.

Design references only, with no imported source or runtime dependency: OpenAI Codex `4a7cc49a2350e06aed1fcda8125a043bc18ed36b` (Apache-2.0), Google Gemini CLI `8ba1fdb293b6647f5f66a0a2fe91cb590d16b6f6` (Apache-2.0), dsh-tui `8bdc850732464e2c10278f47b4f2b82da38d801e` (MIT), XMoon/dsh-pi-tui `0f57d0c6f41c7e638f23e77db75e1d5a1bf1c8c6` (MIT), Ratatui's 0.30.2-compatible Table example (MIT), mdfried (repository declares GPL-3.0), tui-input 0.15.5 (MIT), and Chabeau (CC0-1.0). mdfried/tui-input/Chabeau are evaluation references, not linked libraries. See [the TUI contract](docs/tui.md#terminal-presentation-2010).

Layout reference only: [nightlightd](https://github.com/umutdinceryananer/nightlightd/tree/1ae2912d55caa805eda39e65bf5f364c94a36a91), commit `1ae2912d55caa805eda39e65bf5f364c94a36a91`, declares GPL-3.0. Pharos independently implements the navigation/sidebar/content arrangement and background-surface separation; no source or assets are copied and no nightlightd runtime is linked.

### Local TUI revision dependencies and references

`syntect` **5.3.0** (MIT, https://github.com/trishume/syntect) provides bounded code highlighting through its Rust regex backend. `ratatui-image` **11.1.0** (MIT, https://github.com/benjajaja/ratatui-image) and `image` **0.25** (MIT OR Apache-2.0, https://github.com/image-rs/image) provide terminal image decoding/rendering. Exact releases and checksums are in `rust/Cargo.lock`; provider logo provenance and the asset license are in `rust/crates/pharos-cli/assets/providers/README.md` and its accompanying license.

OpenCode (MIT, https://github.com/anomalyco/opencode), inspected commit `24856e2a4ce316c184d8ff133e940535ce9a4255`, is a design reference for the Coding transcript and composer. Its source and TypeScript runtime are not incorporated. Gemini CLI's reference remains the pinned Apache-2.0 commit listed above. A reference screenshot is not an API or capability guarantee.

### Bundled provider logo asset license

MIT License

Copyright (c) 2023 LobeHub

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
