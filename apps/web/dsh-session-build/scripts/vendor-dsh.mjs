#!/usr/bin/env node
/**
 * Vendor the MIT DeepSeek Harness client bundles that draw the Sessions-tab
 * CENTER (and later RIGHT) panes, and generate the static boot graph.
 *
 * This script runs on the box only: it reads the installed dsh tree
 * (/home/box/.local/lib/node_modules/@deepseek-ai/dsh). Its OUTPUT is committed,
 * so the mini only needs `npm ci` + `vite build` (offline from the vendored
 * bytes) to reproduce apps/web/vendor/dsh.
 *
 * Reuse policy (REPORT §16): every vendored bundle is a BYTE COPY (never
 * re-bundled) of the published MIT npm package at the pinned version; each
 * package's LICENSE text is copied to apps/web/vendor/dsh/LICENSES/<pkg>/LICENSE.
 * DeepSeek trademark assets (dsh-client-ui-brand-official) are excluded.
 *
 * Usage: node scripts/vendor-dsh.mjs [--dsh-node-modules <dir>]
 */
import crypto from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const here = path.dirname(fileURLToPath(import.meta.url))
const buildRoot = path.resolve(here, '..') // apps/web/dsh-session-build
const appsWeb = path.resolve(buildRoot, '..') // apps/web
const repoRoot = path.resolve(appsWeb, '..')
const vendorDir = path.join(appsWeb, 'vendor', 'dsh')
const pluginsOut = path.join(vendorDir, 'plugins')
const licensesOut = path.join(vendorDir, 'LICENSES')

const PINNED_VERSION = '0.2.2-rc.1'
const RELEASE_COMMIT = 'c59d10a' // release commit recorded in the served dsh boot graph

function arg(name) {
  const i = process.argv.indexOf(name)
  return i === -1 ? undefined : process.argv[i + 1]
}

const dshNodeModules =
  arg('--dsh-node-modules') ??
  process.env.DSH_NODE_MODULES ??
  '/home/box/.local/lib/node_modules/@deepseek-ai/dsh/node_modules/@deepseek-ai'

/** Seed roster from REPORT §16.3 / drafts/dsh-vendor-manifest.md (48 client plugins). */
const SEED_PLUGINS = [
  '@deepseek-ai/dsh-client-modules',
  '@deepseek-ai/dsh-client-connection',
  '@deepseek-ai/dsh-api-gateway',
  '@deepseek-ai/dsh-typert-registry',
  '@deepseek-ai/dsh-api-remotes',
  '@deepseek-ai/dsh-client-ui-theme',
  '@deepseek-ai/dsh-client-locale',
  '@deepseek-ai/dsh-client-ui-settings',
  '@deepseek-ai/dsh-client-ui-renderer',
  '@deepseek-ai/dsh-client-ui-layout',
  '@deepseek-ai/dsh-api-session-controller',
  '@deepseek-ai/dsh-api-workspace-controller',
  '@deepseek-ai/dsh-api-workspace-files',
  '@deepseek-ai/dsh-api-remote-access',
  '@deepseek-ai/dsh-client-file-upload',
  '@deepseek-ai/dsh-client-resources',
  '@deepseek-ai/dsh-client-shortcuts',
  '@deepseek-ai/dsh-client-ui-session',
  '@deepseek-ai/dsh-client-ui-conversation',
  '@deepseek-ai/dsh-client-ui-chat',
  '@deepseek-ai/dsh-client-ui-tool',
  '@deepseek-ai/dsh-client-ui-input-trigger',
  '@deepseek-ai/dsh-client-ui-commands',
  '@deepseek-ai/dsh-client-ui-context-menu',
  '@deepseek-ai/dsh-client-ui-file-drag',
  '@deepseek-ai/dsh-client-ui-file-actions',
  '@deepseek-ai/dsh-client-ui-attachment',
  '@deepseek-ai/dsh-client-ui-approval',
  '@deepseek-ai/dsh-client-ui-user-questions',
  '@deepseek-ai/dsh-client-ui-agent-preset',
  '@deepseek-ai/dsh-client-ui-model-selection',
  '@deepseek-ai/dsh-client-ui-permission-presets',
  '@deepseek-ai/dsh-client-ui-plan',
  '@deepseek-ai/dsh-client-ui-goal',
  '@deepseek-ai/dsh-client-ui-jobs',
  '@deepseek-ai/dsh-client-ui-subagent',
  '@deepseek-ai/dsh-client-ui-skill',
  '@deepseek-ai/dsh-client-ui-workflow-run',
  '@deepseek-ai/dsh-client-ui-secret-mask',
  '@deepseek-ai/dsh-client-ui-message-feedback',
  '@deepseek-ai/dsh-client-ui-reference',
  '@deepseek-ai/dsh-client-ui-sidebar-right',
  '@deepseek-ai/dsh-client-ui-sidebar-terminal',
  '@deepseek-ai/dsh-client-ui-sidebar-files',
  '@deepseek-ai/dsh-client-ui-sidebar-documentpreview',
  '@deepseek-ai/dsh-client-ui-deliverables',
  '@deepseek-ai/dsh-api-terminal-controller',
  '@deepseek-ai/dsh-api-job-controller',
]

/** Packages deliberately NOT vendored (left rail is Pharos-native; see SCOPE-VISUAL-PARITY.md). */
const EXCLUDED = new Set([
  '@deepseek-ai/dsh-client-ui-sidebar', // Pharos keeps its own left rail
  '@deepseek-ai/dsh-client-ui-brand-official', // DeepSeek trademark not licensed by MIT
])

/** Platform/shell libraries consumed from npm by the Vite entry, not vendored as plugin bundles. */
const SHELL_LIBRARIES = new Set([
  '@deepseek-ai/dsh-client-web',
  '@deepseek-ai/dsh-client-store',
  '@deepseek-ai/dsh-client-ui-slots',
  '@deepseek-ai/dsh-client-ui-primitives',
  '@deepseek-ai/dsh-client-ui-dockkit',
])

function readJson(file) {
  return JSON.parse(fs.readFileSync(file, 'utf8'))
}

function sha256(buf) {
  return crypto.createHash('sha256').update(buf).digest('hex')
}

function ensureDir(dir) {
  fs.mkdirSync(dir, { recursive: true })
}

function walkFiles(dir) {
  const out = []
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name)
    if (entry.isDirectory()) out.push(...walkFiles(full))
    else if (entry.isFile()) out.push(full)
  }
  return out
}

function pkgDir(name) {
  return path.join(dshNodeModules, name.replace(/^@deepseek-ai\//, ''))
}

function readPkg(name) {
  const dir = pkgDir(name)
  const pkg = readJson(path.join(dir, 'package.json'))
  return { name, dir, pkg }
}

/** The browser client bundle file from exports["./client"] conditions. */
function clientBundleFile(pkg) {
  const entry = pkg.exports?.['./client']
  if (entry === undefined) throw new Error(`${pkg.name} has no exports["./client"]`)
  if (typeof entry === 'string') return entry
  const browser = entry.browser
  if (typeof browser === 'string') return browser
  if (typeof entry.default === 'string') return entry.default
  throw new Error(`${pkg.name}: cannot resolve exports["./client"]`)
}

/** Compute the vendored package set: seed + dsh.client.inject closure, minus EXCLUDED. */
function resolveRoster() {
  const roster = []
  const seen = new Set()
  const missing = new Set()
  const queue = [...SEED_PLUGINS]
  while (queue.length > 0) {
    const name = queue.shift()
    if (seen.has(name)) continue
    if (EXCLUDED.has(name) || SHELL_LIBRARIES.has(name)) continue
    seen.add(name)
    const { pkg } = readPkg(name)
    const client = pkg.dsh?.client
    if (client === undefined) throw new Error(`${name} is not a dsh.client plugin package`)
    roster.push({ name, dir: pkgDir(name), pkg })
    for (const dep of client.inject ?? []) {
      if (!seen.has(dep) && !EXCLUDED.has(dep) && !SHELL_LIBRARIES.has(dep)) {
        if (!fs.existsSync(pkgDir(dep))) missing.add(dep)
        else queue.push(dep)
      }
    }
  }
  if (missing.size > 0) {
    throw new Error(`roster injects packages that are not installed: ${[...missing].join(', ')}`)
  }
  // Deterministic order: seed order first, then closure additions in discovery order.
  return roster
}

function writeJson(file, value) {
  ensureDir(path.dirname(file))
  fs.writeFileSync(file, JSON.stringify(value, null, 2) + '\n')
}

function main() {
  if (!fs.existsSync(dshNodeModules)) {
    throw new Error(`installed dsh not found at ${dshNodeModules}`)
  }
  const roster = resolveRoster()
  console.log(`vendor:dsh roster: ${String(roster.length)} client plugins (${PINNED_VERSION})`)

  fs.rmSync(pluginsOut, { recursive: true, force: true })
  fs.rmSync(licensesOut, { recursive: true, force: true })
  ensureDir(pluginsOut)
  ensureDir(licensesOut)

  const manifestPackages = []
  const graphEntries = []

  for (const { name, dir, pkg } of roster) {
    if (pkg.version !== PINNED_VERSION) {
      throw new Error(`${name} is ${pkg.version}, expected pinned ${PINNED_VERSION}`)
    }
    if (pkg.license !== 'MIT') throw new Error(`${name} license is ${pkg.license}, expected MIT`)

    const bundleRel = clientBundleFile(pkg)
    const bundleAbs = path.join(dir, bundleRel)
    if (!fs.existsSync(bundleAbs)) throw new Error(`${name}: missing client bundle ${bundleRel}`)

    const short = name.replace(/^@deepseek-ai\//, '')
    const outDir = path.join(pluginsOut, short)
    ensureDir(outDir)

    const copied = []
    const copyFile = (from, relOut) => {
      const to = path.join(outDir, relOut)
      ensureDir(path.dirname(to))
      fs.copyFileSync(from, to)
      copied.push({ path: `plugins/${short}/${relOut}`, sha256: sha256(fs.readFileSync(to)), bytes: fs.statSync(to).size })
      return to
    }

    // Byte-identical main client bundle (client.browser.js renamed to client.js
    // exactly the way dsh serves it: /plugins/<pkg>/client.js).
    copyFile(bundleAbs, 'client.js')

    // Lazy package-local chunks (dynamic import("./client.<chunk>.js")).
    const libDir = path.dirname(bundleAbs)
    for (const file of fs.readdirSync(libDir)) {
      if (!/^client\.[A-Za-z0-9_-]+\.js$/.test(file)) continue
      if (file === path.basename(bundleAbs)) continue
      if (file.endsWith('.browser.js') || file.endsWith('.node.js')) continue
      copyFile(path.join(libDir, file), file)
    }

    // Static assets referenced through require.asset("plugins/<pkg>/assets/…").
    const assetsDir = path.join(libDir, 'assets')
    if (fs.existsSync(assetsDir)) {
      for (const file of walkFiles(assetsDir)) {
        copyFile(file, path.join('assets', path.relative(assetsDir, file)))
      }
    }

    // Locale dictionaries (kept with the bundle like the dsh Host serves them).
    const localeDir = path.join(dir, 'locale')
    if (fs.existsSync(localeDir)) {
      for (const file of fs.readdirSync(localeDir)) {
        if (!file.endsWith('.json')) continue
        copyFile(path.join(localeDir, file), path.join('locale', file))
      }
    }

    // SPDX text for the vendored copy.
    const licenseSrc = path.join(dir, 'LICENSE')
    if (!fs.existsSync(licenseSrc)) throw new Error(`${name}: missing LICENSE`)
    const licenseOut = path.join(licensesOut, short, 'LICENSE')
    ensureDir(path.dirname(licenseOut))
    fs.copyFileSync(licenseSrc, licenseOut)

    const bundleBytes = fs.readFileSync(path.join(outDir, 'client.js'))
    const rev = sha256(bundleBytes).slice(0, 12)
    const client = pkg.dsh.client
    const url = `vendor/dsh/plugins/${short}/client.js`
    graphEntries.push({
      id: name,
      url,
      rev,
      ...(client.inject === undefined || client.inject.length === 0 ? {} : { inject: [...client.inject] }),
      ...(client.external === undefined || client.external.length === 0 ? {} : { external: [...client.external] }),
      ...(client.immediately === true ? { immediately: true } : {}),
    })

    manifestPackages.push({
      name,
      version: pkg.version,
      license: 'MIT',
      licenseFile: `LICENSES/${short}/LICENSE`,
      clientBundle: {
        source: `${name}/${bundleRel}`,
        path: url,
        sha256: sha256(bundleBytes),
        bytes: bundleBytes.length,
        rev,
      },
      files: copied,
    })
  }

  // The bootstrap module must be the first graph row: its bundle is the one the
  // page loads before __ModuleLoader__.create() (dsh facade contract).
  const bootstrapId = '@deepseek-ai/dsh-client-modules'
  const bootstrapIndex = graphEntries.findIndex((row) => row.id === bootstrapId)
  if (bootstrapIndex === -1) throw new Error('bootstrap module missing from roster')
  const [bootstrap] = graphEntries.splice(bootstrapIndex, 1)

  // Dependency-first ordering keeps the static page order readable; the module
  // system itself orders arrival through the inject edges.
  const byId = new Map(graphEntries.map((row) => [row.id, row]))
  const ordered = []
  const visited = new Set()
  const visiting = new Set()
  const visit = (row) => {
    if (visited.has(row.id)) return
    // dsh.client inject edges may legitimately form a cycle (conversation <->
    // workspace in the pinned release); the module system only treats cycles in
    // `external` edges as fatal, so break the recursion here and let static
    // page order supply the factories (all bundles register before boot).
    if (visiting.has(row.id)) return
    visiting.add(row.id)
    for (const dep of row.inject ?? []) {
      const depRow = byId.get(dep)
      if (depRow !== undefined) visit(depRow)
    }
    visiting.delete(row.id)
    visited.add(row.id)
    ordered.push(row)
  }
  for (const row of graphEntries) visit(row)
  const entries = [bootstrap, ...ordered]

  // One batch per row, each pointing at that package's byte-vendored bundle.
  // dsh's Host groups rows into concatenated combos to cut request count; Pharos
  // ships per-package files instead (dsh's documented one-resource fallback for
  // every package) so each bundle exists exactly once on disk. The bootstrap row
  // is already a <script> in workspace.html; the module system loads the rest as
  // classic scripts on demand, which works under both http: and file:.
  const batches = entries.map((row) => ({
    phase: row.id === bootstrap.id ? 'bootstrap' : 'application',
    url: row.url,
    rev: row.rev,
    entries: [row.id],
  }))

  const graph = {
    rev: sha256(JSON.stringify({ entries, batches })).slice(0, 12),
    release: { version: PINNED_VERSION, commit: RELEASE_COMMIT },
    entries,
    batches,
  }

  const banner = `/*!
 * Pharos web boot graph — generated by apps/web/dsh-session-build/scripts/vendor-dsh.mjs.
 * Lists the vendored DeepSeek Harness 0.2.2-rc.1 client bundles (MIT) that the
 * Pharos Sessions-tab center pane boots. Do not edit by hand; re-run
 * \`npm run vendor:dsh\` instead. See apps/web/vendor/dsh/MANIFEST.json.
 */
`
  fs.writeFileSync(
    path.join(vendorDir, 'boot-graph.js'),
    `${banner}globalThis["__DSH_BOOT__"] = ${JSON.stringify(graph)};\n`,
  )

  // Queue facade, shipped as an external file because workspace.html keeps its
  // CSP without 'unsafe-inline' (dsh injects it inline on its own host).
  fs.copyFileSync(path.join(here, 'templates', 'boot-facade.js'), path.join(vendorDir, 'boot-facade.js'))

  writeJson(path.join(vendorDir, 'MANIFEST.json'), {
    generatedBy: 'apps/web/dsh-session-build/scripts/vendor-dsh.mjs',
    pinnedVersion: PINNED_VERSION,
    releaseCommit: RELEASE_COMMIT,
    source: 'installed @deepseek-ai/dsh 0.2.2-rc.1 client bundles (byte-identical to the published MIT npm packages)',
    upstream: 'https://github.com/deepseek-ai/deepseek-harness',
    license: 'MIT (Copyright (c) 2026 DeepSeek) — see LICENSES/ and THIRD_PARTY_NOTICES.md',
    excluded: [...EXCLUDED],
    shellLibraries: [...SHELL_LIBRARIES],
    packages: manifestPackages,
  })

  console.log(`vendor:dsh wrote ${String(entries.length)} graph rows, ${String(batches.length)} batches`)
  console.log(`vendor:dsh -> ${path.relative(repoRoot, vendorDir)}`)
}

main()
