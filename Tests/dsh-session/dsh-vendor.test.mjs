import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile, stat } from 'node:fs/promises';

// License/manifest gate for the vendored DeepSeek Harness client bundles
// (REPORT §16.3/§16.4, R2.3): every vendored package must be MIT at the pinned
// version, every recorded sha256 must match the committed bytes, and the
// trademark/brand assets and the dsh left sidebar must stay out of the tree.

const root = new URL('../../', import.meta.url);
const vendor = (path) => new URL(`apps/web/vendor/dsh/${path}`, root);
const sha256 = (buffer) => createHash('sha256').update(buffer).digest('hex');

const manifest = JSON.parse(await readFile(vendor('MANIFEST.json'), 'utf8'));

test('manifest pins the dsh release and lists the client plugin set', () => {
  assert.equal(manifest.pinnedVersion, '0.2.2-rc.1');
  assert.equal(manifest.releaseCommit, 'c59d10a');
  assert.match(manifest.upstream, /github\.com\/deepseek-ai\/deepseek-harness/);
  assert.ok(Array.isArray(manifest.packages));
  assert.ok(manifest.packages.length >= 48, `expected >= 48 vendored client plugins, got ${manifest.packages.length}`);
  assert.ok(manifest.packages.some((pkg) => pkg.name === '@deepseek-ai/dsh-client-ui-conversation'));
  assert.ok(manifest.packages.some((pkg) => pkg.name === '@deepseek-ai/dsh-client-ui-chat'));
});

test('every vendored package is MIT at the pinned version', () => {
  for (const pkg of manifest.packages) {
    assert.equal(pkg.license, 'MIT', `${pkg.name} license`);
    assert.equal(pkg.version, '0.2.2-rc.1', `${pkg.name} version`);
    assert.ok(pkg.clientBundle.sha256, `${pkg.name} bundle sha256`);
  }
});

test('left sidebar and DeepSeek brand assets are not vendored', () => {
  const names = new Set(manifest.packages.map((pkg) => pkg.name));
  assert.equal(names.has('@deepseek-ai/dsh-client-ui-sidebar'), false);
  assert.equal(names.has('@deepseek-ai/dsh-client-ui-brand-official'), false);
  assert.deepEqual([...manifest.excluded].sort(), [
    '@deepseek-ai/dsh-client-ui-brand-official',
    '@deepseek-ai/dsh-client-ui-sidebar',
  ]);
});

test('vendored bundle and file bytes match the manifest sha256', async () => {
  for (const pkg of manifest.packages) {
    // Manifest clientBundle.path is `vendor/dsh/...` relative to the old webui
    // root; under apps/web that is `apps/web/vendor/dsh/...`.
    const bundlePath = new URL(`apps/web/${pkg.clientBundle.path}`, root);
    const bundle = await readFile(bundlePath);
    assert.equal(sha256(bundle), pkg.clientBundle.sha256, `${pkg.clientBundle.path} sha256`);
    assert.equal(bundle.length, pkg.clientBundle.bytes, `${pkg.clientBundle.path} size`);
    assert.equal(sha256(bundle).slice(0, 12), pkg.clientBundle.rev, `${pkg.name} rev`);
    for (const file of pkg.files) {
      const bytes = await readFile(vendor(file.path));
      assert.equal(sha256(bytes), file.sha256, `${file.path} sha256`);
      assert.equal(bytes.length, file.bytes, `${file.path} size`);
    }
  }
});

test('every vendored package ships its verbatim MIT license text', async () => {
  for (const pkg of manifest.packages) {
    const text = await readFile(vendor(pkg.licenseFile), 'utf8');
    assert.match(text, /MIT License/, `${pkg.licenseFile} is an MIT text`);
    assert.match(text, /Copyright \(c\) 2026 DeepSeek/, `${pkg.licenseFile} copyright line`);
  }
});

test('the repository THIRD_PARTY notice documents the dsh frontend', async () => {
  const repoNotice = await readFile(new URL('THIRD_PARTY_NOTICES.md', root), 'utf8');
  assert.match(repoNotice, /### DeepSeek Harness \(dsh\) frontend/);
  assert.match(repoNotice, /MIT License\n\nCopyright \(c\) 2026 DeepSeek/);
  assert.match(repoNotice, /github\.com\/deepseek-ai\/deepseek-harness/);
});

test('the vendored tree has no node_modules or source-map leftovers', async () => {
  assert.equal((await stat(vendor('plugins'))).isDirectory(), true);
  const manifestText = await readFile(vendor('MANIFEST.json'), 'utf8');
  assert.equal(manifestText.includes('node_modules'), false);
  assert.equal(manifestText.includes('.map'), false);
});
