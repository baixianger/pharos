import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import vm from 'node:vm';

const canvas = name => new URL(`../../Sources/Pharos/Resources/WebCanvas/${name}`, import.meta.url);
const source = await readFile(canvas('workspace.js'), 'utf8');
const html = await readFile(canvas('workspace.html'), 'utf8');

function classList() {
  const values = new Set();
  return {
    add: (...names) => names.forEach(name => values.add(name)),
    remove: (...names) => names.forEach(name => values.delete(name)),
    toggle: (name, force) => {
      const next = force === undefined ? !values.has(name) : force;
      if (next) values.add(name); else values.delete(name);
      return next;
    },
    contains: name => values.has(name)
  };
}

// Generic element good enough for the workspace update path: queries are cached
// per selector so the same node is returned every time (the hero/composer nodes
// are inspected after update), and children are tracked for the few renderers
// that count them. This is deliberately not a browser: layout is not tested,
// only the classes/hidden flags that select the layout.
function element(tag = 'div') {
  const children = [];
  const attributes = {};
  const node = {
    tagName: tag.toUpperCase(),
    children,
    classList: classList(),
    dataset: {},
    style: { setProperty() {}, height: '', left: '', top: '', background: '' },
    attributes,
    hidden: false,
    disabled: false,
    checked: false,
    indeterminate: false,
    value: '',
    textContent: '',
    title: '',
    type: '',
    placeholder: '',
    name: '',
    maxLength: 0,
    selectionStart: 0,
    selectionEnd: 0,
    scrollHeight: 0,
    scrollTop: 0,
    clientHeight: 0,
    parentElement: null,
    _children: new Map(),
    append(...nodes) {
      for (const child of nodes) {
        children.push(child);
        if (child && typeof child === 'object') child.parentElement = node;
      }
    },
    prepend(child) { children.unshift(child); },
    replaceChildren(...nodes) { children.length = 0; node.append(...nodes); },
    querySelector(selector) {
      if (!node._children.has(selector)) node._children.set(selector, element());
      return node._children.get(selector);
    },
    querySelectorAll() { return []; },
    addEventListener() {},
    removeEventListener() {},
    setAttribute(key, value) { attributes[key] = String(value); },
    getAttribute(key) { return Object.hasOwn(attributes, key) ? attributes[key] : null; },
    removeAttribute(key) { delete attributes[key]; },
    focus() {},
    blur() {},
    remove() {},
    closest() { return null; },
    contains() { return false; },
    getBoundingClientRect() { return { width: 0, height: 0, top: 0, right: 0, bottom: 0, left: 0 }; },
    setRangeText() {},
    requestSubmit() {}
  };
  Object.defineProperty(node, 'childElementCount', { get: () => children.length });
  Object.defineProperty(node, 'options', { get: () => children.filter(child => child?.tagName === 'OPTION') });
  return node;
}

const noopRenderers = {
  setTurns() {}, setEmptyLabel() {}, setLiveText() {}, setReasoning() {}, setTools() {},
  setApproval() {}, setProgress() {}, setRunning() {}, setCommandResult() {}, setError() {},
  setTheme() {}, setQueue() {}
};

function boot() {
  const root = element();
  root.id = 'grok-ui-mockup';
  const document = {
    getElementById: id => (id === 'grok-ui-mockup' ? root : element()),
    querySelector: selector => root.querySelector(selector),
    querySelectorAll: () => [],
    createElement: tag => element(tag),
    createTextNode: text => ({ textContent: text }),
    activeElement: null,
    addEventListener() {}
  };
  const window = {
    pharosAvatars: {
      shapes: ['sphere'],
      colors: { black: { light: '#000000', dark: '#ffffff' } },
      palette: () => ({ primary: '#000000', bubble: '#ffffff' }),
      mount: () => ({ update() {}, detach() {}, spin() {} })
    },
    pharosTransport: { dispatch() {}, start() {} },
    pharosAPI: noopRenderers,
    addEventListener() {}
  };
  vm.runInNewContext(source, {
    window, document, crypto: { randomUUID: () => 'test-uuid' },
    setTimeout, clearTimeout, queueMicrotask, innerWidth: 1200, innerHeight: 800
  });
  // The reference HTML starts with the details panel closed; the avatar editor
  // is hidden until opened. Mirror that so update() does not render either.
  root.querySelector('.gb-app').classList.add('gb-no-details');
  root.querySelector('.gb-avatar-editor').hidden = true;
  return {
    window,
    root,
    chat: root.querySelector('.gb-chat'),
    hero: root.querySelector('#dsh-composer-hero'),
    update: state => window.pharosWorkspace.update(state)
  };
}

function state(overrides = {}) {
  return {
    theme: 'light',
    tab: 'sessions',
    selection: 'dsh-session',
    rows: [],
    title: 'dsh session',
    turns: [],
    messages: [],
    goal: null,
    todos: [],
    detail: null,
    identity: { shape: 'sphere', color: 'black' },
    sessionConfiguration: [],
    configurationInFlight: false,
    attachments: [],
    members: [],
    threadBindings: [],
    threadBindingCandidates: [],
    canBindThreadSession: false,
    projectHosts: [],
    projectInventoryLoaded: false,
    projectSessions: [],
    activity: 'idle',
    capabilities: {},
    approval: null,
    pendingApprovals: [],
    answeredApprovals: [],
    question: null,
    pendingQuestions: [],
    answeredQuestions: [],
    hitlCapabilities: [],
    streamingText: '',
    reasoningText: '',
    tools: [],
    error: null,
    commandResult: null,
    submissions: {},
    submissionResults: {},
    inventoryIssues: [],
    ...overrides
  };
}

function assertLayout(harness, value, { hero, label }) {
  harness.update(value);
  assert.equal(harness.chat.classList.contains('is-hero'), hero,
    `${label}: .gb-chat.is-hero must be ${hero}`);
  assert.equal(harness.hero.hidden, !hero,
    `${label}: #dsh-composer-hero hidden must be ${!hero}`);
}

test('selected session with no content uses the empty-state hero', () => {
  const harness = boot();
  assertLayout(harness, state(), { hero: true, label: 'empty selected session' });
  // The hero markup (and its headline) is what the web view renders.
  assert.match(html, /id="dsh-composer-hero" hidden/);
  assert.match(html, /class="dsh-hero-headline">New session</);
});

test('any real session content keeps the normal layout and hides the hero', () => {
  const variants = {
    turns: { turns: [{ turnId: 't1', steps: [] }] },
    streamingText: { streamingText: 'Writing the file…' },
    reasoningText: { reasoningText: 'Thinking about the request' },
    tools: { tools: [{ name: 'Shell', text: '$ ls' }] },
    question: { question: { requestId: 'q1', questions: [] } },
    pendingQuestions: { pendingQuestions: [{ requestId: 'q1' }] },
    answeredQuestions: { answeredQuestions: [{ requestId: 'q0' }] },
    approval: { approval: { approvalId: 'a1', state: 'pending' } },
    pendingApprovals: { pendingApprovals: [{ approvalId: 'a1' }] },
    answeredApprovals: { answeredApprovals: [{ approvalId: 'a0' }] },
    todos: { todos: [{ id: 'todo-1', text: 'Ship it', status: 'pending' }] },
    goal: { goal: { id: 'goal-1', text: 'Finish the task' } },
    messages: { messages: [{ messageId: 'm1', senderId: 'human', text: 'hi', timestamp: '2026-01-01T00:00:00Z', attachments: [] }] }
  };
  const harness = boot();
  for (const [label, overrides] of Object.entries(variants)) {
    assertLayout(harness, state(overrides), { hero: false, label });
  }
});

test('no selected session never shows the hero', () => {
  const harness = boot();
  assertLayout(harness, state({ selection: null }), { hero: false, label: 'no selection' });
  // A non-Session tab never uses the session hero layout.
  assertLayout(harness, state({ tab: 'threads' }), { hero: false, label: 'threads tab' });
});

test('sessionHasContent/sessionIsHero are the helpers update() uses', () => {
  const harness = boot();
  const { sessionHasContent, sessionIsHero } = harness.window.pharosWorkspace;
  assert.equal(sessionHasContent(state()), false);
  assert.equal(sessionHasContent(state({ question: { requestId: 'q' } })), true);
  assert.equal(sessionHasContent(state({ todos: [{ id: 't' }] })), true);
  assert.equal(sessionHasContent(null), false);
  assert.equal(sessionIsHero(state(), true), true);
  assert.equal(sessionIsHero(state(), false), false);
  assert.equal(sessionIsHero(state({ selection: null }), true), false);
  assert.equal(sessionIsHero(state({ approval: { approvalId: 'a' } }), true), false);

  // The exported helper and the observable DOM must agree for every case.
  for (const overrides of [{}, { pendingQuestions: [{ requestId: 'q' }] }, { goal: { text: 'g' } }, { selection: null }]) {
    const value = state(overrides);
    const expected = sessionIsHero(value, value.tab === 'sessions');
    assertLayout(harness, value, { hero: expected, label: 'helper/DOM agreement' });
  }
});

test('webui and packaged WebCanvas assets stay byte-identical (asset_sync)', async () => {
  for (const name of ['workspace.js', 'transport.js', 'workspace.html', 'workspace.css', 'dsh-stream.css']) {
    const webui = await readFile(new URL(`../../webui/${name}`, import.meta.url));
    const packaged = await readFile(canvas(name));
    assert.ok(webui.equals(packaged), `${name} must be identical in webui/ and Sources/.../WebCanvas/`);
  }
});

test('Navigation tabs render Sessions, Threads, and Machines with no addProject buttons', () => {
  const harness = boot();
  assert.match(html, /data-tab="sessions"/);
  assert.match(html, /data-tab="threads"/);
  assert.match(html, /data-tab="machines"/);
  assert.doesNotMatch(html, /data-tab="projects"/);
  assert.doesNotMatch(html, /data-action="addProject"/);

  harness.update(state({
    tab: 'machines',
    selection: 'mac-mini',
    detail: { workspace: 'mac-mini' },
    projectInventoryLoaded: true,
    projectSessions: [{ sessionId: 's1', title: 'Repo session', agentType: 'codex', machineId: 'mac-mini', status: 'idle' }]
  }));
  assert.equal(harness.root.querySelector('#project-stream').hidden, false);
  assert.equal(harness.root.querySelector('#session-stream').hidden, true);
  assert.equal(harness.root.querySelector('#thread-stream').hidden, true);
  assert.equal(harness.root.querySelector('#empty-stream').hidden, true);
});
