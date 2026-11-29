import { fileURLToPath } from 'node:url'
import { cp, copyFile, mkdir } from 'node:fs/promises'
import { resolve } from 'node:path'
import { mergeConfig } from 'vite'
import base from './vite.config'

// Built separately; never overwrites the legacy app.js or its served directory.
export default mergeConfig(base, {
  plugins: [{ name: 'pharos-isolated-assets', async writeBundle(options) {
    if (!options.dir) throw new Error('Missing isolated output directory')
    await mkdir(resolve(options.dir, 'vendor'), { recursive: true })
    await copyFile(fileURLToPath(new URL('isolated-session.html', import.meta.url)), resolve(options.dir, 'index.html'))
    await cp(fileURLToPath(new URL('../webui/vendor/dsh', import.meta.url)), resolve(options.dir, 'vendor/dsh'), { recursive: true })
  } }],
  build: { outDir: fileURLToPath(new URL('../apps/web/public/dsh-session', import.meta.url)), emptyOutDir: false, rollupOptions: { input: fileURLToPath(new URL('src/isolated-session.ts', import.meta.url)), output: { format: 'iife', inlineDynamicImports: true, entryFileNames: 'isolated-session.js', assetFileNames: (info: { names?: string[]; name?: string }) => (info.names ?? [info.name ?? '']).some(name => name.endsWith('.css')) ? 'isolated-session.css' : 'assets/[name]-[hash][extname]' } } }
})
