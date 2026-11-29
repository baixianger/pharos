/**
 * Browser shims for the Node built-ins that `@deepseek-ai/cordis-plugin-loader`
 * imports at module scope. dsh's own web build compiles the Loader for the
 * browser and never executes these Node-only code paths: the shell hands the
 * Loader the browser module table (`loader.internal = modules`), so filesystem
 * resolution is unused. Vite aliases `node:*` here so the classic IIFE builds.
 */
function unavailable(name: string): never {
  throw new Error(`${name} is not available in the Pharos browser bundle`)
}

/** `node:module` */
export function createRequire(): never {
  return unavailable('createRequire')
}

/** `node:fs` (default export) */
const fsShim = {
  existsSync: () => false,
  readFileSync: () => unavailable('node:fs'),
  writeFileSync: () => unavailable('node:fs'),
  mkdirSync: () => unavailable('node:fs'),
}
export default fsShim

/** `node:fs/promises` (default export) */
export const fsPromisesShim = {
  writeFile: () => Promise.reject(unavailable('node:fs/promises')),
  rename: () => Promise.reject(unavailable('node:fs/promises')),
  mkdir: () => Promise.reject(unavailable('node:fs/promises')),
}

/** `node:path` (default export) */
export const pathShim = {
  join: () => unavailable('node:path'),
  resolve: () => unavailable('node:path'),
  dirname: () => unavailable('node:path'),
}

/** `node:url` (default export) */
export const urlShim = {
  fileURLToPath: () => unavailable('node:url'),
  pathToFileURL: () => unavailable('node:url'),
}
