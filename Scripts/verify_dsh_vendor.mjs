#!/usr/bin/env node
// Verify the complete pinned vendor input, including the boot graph and licenses.
import { createHash } from 'node:crypto'
import { readFile, readdir } from 'node:fs/promises'
import { resolve, relative, sep } from 'node:path'
import assert from 'node:assert/strict'

const root = resolve(process.argv[2] ?? 'apps/web/vendor/dsh')
const load = async (name) => {
  assert.equal(typeof name, 'string')
  const path = resolve(root, name)
  assert.ok(path.startsWith(root + sep), `unsafe vendor path: ${name}`)
  return readFile(path)
}
const manifest = JSON.parse(await load('MANIFEST.json'))
assert.equal(manifest.pinnedVersion, '0.2.2-rc.1')
assert.equal(manifest.releaseCommit, 'c59d10a')
assert.ok(manifest.packages.length >= 48)
const expected = new Set(['MANIFEST.json', 'boot-graph.js', 'boot-facade.js'])
const names = new Set()
for (const pkg of manifest.packages) {
  assert.equal(pkg.version, manifest.pinnedVersion)
  assert.equal(pkg.license, 'MIT')
  assert.ok(!names.has(pkg.name), `duplicate package ${pkg.name}`)
  names.add(pkg.name)
  expected.add(pkg.licenseFile)
  const license = String(await load(pkg.licenseFile))
  assert.match(license, /MIT License/)
  assert.match(license, /Copyright \(c\) 2026 DeepSeek/)
  assert.ok(pkg.files.some((f) => `vendor/dsh/${f.path}` === pkg.clientBundle.path))
  for (const file of pkg.files) {
    assert.ok(!expected.has(file.path), `duplicate file ${file.path}`)
    expected.add(file.path)
    const bytes = await load(file.path)
    assert.equal(bytes.length, file.bytes, file.path)
    assert.equal(createHash('sha256').update(bytes).digest('hex'), file.sha256, file.path)
  }
  const bytes = await load(pkg.clientBundle.path.replace(/^vendor\/dsh\//, ''))
  assert.equal(createHash('sha256').update(bytes).digest('hex'), pkg.clientBundle.sha256)
  assert.equal(bytes.length, pkg.clientBundle.bytes)
  assert.equal(pkg.clientBundle.sha256.slice(0, 12), pkg.clientBundle.rev)
}
assert.ok(!names.has('@deepseek-ai/dsh-client-ui-sidebar'))
assert.ok(!names.has('@deepseek-ai/dsh-client-ui-brand-official'))
const graphText = String(await load('boot-graph.js'))
const graphMatch = /globalThis\["__DSH_BOOT__"\] = (\{[\s\S]*\});\s*$/.exec(graphText)
assert.ok(graphMatch, 'invalid boot graph')
const graph = JSON.parse(graphMatch[1])
assert.deepEqual(graph.release, { version: manifest.pinnedVersion, commit: manifest.releaseCommit })
assert.equal(graph.rev, createHash('sha256').update(JSON.stringify({ entries: graph.entries, batches: graph.batches })).digest('hex').slice(0, 12))
assert.equal(graph.entries.length, names.size)
const graphNames = new Set()
for (const entry of graph.entries) {
  const pkg = manifest.packages.find((p) => p.name === entry.id)
  assert.ok(pkg && !graphNames.has(entry.id), `unexpected graph entry ${entry.id}`)
  graphNames.add(entry.id)
  assert.equal(entry.url, pkg.clientBundle.path)
  assert.equal(entry.rev, pkg.clientBundle.rev)
}
assert.equal(graph.batches.length, graph.entries.length)
for (let i = 0; i < graph.entries.length; i++) {
  assert.equal(graph.batches[i].url, graph.entries[i].url)
  assert.equal(graph.batches[i].rev, graph.entries[i].rev)
  assert.deepEqual(graph.batches[i].entries, [graph.entries[i].id])
}
assert.equal(graph.entries[0].id, '@deepseek-ai/dsh-client-modules')
assert.equal(graph.batches[0].phase, 'bootstrap')
const actual = new Set()
async function walk(dir) {
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const path = resolve(dir, entry.name)
    if (entry.isDirectory()) await walk(path)
    else {
      assert.ok(entry.isFile(), `non-regular vendor entry: ${path}`)
      actual.add(relative(root, path).split(sep).join('/'))
    }
  }
}
await walk(root)
assert.deepEqual([...actual].sort(), [...expected].sort(), 'vendor files differ from manifest')
console.log(`Verified ${names.size} pinned DSH plugins and ${actual.size} vendor files`)
