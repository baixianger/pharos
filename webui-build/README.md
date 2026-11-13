# webui-build — Sessions-tab center pane build pipeline (Phase 3a)

This directory builds the **Pharos Sessions-tab center pane** and emits the static assets into
the git-tracked `../webui/` directory. `webui/` is the single source of truth that `pharos-web`
serves and that `Scripts/sync-webcanvas.sh` mirrors byte-for-byte into
`Sources/Pharos/Resources/WebCanvas/` for the Swift client.

The pane itself is the **unmodified MIT DeepSeek Harness web client** (pinned `0.2.2-rc.1`):
React 18 + Vite + CSS Modules + Cordis plugins, reused directly per `REPORT.md` §16. Pharos owns
only the boot entry, the static boot graph, the page globals, the mount and the shell CSS
adaptation. The left sidebar stays Pharos-native and does not include any dsh sidebar code.

## Layout

```
webui-build/
  package.json / package-lock.json   # pinned build deps (react 18.3.1, dsh shell libs, vite 6)
  vite.config.ts                     # classic IIFE, outDir ../webui, cssCodeSplit false, Node shims
  src/
    boot.ts                          # AppWebEntry boot + mount + tab visibility + diagnostics
    pharos-boot-config.ts            # page globals + pre-boot theme palette (as dsh's Host injects)
    pharos-data-stub.ts              # Phase 3a transport stand-in (removed in 3b)
    pharos-fixtures.json             # empty-home fixture responses captured from real dsh
    pharos-override.css              # shell seating only: mount + hidden dsh sidebar column
    shims/node-builtins.ts           # browser stubs for the Cordis Loader's Node-half imports
  scripts/vendor-dsh.mjs             # (box-only) byte-copy the dsh client bundles + boot graph
  scripts/templates/boot-facade.js   # dsh's __ModuleLoader__ queue facade (MIT, external file)
```

## Build

```sh
cd webui-build
npm ci
npm run build:web                    # vite build -> ../webui/{app.js,app.css,assets/**}
cd ..
Scripts/sync-webcanvas.sh            # ../webui/ -> Sources/Pharos/Resources/WebCanvas/
diff -rq webui Sources/Pharos/Resources/WebCanvas   # must be empty
node --test Tests/WebCanvas/*.test.mjs
```

`npm run vendor:dsh` is only needed when the vendored dsh release changes. It requires an installed
`@deepseek-ai/dsh` tree (box: `/home/box/.local/lib/node_modules/@deepseek-ai/dsh`) and rewrites
`webui/vendor/dsh/` (byte-identical bundles, `MANIFEST.json`, per-package MIT `LICENSES/`) plus
`webui/vendor/dsh/boot-graph.js` and `webui/vendor/dsh/boot-facade.js`. **Its output is committed**,
so the mini only needs `npm ci` + `npm run build:web` to reproduce the assets.

## Hard constraints (REPORT §16.7)

1. **Classic scripts only.** WKWebView cannot load `<script type="module">` from `file://`
   (null-origin CORS), so the shell is a classic IIFE (`format: 'iife'`,
   `inlineDynamicImports: true`) and the vendored plugin bundles stay classic scripts.
2. **CSP without `'unsafe-inline'` / `'unsafe-eval'`.** The boot facade, boot graph and entry are
   external files; the Cordis Loader's `new Function` YAML evaluator is replaced with a throwing
   stub at build time (Pharos never sends `!!js` configs). `Tests/WebCanvas/dsh-boot-graph.test.mjs`
   enforces both.
3. **Byte-identical asset duality.** `webui/` and `Sources/Pharos/Resources/WebCanvas/` must match
   exactly (`rust/crates/pharos-web/tests/asset_sync.rs` walks both trees recursively).
4. **Additive transition.** The legacy `webui/*.js`/`*.css` files and their HTML wiring stay; the
   React center is only shown while the Pharos Sessions tab is active
   (`body.pharos-dsh-sessions`), and it lives outside `#grok-ui-mockup` so Pharos's ID-scoped CSS
   cannot leak into the dsh client.

## Phase 3a scope (and what is deliberately deferred)

- **Landed:** scaffold, vendored MIT frontend + THIRD_PARTY attribution, Vite → `webui/` →
  WebCanvas sync, Pharos-native sidebar, one dsh-visual Sessions center pane (empty / new-session
  hero + composer chrome) at pixel parity vs real dsh in light and true-dark, including the stock
  8px docked-composer inset (`--dsh-composer-dock-inset: 8px`).
- **Deferred to 3b (message parts + data):** the real dsh Host Remote wire
  (`/api/<ns>/<method>` + `/api/remote.mux`), real session/workspace data, transcript/message-part
  rendering, streaming, approvals/questions. Today `src/pharos-data-stub.ts` answers the transport
  in-page with captured empty-home fixtures (no sessions, no workspace, no provider content) so the
  empty chrome can be verified; it is replaced by the Host wire in 3b.
- **Deferred to 3c (right panel):** the full capability-gated right-panel union. The right-panel
  packages are vendored and booted (the layout needs their slots), but no right-panel data is
  served or faked; the panel stays collapsed exactly like real dsh's new-session state.
