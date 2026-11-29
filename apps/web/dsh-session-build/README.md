# dsh-session-build — isolated Session UI for apps/web

Builds the iframe Session surface served at `/dsh-session/` inside `apps/web`.

```sh
cd apps/web/dsh-session-build
npm ci
npm run build:isolated   # → apps/web/public/dsh-session/
```

Pinned vendor bytes live in `apps/web/vendor/dsh/` (MIT DeepSeek Harness client
plugins). Refresh with `npm run vendor:dsh` on a box that has the pinned dsh tree,
then commit the vendor snapshot. Verify with:

```sh
node Scripts/verify_dsh_vendor.mjs apps/web/vendor/dsh
node --test Tests/dsh-session/dsh-vendor.test.mjs
```

The human product UI is `apps/web` (Vite React). This package is only the embedded
Session harness build used by CI and the Server image.
