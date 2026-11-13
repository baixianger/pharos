import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';

// Static boot-graph gate for the vendored dsh client (REPORT §16.5/§16.7):
// every graph row has a real bundle file, the two scheduling batches cover each
// row exactly once, the application combo really registers every row, and the
// page/JS keeps the `file://` + CSP constraints (classic scripts, no eval).

const root = new URL('../../', import.meta.url);
const webui = (path) => new URL(`webui/${path}`, root);
const sha256 = (buffer) => createHash('sha256').update(buffer).digest('hex');

const graphSource = await readFile(webui('vendor/dsh/boot-graph.js'), 'utf8');
const match = /globalThis\["__DSH_BOOT__"\] = (\{[\s\S]*\});\s*$/.exec(graphSource);
assert.ok(match, 'boot-graph.js assigns globalThis["__DSH_BOOT__"]');
const graph = JSON.parse(match[1]);
const manifest = JSON.parse(await readFile(webui('vendor/dsh/MANIFEST.json'), 'utf8'));

test('boot graph carries the pinned release identity', () => {
  assert.match(graph.rev, /^[0-9a-f]{12}$/);
  assert.deepEqual(graph.release, { version: '0.2.2-rc.1', commit: 'c59d10a' });
  assert.equal(graph.entries.length, manifest.packages.length);
});

test('every graph row is a vendored package with a real bundle file and revision', async () => {
  const manifestNames = new Set(manifest.packages.map((pkg) => pkg.name));
  for (const row of graph.entries) {
    assert.ok(manifestNames.has(row.id), `${row.id} is vendored`);
    assert.match(row.url, /^vendor\/dsh\/plugins\/[a-z0-9-]+\/client\.js$/);
    assert.match(row.rev, /^[0-9a-f]{12}$/);
    const bytes = await readFile(new URL(`webui/${row.url}`, root));
    assert.equal(sha256(bytes).slice(0, 12), row.rev, `${row.url} rev matches bytes`);
  }
});

test('the bootstrap module is a row and the only bootstrap batch entry', () => {
  const modules = graph.entries.find((row) => row.id === '@deepseek-ai/dsh-client-modules');
  assert.ok(modules, 'dsh-client-modules row exists');
  const bootstrap = graph.batches.filter((batch) => batch.phase === 'bootstrap');
  assert.equal(bootstrap.length, 1);
  assert.deepEqual(bootstrap[0].entries, ['@deepseek-ai/dsh-client-modules']);
  assert.equal(modules.url, bootstrap[0].url);
});

test('both batches account for every row exactly once', () => {
  const seen = new Map();
  for (const batch of graph.batches) {
    assert.ok(['bootstrap', 'application'].includes(batch.phase));
    assert.match(batch.rev, /^[0-9a-f]{12}$/);
    assert.ok(batch.entries.length > 0);
    for (const id of batch.entries) {
      assert.equal(seen.has(id), false, `${id} belongs to one batch`);
      seen.set(id, batch);
    }
  }
  assert.equal(seen.size, graph.entries.length);
});

test('each row loads from its own vendored bundle (no duplicate combo bytes)', async () => {
  const byId = new Map(graph.entries.map((row) => [row.id, row]));
  for (const batch of graph.batches) {
    assert.equal(batch.entries.length, 1);
    const row = byId.get(batch.entries[0]);
    assert.equal(batch.url, row.url, `${row.id} batch points at its bundle`);
    assert.equal(batch.rev, row.rev, `${row.id} batch rev matches the row`);
    assert.equal(batch.phase, row.id === '@deepseek-ai/dsh-client-modules' ? 'bootstrap' : 'application');
  }
  // The bundle itself registers the module id expected by the graph row.
  for (const row of graph.entries) {
    const bundle = await readFile(new URL(`webui/${row.url}`, root), 'utf8');
    assert.ok(bundle.includes(`id: "${row.id}"`), `${row.id} bundle registers its id`);
  }
});

test('the dsh left sidebar and brand package stay out of the boot graph', () => {
  const ids = graph.entries.map((row) => row.id);
  assert.equal(ids.includes('@deepseek-ai/dsh-client-ui-sidebar'), false);
  assert.equal(ids.includes('@deepseek-ai/dsh-client-ui-brand-official'), false);
});

test('the built app entry is a classic IIFE without eval/new Function', async () => {
  const app = await readFile(webui('app.js'), 'utf8');
  assert.ok(app.length > 1_000_000, 'app.js is a real bundle');
  assert.equal(app.includes('new Function'), false, 'no new Function (CSP without unsafe-eval)');
  assert.equal(/\beval\s*\(/.test(app), false, 'no eval() in the shipped bundle');
  // Classic bundle: no ES-module `import`/`export` statements at the top level.
  assert.equal(/^\s*import\s/m.test(app), false);
  assert.equal(/^\s*export\s/m.test(app), false);
});
