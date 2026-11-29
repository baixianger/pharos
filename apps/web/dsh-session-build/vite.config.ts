import { fileURLToPath } from 'node:url'
import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

const here = fileURLToPath(new URL('.', import.meta.url))
const shim = (name: string): string => fileURLToPath(new URL(`src/shims/${name}.ts`, import.meta.url))

/**
 * The published Cordis Loader instantiates a `new Function` evaluator at module
 * load for YAML `!!js` config expressions. Pharos keeps its CSP free of
 * 'unsafe-eval' (isolated-session CSP), and none of the boot-graph rows carry a
 * `!!js` expression, so replace that evaluator with a throwing stub. This is the
 * only source edit applied to a vendored MIT library; it is documented in
 * THIRD_PARTY_NOTICES.md.
 */
function noUnsafeEvalLoader(): import('vite').Plugin {
  const marker = 'const evaluate = new Function('
  return {
    name: 'pharos-no-unsafe-eval-cordis-loader',
    enforce: 'pre',
    transform(code, id) {
      if (!id.includes('cordis-plugin-loader') || !code.includes(marker)) return null
      const start = code.indexOf(marker)
      const end = code.indexOf(');', start)
      if (start === -1 || end === -1) throw new Error('cannot patch Cordis Loader evaluator')
      const patched =
        'const evaluate = () => { throw new Error("Pharos: Cordis loader !!js expressions are disabled (CSP without unsafe-eval)") }'
      return { code: code.slice(0, start) + patched + code.slice(end + 2), map: null }
    },
  }
}

/**
 * Shared Vite base for the isolated Session build (`vite.isolated.config.ts`).
 * Product UI is `apps/web`; this package only builds `/dsh-session/` assets.
 *
 * Constraints: classic IIFE (no module chunks) and CSP without 'unsafe-inline'
 * (boot facade/graph are external files from scripts/vendor-dsh.mjs).
 */
export default defineConfig({
  root: here,
  base: './',
  plugins: [noUnsafeEvalLoader(), react()],
  // The published Cordis Loader imports Node built-ins at module scope for its
  // Node half. dsh's own web build compiles it for the browser and the browser
  // half never calls those paths (`loader.internal = modules`), so the prebuilt
  // IIFE aliases them to throwing stubs (see src/shims/node-builtins.ts).
  resolve: {
    alias: {
      'node:module': shim('node-module'),
      // Longest first: Vite matches aliases by prefix in declaration order.
      'node:fs/promises': shim('node-fs-promises'),
      'node:fs': shim('node-fs'),
      'node:path': shim('node-path'),
      'node:url': shim('node-url'),
    },
  },
  define: {
    // Only read in the Loader's Node-only paths; keep the browser branch.
    'process.env.CORDIS_SHARED': 'undefined',
  },
  build: {
    // Default unused; isolated config sets outDir to apps/web/public/dsh-session.
    outDir: fileURLToPath(new URL('../public/dsh-session', import.meta.url)),
    emptyOutDir: false,
    target: 'safari17',
    assetsDir: 'assets',
    cssCodeSplit: false,
    sourcemap: false,
    minify: 'esbuild',
    rollupOptions: {
      input: fileURLToPath(new URL('src/boot.ts', import.meta.url)),
      output: {
        format: 'iife',
        inlineDynamicImports: true,
        entryFileNames: 'app.js',
        // Keep the single extracted stylesheet at a stable path (workspace.html
        // links `app.css`); fonts/images stay content-hashed under assets/.
        assetFileNames: (info) =>
          (info.names ?? [info.name ?? '']).some((name) => name.endsWith('.css'))
            ? 'app.css'
            : 'assets/[name]-[hash][extname]',
        chunkFileNames: 'assets/app-[hash].js',
      },
    },
  },
})
