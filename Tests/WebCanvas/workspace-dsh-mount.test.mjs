import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

// HTML/CSP gate for the Sessions-tab mount (REPORT §16.7): the React root is a
// body-level sibling of the Pharos mockup so Pharos's ID-scoped CSS cannot leak
// into the dsh client; every boot script is a classic external script; the CSP
// keeps `file://` loading working without eval/inline script.

const root = new URL('../../', import.meta.url);
const webui = (path) => new URL(`webui/${path}`, root);

const rawHtml = await readFile(webui('workspace.html'), 'utf8');
// Ignore HTML comments: they document the file:// <script type="module"> ban.
const html = rawHtml.replace(/<!--[\s\S]*?-->/g, '');

test('the dsh mount node exists and is outside the Pharos mockup subtree', () => {
  assert.match(html, /<div id="dsh-panes" aria-label="Session conversation"><\/div>/);
  const mockupClose = html.indexOf('<aside id="channel-overflow"');
  const mockupEnd = html.indexOf('</div>', mockupClose);
  const mount = html.indexOf('<div id="dsh-panes"');
  assert.ok(mockupClose !== -1, 'Channel overflow aside present');
  assert.ok(mount > mockupEnd, 'mount node is after the Pharos mockup markup');
  assert.ok(mount > html.indexOf('</main>'), 'mount node is a body-level sibling');
});

test('the dsh boot scripts are classic external scripts in order', () => {
  const expected = [
    'vendor/dsh/boot-facade.js',
    'vendor/dsh/plugins/dsh-client-modules/client.js',
    'vendor/dsh/boot-graph.js',
    'app.js',
  ];
  let previous = -1;
  for (const source of expected) {
    const tag = `<script defer src="${source}"></script>`;
    const at = html.indexOf(tag);
    assert.ok(at > previous, `${source} is loaded after the previous boot script`);
    previous = at;
  }
  assert.equal(/<script[^>]+type="module"/.test(html), false, 'no type="module" (file:// WebKit)');
  assert.equal(/<script>[\s\S]*?<\/script>/.test(html), false, 'no inline script');
  assert.match(html, /<link rel="stylesheet" href="app.css">/);
});

test('the CSP keeps file:// loading without unsafe-eval or inline script', () => {
  const csp = /<meta http-equiv="Content-Security-Policy" content="([^"]+)">/.exec(html);
  assert.ok(csp, 'CSP meta tag present');
  const policy = csp[1];
  assert.match(policy, /script-src 'self' file:;/, 'classic same-origin/file scripts allowed');
  assert.equal(policy.includes("'unsafe-eval'"), false);
  assert.equal(/script-src[^;]*'unsafe-inline'/.test(policy), false);
  assert.match(policy, /font-src 'self' file: data:;/, 'bundled KaTeX/brand fonts allowed');
  assert.match(policy, /style-src 'self' file: 'unsafe-inline';/);
});

test('the shell adaptation only seats the dsh root (no pane restyling)', async () => {
  const css = await readFile(webui('app.css'), 'utf8');
  assert.match(css, /#dsh-panes\{[^}]*position:fixed/);
  assert.match(css, /#dsh-panes \[class\*=_sidebarCol\]/);
  assert.match(css, /#dsh-panes \[class\*=_handle\]/);
  assert.match(css, /#dsh-panes \[class\*=_frame\]\[style\*=grid-template-columns\]/);
});

test('the page globals and mount stay wired into the Vite entry', async () => {
  const app = await readFile(webui('app.js'), 'utf8');
  assert.match(app, /__pharosDshApp/);
  // Phase 3b replaced the Phase 3a empty-session stand-in with the real Pharos
  // Host transport (dsh Host Remote wire over real Pharos HTTP/WS data).
  assert.equal(app.includes('pharos:3a-stub'), false, 'phase 3a data stand-in is gone');
  assert.match(app, /__pharosHostGateway/);
  assert.match(app, /api\/v1\/sessions/);
  assert.match(app, /remote\.mux/);
});
