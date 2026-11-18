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
  const listeners = new Map();
  const styleProps = new Map();
  const node = {
    tagName: tag.toUpperCase(),
    children,
    classList: classList(),
    dataset: {},
    style: {
      setProperty(k, v) { styleProps.set(k, String(v)); },
      getPropertyValue(k) { return styleProps.get(k) ?? ''; },
      removeProperty(k) { styleProps.delete(k); },
      height: '', left: '', top: '', background: ''
    },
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
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const arr = listeners.get(type);
      if (arr) listeners.set(type, arr.filter(x => x !== fn));
    },
    dispatchEvent(event) {
      for (const fn of listeners.get(event.type) ?? []) fn(event);
    },
    setAttribute(key, value) { attributes[key] = String(value); },
    getAttribute(key) { return Object.hasOwn(attributes, key) ? attributes[key] : null; },
    removeAttribute(key) { delete attributes[key]; },
    focus() {},
    blur() {},
    remove() {},
    closest() { return null; },
    contains(other) { return children.some(child => child === other || child?.contains?.(other)); },
    getBoundingClientRect() { return { width: 120, height: 28, top: 0, right: 120, bottom: 28, left: 0 }; },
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

test('canonical native chat messages render without a Session attachment field', () => {
  const h = boot();
  const conversation = { kind: 'thread', channelId: 'parent', threadId: 'child' };
  h.update(state({ tab: 'channels', conversation, selection: '["thread","parent","child"]',
    messages: [{ id: 'native-chat', conversation, senderId: 'human', senderName: 'Human', text: 'Native canonical message', timestamp: '2026-11-17T20:00:00Z', receipt: 'stored', targetMemberIds: [] }] }));
  const bubble = h.root.querySelector('#chat-stream').children.find(node => node.className === 'gb-message user');
  assert.ok(bubble);
  assert.ok(bubble.children.some(node => node.className === 'gb-receipt' && node.textContent === 'Saved'));
});

test('chat drafts and send completion stay with the captured child after selecting another conversation', async () => {
  const h = boot();
  const a = { kind: 'thread', channelId: 'parent', threadId: 'a' };
  const b = { kind: 'thread', channelId: 'parent', threadId: 'b' };
  const aKey = '["thread","parent","a"]', bKey = '["thread","parent","b"]';
  const chat = (conversation, selection, extra = {}) => state({ tab: 'channels', conversation, selection, messages: [], chatThread: { status: 'open', defaultAssigneeMemberId: null }, ...extra });
  const composer = h.root.querySelector('.gb-composer');
  const input = composer.querySelector('textarea');
  h.update(chat(a, aKey));
  input.value = 'First A draft';
  input.dispatchEvent({ type: 'input' });
  composer.dispatchEvent({ type: 'submit', preventDefault() {} });
  await new Promise(resolve => setImmediate(resolve));
  const sent = h.commands.find(command => command.action === 'send');
  assert.deepEqual(JSON.parse(JSON.stringify(sent.payload.conversation)), a);
  assert.equal(input.value, 'First A draft', 'keep the draft until the backend accepts it');
  input.value = 'Newer A draft';
  input.dispatchEvent({ type: 'input' });
  h.update(chat(b, bKey));
  input.value = 'B draft';
  input.dispatchEvent({ type: 'input' });
  const submissionResults = { [aKey]: { requestID: sent.payload.requestID, accepted: true, conversation: a, messageId: 'saved-a', receipt: 'stored' } };
  h.update(chat(b, bKey, { submissionResults }));
  assert.equal(input.value, 'B draft');
  h.update(chat(a, aKey, { submissionResults }));
  assert.equal(input.value, 'Newer A draft', 'late acceptance cannot clear a newer edit');
  h.update(chat(b, bKey));
  assert.equal(input.value, 'B draft');
});

test('explicit recipient selection is a per-conversation draft and accepted text clears only its original draft', async () => {
  const h = boot();
  const a = { kind: 'thread', channelId: 'parent', threadId: 'a' };
  const b = { kind: 'thread', channelId: 'parent', threadId: 'b' };
  const aKey = '["thread","parent","a"]', bKey = '["thread","parent","b"]';
  const chat = (conversation, selection, extra = {}) => state({ tab: 'channels', conversation, selection, messages: [], chatRecipients: [{ id: 'agent-b', name: 'Reviewer' }], ...extra });
  const composer = h.root.querySelector('.gb-composer');
  const input = composer.querySelector('textarea');
  h.update(chat(a, aKey));
  const recipient = { dataset: { mention: 'agent-b' } };
  h.root.dispatchEvent({ type: 'click', target: { closest: () => recipient } });
  input.value = 'Explicitly selected recipient';
  input.dispatchEvent({ type: 'input' });
  composer.dispatchEvent({ type: 'submit', preventDefault() {} });
  await new Promise(resolve => setImmediate(resolve));
  const sent = h.commands.find(command => command.action === 'send');
  assert.deepEqual(JSON.parse(JSON.stringify(sent.payload.targetMemberIds)), ['agent-b']);
  assert.equal(sent.payload.text, 'Explicitly selected recipient');
  h.update(chat(b, bKey));
  assert.equal(h.root.querySelector('#chat-targets').hidden, true);
  input.value = 'B draft'; input.dispatchEvent({ type: 'input' });
  h.update(chat(b, bKey, { submissionResults: { [aKey]: { requestID: sent.payload.requestID, accepted: true, conversation: a, messageId: 'saved-a' } } }));
  assert.equal(input.value, 'B draft');
  h.update(chat(a, aKey));
  assert.equal(input.value, '');
  assert.equal(h.root.querySelector('#chat-targets').hidden, true);
});

test('a child Thread exposes one assignee control and archived state prevents composing', () => {
  const h = boot();
  const conversation = { kind: 'thread', channelId: 'parent', threadId: 'child' };
  const current = state({ tab: 'channels', selection: '["thread","parent","child"]', conversation, chatThread: { status: 'open', defaultAssigneeMemberId: null }, members: [{ id: 'agent', name: 'Builder', sessionId: 'bound-session' }] });
  h.update(current);
  const controls = h.root.querySelector('#chat-controls');
  const select = controls.children.find(child => child.dataset.action === 'assignThread');
  assert.equal(select.value, '');
  assert.equal(select.children[0].textContent, 'Unassigned');
  assert.equal(select.children[1].value, 'agent');
  h.update({ ...current, chatThread: { status: 'archived', defaultAssigneeMemberId: 'agent' } });
  const input = h.root.querySelector('.gb-composer').querySelector('textarea');
  assert.equal(input.disabled, true);
  assert.equal(controls.children.find(child => child.dataset.action === 'reopenThread').textContent, 'Reopen');
  assert.doesNotMatch(input.placeholder, /Loading/);
});

test('an unconfirmed chat send retains its draft and retry identity until the explicit recipients change', async () => {
  const h = boot();
  const conversation = { kind: 'thread', channelId: 'parent', threadId: 'child' };
  const id = '["thread","parent","child"]';
  const current = state({ tab: 'channels', selection: id, conversation, chatRecipients: [{ id: 'agent', name: 'Builder' }] });
  const composer = h.root.querySelector('.gb-composer');
  const input = composer.querySelector('textarea');
  h.update(current);
  input.value = 'Inspect before retrying'; input.dispatchEvent({ type: 'input' });
  const submit = async () => { composer.dispatchEvent({ type: 'submit', preventDefault() {} }); await new Promise(resolve => setImmediate(resolve)); return h.commands.filter(command => command.action === 'send').at(-1); };
  const first = await submit();
  h.update({ ...current, submissionResults: { [id]: { requestID: first.payload.requestID, accepted: false, conversation } } });
  assert.equal(input.value, 'Inspect before retrying');
  const retry = await submit();
  assert.equal(retry.payload.requestID, first.payload.requestID);
  h.update({ ...current, submissionResults: { [id]: { requestID: retry.payload.requestID, accepted: false, conversation } } });
  const target = { dataset: { mention: 'agent' } };
  h.root.dispatchEvent({ type: 'click', target: { closest: () => target } });
  const changed = await submit();
  assert.notEqual(changed.payload.requestID, first.payload.requestID);
  assert.deepEqual(JSON.parse(JSON.stringify(changed.payload.targetMemberIds)), ['agent']);
});

test('SuperAgent objectives retain their scoped retry identity and never move to the next child', () => {
  const h = boot();
  const a = { kind: 'thread', channelId: 'parent', threadId: 'a' };
  const b = { kind: 'thread', channelId: 'parent', threadId: 'b' };
  const aKey = '["thread","parent","a"]', bKey = '["thread","parent","b"]';
  const chat = (conversation, selection, extra = {}) => state({ tab: 'channels', conversation, selection, chatSuperAgent: { mode: 'builtin', memberId: 'agent' }, ...extra });
  const objective = text => h.root.dispatchEvent({ type: 'input', target: { dataset: { action: 'superAgentObjective' }, value: text } });
  const dispatch = () => { const button = { dataset: { action: 'dispatchSuperAgent' } }; h.root.dispatchEvent({ type: 'click', target: { closest: () => button } }); };
  h.update(chat(a, aKey)); objective('A objective'); dispatch();
  const first = h.commands.find(command => command.action === 'dispatchSuperAgent');
  assert.ok(first.payload.idempotencyKey);
  assert.equal(first.payload.maxAutomaticDeliveries, 6);
  assert.equal('maxRounds' in first.payload, false);
  h.update(chat(a, aKey, { superAgentSubmissionResults: { [aKey]: { requestID: first.payload.idempotencyKey, accepted: false, conversation: a } } }));
  dispatch();
  const retried = h.commands.filter(command => command.action === 'dispatchSuperAgent');
  assert.equal(retried.length, 2);
  assert.equal(retried[1].payload.idempotencyKey, first.payload.idempotencyKey);
  h.update(chat(b, bKey)); dispatch();
  assert.equal(h.commands.filter(command => command.action === 'dispatchSuperAgent').length, 2);
  h.update(chat(a, aKey)); objective('Newer A objective');
  h.update(chat(a, aKey, { superAgentSubmissionResults: { [aKey]: { requestID: first.payload.idempotencyKey, accepted: true, conversation: a } } }));
  dispatch();
  const newer = h.commands.filter(command => command.action === 'dispatchSuperAgent').at(-1);
  assert.equal(newer.payload.objective, 'Newer A objective');
  assert.notEqual(newer.payload.idempotencyKey, first.payload.idempotencyKey);
});

function boot() {
  const root = element();
  const detached = [];
  const commands = [];
  const windowListeners = new Map();
  let nextUUID = 0;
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
      mount: host => ({ update() {}, detach() { detached.push(host); }, spin() {} })
    },
    pharosTransport: { dispatch: (action, payload) => commands.push({ action, payload }), start() {} },
    pharosAPI: noopRenderers,
    addEventListener: (type, listener) => windowListeners.set(type, listener)
  };
  vm.runInNewContext(source, {
    window, document, crypto: { randomUUID: () => `test-uuid-${++nextUUID}` },
    setTimeout, clearTimeout, queueMicrotask, innerWidth: 1200, innerHeight: 800
  });
  // The reference HTML starts with the details panel closed; the avatar editor
  // is hidden until opened. Mirror that so update() does not render either.
  root.querySelector('.gb-app').classList.add('gb-no-details');
  root.querySelector('.gb-avatar-editor').hidden = true;
  return {
    window,
    root,
    detached,
    commands,
    emit: (type, detail) => windowListeners.get(type)?.({ detail }),
    chat: root.querySelector('.gb-chat'),
    hero: root.querySelector('#dsh-composer-hero'),
    update: state => window.pharosWorkspace.update(state)
  };
}

test('durable queued messages cannot be steered without an atomic server operation', () => {
  const harness = boot();
  const session = state({ activity: 'working', sessionQueue: [{ itemId: 'q1', text: 'follow up' }] });
  harness.update(session);
  harness.emit('pharos-queue', { action: 'steer', id: 'q1' });
  assert.equal(harness.commands.some(command => command.action === 'send'), false);
  assert.equal(harness.commands.some(command => command.action === 'deleteSessionQueueItem'), false);
});

test('uncertain queued items require an explicit reconciliation action', () => {
  const harness = boot();
  harness.update(state({ activity: 'idle', sessionQueue: [{ itemId: 'q1', text: 'follow up', state: 'uncertain' }] }));
  harness.emit('pharos-queue', { action: 'remove', id: 'q1' });
  assert.equal(harness.commands.some(command => command.action === 'deleteSessionQueueItem'), false);
  harness.emit('pharos-queue', { action: 'retry', id: 'q1' });
  assert.equal(harness.commands.find(command => command.action === 'reconcileSessionQueueItem')?.payload.resolution, 'retry');
});

test('rebuilding channel details detaches old member avatars', () => {
  const harness = boot();
  harness.root.querySelector('.gb-app').classList.remove('gb-no-details');
  const channel = state({ tab: 'channels', selection: 't', members: [{ id: 'agent', name: 'Agent' }] });
  harness.update(channel);
  const before = harness.detached.length;
  harness.update({ ...channel, members: [{ id: 'agent', name: 'Agent', status: 'working' }] });
  assert.ok(harness.detached.length > before, 'replaced member avatar driver is stopped');
});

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
    channelBindings: [],
    channelBindingCandidates: [],
    canBindChannelSession: false,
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
  assertLayout(harness, state({ tab: 'channels' }), { hero: false, label: 'channels tab' });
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
  for (const name of ['blob-avatar.js', 'blob-avatar-mount.js', 'pharos-layout.css', 'workspace.js', 'transport.js', 'workspace.html', 'workspace.css', 'dsh-stream.css']) {
    const webui = await readFile(new URL(`../../webui/${name}`, import.meta.url));
    const packaged = await readFile(canvas(name));
    assert.ok(webui.equals(packaged), `${name} must be identical in webui/ and Sources/.../WebCanvas/`);
  }
});

test('Channels stack all member blobs with hover sweep reveal and WeChat 2x2 narrow grid', () => {
  const harness = boot();
  const fourMembers = ['a', 'b', 'c', 'd'].map(id => ({ id, name: id, identity: { shape: 'circle', color: 'purple' } }));
  const sixMembers = ['a', 'b', 'c', 'd', 'e', 'f'].map(id => ({ id, name: id, identity: { shape: 'circle', color: 'green' } }));

  harness.update(state({
    tab: 'channels',
    selection: 't1',
    rows: [
      { id: 't1', title: 'Quad', subtitle: '4 members', identity: { shape: 'circle', color: 'blue' }, members: fourMembers },
      { id: 't2', title: 'Family', subtitle: '6 members', identity: { shape: 'circle', color: 'orange' }, members: sixMembers }
    ]
  }));

  const botList = harness.root.querySelector('.gb-bot-list');
  assert.equal(botList.children.length, 2);

  // Quad row: narrow grid has 4 member tiles and no '…' overflow dot.
  const quadButton = botList.children[0].children[0];
  const quadGrid = quadButton.children[0];
  assert.equal(quadGrid.children.length, 4);
  assert.equal(quadGrid.children.some(c => c.className === 'channel-grid-overflow'), false);

  // Family row: narrow grid has 3 member tiles + '…' (total 4), expanded stack has all 6 members.
  const familyRow = botList.children[1];
  const familyGrid = familyRow.children[0].children[0];
  assert.equal(familyGrid.children.length, 4);
  assert.equal(familyGrid.children[3].className, 'channel-grid-overflow');
  assert.equal(familyGrid.children[3].textContent, '…');

  const stack = familyRow.children[1];
  assert.equal(stack.children.length, 6, 'all 6 session blobs stay stacked in the expanded row');
  assert.match(stack.style.getPropertyValue('--stack-overlap'), /^-\d+px$/);

  // Hover + pointer sweep horizontally spreads stacked members and highlights focused member.
  stack.dispatchEvent({ type: 'pointermove', clientX: 60 });
  assert.equal(stack.classList.contains('is-spreading'), true);
  assert.ok(stack.children[0].style.getPropertyValue('--member-shift') !== '');
  assert.ok(stack.children[5].style.getPropertyValue('--member-scale') !== '');

  stack.dispatchEvent({ type: 'pointerleave' });
  assert.equal(stack.classList.contains('is-spreading'), false);
  assert.equal(stack.children[0].style.getPropertyValue('--member-shift'), '');
});

test('Navigation tabs render Sessions, Channels, and Machines with no addProject buttons', () => {
  const harness = boot();
  assert.match(html, /data-tab="sessions"/);
  assert.match(html, /data-tab="channels"/);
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
  assert.equal(harness.root.querySelector('#chat-stream').hidden, true);
  assert.equal(harness.root.querySelector('#empty-stream').hidden, true);
});

test('Sessions render 3-way filter, Archived badge, overflow menu (Delete last after divider), 6s undo toast, and modals', () => {
  const harness = boot();
  assert.match(html, /id="session-archive-filter"/);
  assert.match(html, /data-action="openNewSessionModal"/);
  assert.match(html, /id="session-archive-toast"/);
  assert.match(html, /id="new-session-modal"/);

  const dispatches = [];
  harness.window.pharosTransport.dispatch = (action, payload) => dispatches.push({ action, payload });

  harness.update(state({
    tab: 'sessions',
    selection: 's1',
    sessionArchiveFilter: 'all',
    capabilities: {
      lifecycle: {
        archive: { supported: true },
        restore: { supported: true },
        delete: { supported: true }
      }
    },
    rows: [
      { id: 's1', title: 'Active S1', subtitle: 'codex', archived: false, identity: { shape: 'sphere', color: 'black' } },
      { id: 's2', title: 'Old S2', subtitle: 'dsh', archived: true, identity: { shape: 'sphere', color: 'black' } }
    ]
  }));

  assert.equal(harness.root.querySelector('#session-sidebar-controls').hidden, false);
  assert.equal(harness.root.querySelector('#session-archive-filter [data-filter=all]').getAttribute('aria-pressed'), 'true');
  assert.equal(harness.root.querySelector('#session-archive-filter [data-filter=active]').getAttribute('aria-pressed'), 'false');

  const botList = harness.root.querySelector('.gb-bot-list');
  assert.equal(botList.children.length, 2);

  // s1 active row has Archive quick action + overflow '⋯' button
  const s1Actions = botList.children[0].children[1];
  assert.equal(s1Actions.children[0].dataset.action, 'archiveSession');
  const moreBtn = s1Actions.children[1];
  assert.equal(moreBtn.dataset.action, 'sessionRowMenu');

  // s2 archived row displays Archived badge + Restore quick action
  const s2Copy = botList.children[1].children[0].children[1];
  assert.ok(s2Copy.children.some(c => c.className === 'gb-archived-badge' && c.textContent === 'Archived'));
  assert.equal(botList.children[1].children[1].children[0].dataset.action, 'restoreSession');

  // Clicking '⋯' opens popover menu: Archive session, <hr>, destructive Delete session… last
  harness.root.dispatchEvent({ type: 'click', target: { closest: sel => sel === 'button' ? moreBtn : null } });
  const rowMenu = harness.root.querySelector('#session-row-menu');
  assert.equal(rowMenu.hidden, false);
  assert.equal(rowMenu.children.length, 3);
  assert.equal(rowMenu.children[0].textContent, 'Archive session');
  assert.equal(rowMenu.children[1].className, 'gb-menu-divider');
  assert.equal(rowMenu.children[2].textContent, 'Delete session…');
  assert.equal(rowMenu.children[2].classList.contains('is-destructive'), true);

  // 6s undo toast renders when archivedToast is active
  harness.update(state({ tab: 'sessions', archivedToast: { sessionId: 's1', title: 'Active S1' } }));
  assert.equal(harness.root.querySelector('#session-archive-toast').hidden, false);

  // Lifecycle confirm modals render accurate titles and destructive styling
  harness.update(state({ tab: 'sessions', lifecycleConfirmModal: { kind: 'archive-active', sessionId: 's1', title: 'Active S1' } }));
  assert.equal(harness.root.querySelector('#permission-confirm').hidden, false);
  assert.equal(harness.root.querySelector('#permission-confirm-title').textContent, 'Stop and archive this session?');
  assert.equal(harness.root.querySelector('#permission-confirm [data-action=confirmPermission]').textContent, 'Stop & archive');

  harness.update(state({ tab: 'sessions', lifecycleConfirmModal: { kind: 'delete', sessionId: 's1', title: 'Active S1' } }));
  assert.equal(harness.root.querySelector('#permission-confirm-title').textContent, 'Delete session?');
  const deleteConfirmBtn = harness.root.querySelector('#permission-confirm [data-action=confirmPermission]');
  assert.equal(deleteConfirmBtn.textContent, 'Delete permanently');
  assert.equal(deleteConfirmBtn.classList.contains('is-destructive'), true);

  // New Session modal displays hosts, agents (unavailable disabled), and directory entries
  harness.update(state({
    tab: 'sessions',
    newSessionModal: {
      open: true,
      hosts: [{ hostId: 'local', displayName: 'This Mac', isThisHost: true, reachable: true }],
      selectedHostId: 'local',
      agents: [
        { provider: 'codex', displayName: 'Codex', installed: true, loggedIn: true },
        { provider: 'claude', displayName: 'Claude Code', installed: false, loggedIn: false }
      ],
      selectedProvider: 'codex',
      targetKind: 'directory',
      currentDir: '/Users/dev',
      dirEntries: [{ name: 'pharos', path: '/Users/dev/pharos', isGitRepo: true }],
      permissionPreset: 'safe'
    }
  }));
  assert.equal(harness.root.querySelector('#new-session-modal').hidden, false);
  const modalBody = harness.root.querySelector('#new-session-body');
  const agentSelect = modalBody.children[1].children[1];
  assert.equal(agentSelect.children[0].disabled, false);
  assert.equal(agentSelect.children[1].disabled, true);
  assert.match(agentSelect.children[1].textContent, /not installed/);
});

test('Channel creation renders its title and Sessions without an extra group-kind label', () => {
  const harness = boot();
  harness.update(state({
    tab: 'channels',
    selection: 'group-room',
    channelKindFilter: 'group',
    rows: [
      {
        id: 'group-room',
        title: 'Group Room',
        subtitle: 'Group · 3 members',
        identity: { shape: 'sphere', color: 'black' },
        members: [
          { id: 'human', name: 'Human', identity: { shape: 'sphere', color: 'black' } },
          { id: 'codex@mini', name: 'codex@mini', identity: { shape: 'egg', color: 'blue' } },
          { id: 'claude@air', name: 'claude@air', identity: { shape: 'rounded', color: 'orange' } }
        ]
      }
    ],
    newChannelModal: {
      open: true,
      title: 'release-squad',
      selectedSessionIds: ['s1', 's2'],
      availableSessions: [
        { sessionId: 's1', title: 'Codex Mini', agentType: 'codex', machineId: 'mini', identity: { shape: 'egg', color: 'blue' } },
        { sessionId: 's2', title: 'Claude Air', agentType: 'claude', machineId: 'air', identity: { shape: 'rounded', color: 'orange' } }
      ]
    }
  }));

  assert.equal(harness.root.querySelector('#session-sidebar-controls').hidden, true);
  assert.equal(harness.root.querySelector('#channel-sidebar-controls').hidden, false);

  const modal = harness.root.querySelector('#new-channel-modal');
  assert.equal(modal.hidden, false);
  const body = harness.root.querySelector('#new-channel-body');
  assert.equal(body.children[0].children[0].textContent, 'Title');
  const participantsList = body.children[2];
  assert.equal(participantsList.children.length, 3);
  assert.match(participantsList.children[0].children[1].textContent, /Human \(You\)/);
  assert.equal(participantsList.children[1].getAttribute('aria-pressed'), 'true');
  assert.equal(participantsList.children[2].getAttribute('aria-pressed'), 'true');
});

test('Machines update stale providers and never display unknown quota as zero', () => {
  const harness = boot();
  const machine = state({
    tab: 'machines', selection: 'mini', machineInventoryStale: true,
    machineStaleProviders: ['claude'],
    machineUsage: { providers: [{ id: 'codex', windows: [{ label: '5h', usedPercent: null }] }] }
  });
  harness.update(machine);
  const stream = harness.root.querySelector('#project-stream');
  assert.equal(stream.children[4].children[0].children[1].children[2].textContent, 'Unavailable');
  harness.update({ ...machine, machineStaleProviders: ['codex'] });
  assert.match(stream.children[0].textContent, /codex/);
});

test('Machines stream renders per-machine platform usage cards, stale banner, provenance badges, and session filter pills', () => {
  const harness = boot();
  const futureReset = new Date(Date.now() + 3 * 3600 * 1000 + 120 * 1000).toISOString();
  harness.update(state({
    tab: 'machines',
    selection: 'mini',
    detail: { workspace: 'mini' },
    projectInventoryLoaded: true,
    machineInventoryStale: true,
    machineStaleProviders: ['claude'],
    machineSessionFilter: 'all',
    machineUsage: {
      machineId: 'mini',
      displayName: 'Mac Mini',
      reachable: true,
      systemMetrics: {
        cpuPercent: 42.3,
        gpuPercent: null,
        memoryUsedBytes: 8589934592,
        memoryTotalBytes: 17179869184,
        memoryPercent: 50.0,
        diskUsedBytes: 107374182400,
        diskTotalBytes: 214748364800,
        diskPercent: 50.0,
        sampledAt: '2026-11-15T00:00:00Z'
      },
      providers: [
        {
          id: 'codex',
          name: 'Codex',
          accountLabel: 'Mac Mini · local',
          status: 'connected',
          sessionCount: 2,
          tokensUsed: 42000,
          windows: [{ label: '5h', usedPercent: 64, resetsAt: futureReset }]
        },
        {
          id: 'claude',
          name: 'Claude',
          status: 'not_logged_in',
          sessionCount: 0,
          windows: []
        }
      ]
    },
    projectSessions: [
      { sessionId: 's-live', title: 'Live Task', agentType: 'codex', machineId: 'mini', status: 'working', provenance: 'live', workspacePath: '/repo/a' },
      { sessionId: 'discovered:codex:mini:old-1', title: 'Past Codex', agentType: 'codex', machineId: 'mini', status: 'stopped', provenance: 'discovered', resumeCommand: 'codex resume old-1', workspacePath: '/repo/b' }
    ]
  }));

  const stream = harness.root.querySelector('#project-stream');
  assert.equal(stream.hidden, false);
  // Stale banner, Hardware header + 4-card grid, Platform usage label + grid, sessions header + filter, session list
  assert.equal(stream.children[0].className, 'gb-machine-stale-banner');
  assert.match(stream.children[0].textContent, /claude/);
  const hwHeader = stream.children[1];
  assert.equal(hwHeader.className, 'gb-machine-hw-header');
  assert.equal(hwHeader.children[1].dataset.action, 'refreshMachineUsage');
  const hwGrid = stream.children[2];
  assert.equal(hwGrid.className, 'gb-machine-hw-grid');
  assert.equal(hwGrid.children.length, 4);
  assert.equal(hwGrid.children[0].dataset.metric, 'cpu');
  assert.equal(hwGrid.children[0].children[1].textContent, '42%');
  assert.equal(hwGrid.children[1].dataset.metric, 'gpu');
  assert.equal(hwGrid.children[1].children[1].textContent, 'Unavailable');
  assert.equal(hwGrid.children[2].dataset.metric, 'memory');
  assert.equal(hwGrid.children[2].children[1].textContent, '50%');
  assert.equal(hwGrid.children[3].dataset.metric, 'disk');
  assert.equal(hwGrid.children[3].children[1].textContent, '50%');
  const usageGrid = stream.children[4];
  assert.equal(usageGrid.className, 'gb-machine-usage-grid');
  assert.equal(usageGrid.children.length, 2);
  assert.equal(usageGrid.children[0].dataset.providerId, 'codex');
  assert.equal(usageGrid.children[1].dataset.status, 'not_logged_in');

  const sessionList = stream.children[6];
  assert.equal(sessionList.children.length, 2);
  assert.equal(sessionList.children[0].dataset.provenance, 'live');
  assert.equal(sessionList.children[1].dataset.provenance, 'discovered');
  assert.equal(sessionList.children[1].dataset.resumeCommand, 'codex resume old-1');

  // Filtering to discovered hides live-only row
  harness.update(state({
    tab: 'machines',
    selection: 'mini',
    detail: { workspace: 'mini' },
    projectInventoryLoaded: true,
    machineSessionFilter: 'discovered',
    projectSessions: [
      { sessionId: 's-live', title: 'Live Task', agentType: 'codex', machineId: 'mini', status: 'working', provenance: 'live' },
      { sessionId: 'discovered:codex:mini:old-1', title: 'Past Codex', agentType: 'codex', machineId: 'mini', status: 'stopped', provenance: 'discovered', resumeCommand: 'codex resume old-1' }
    ]
  }));
  assert.equal(stream.children[3].className, 'gb-settings-group');
  assert.equal(stream.children[3].children.length, 1);
  assert.equal(stream.children[3].children[0].dataset.provenance, 'discovered');
});

test('Sessions details renders Worktree Git shipping controls and forwards queue moveUp/moveDown actions', () => {
  const queueSnapshots = [];
  const dispatches = [];
  const winListeners = {};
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
    pharosTransport: {
      dispatch(action, payload) { dispatches.push({ action, payload }); },
      start() {}
    },
    pharosAPI: { ...noopRenderers, setQueue: items => queueSnapshots.push(items) },
    addEventListener(type, fn) { (winListeners[type] ??= []).push(fn); }
  };
  vm.runInNewContext(source, {
    window, document, crypto: { randomUUID: () => 'test-uuid' },
    setTimeout, clearTimeout, queueMicrotask, innerWidth: 1200, innerHeight: 800
  });
  root.querySelector('.gb-avatar-editor').hidden = true;

  window.pharosWorkspace.update(state({
    tab: 'sessions',
    selection: 's1',
    activity: 'working',
    detail: {
      sessionID: 's1',
      agent: 'codex',
      host: 'mini',
      workspace: '/tmp/wt-feat',
      status: 'working',
      models: ['gpt-5']
    },
    sessionQueue: [
      { itemId: 'q-1', text: 'first' },
      { itemId: 'q-2', text: 'second' }
    ],
    sessionGitStatus: {
      isGitRepo: true,
      isLinkedWorktree: true,
      branch: 'feat/wt',
      ahead: 1,
      behind: 0,
      dirty: true,
      stagedCount: 0,
      modifiedCount: 2,
      untrackedCount: 0
    },
    sessionGitResult: {
      kind: 'pr',
      created: false,
      compareUrl: 'https://github.com/o/r/compare/main...feat/wt?expand=1'
    }
  }));

  // Queue hydrated + moveUp dispatches PATCH updateSessionQueueItem
  const plain = value => JSON.parse(JSON.stringify(value));
  assert.deepEqual(plain(queueSnapshots.at(-1)), [{ id: 'q-1', text: 'first', state: 'pending' }, { id: 'q-2', text: 'second', state: 'pending' }]);
  for (const fn of winListeners['pharos-queue'] ?? []) {
    fn({ detail: { id: 'q-2', action: 'moveUp' } });
  }
  assert.deepEqual(plain(queueSnapshots.at(-1)), [{ id: 'q-2', text: 'second', state: 'pending' }, { id: 'q-1', text: 'first', state: 'pending' }]);
  assert.ok(dispatches.some(d => d.action === 'updateSessionQueueItem' && d.payload.itemId === 'q-2' && d.payload.action === 'moveUp'));

  // Details inspector includes Git & Worktree group with Commit, Push, Create PR, Clean Worktree, and compare link
  const detailsContent = root.querySelector('.gb-detail-content');
  const gitLabel = detailsContent.children.find(c => c.textContent === 'Git & Worktree');
  assert.ok(gitLabel, 'Git & Worktree section label rendered');
  const gitGroup = detailsContent.children[detailsContent.children.indexOf(gitLabel) + 1];
  const actionsRow = gitGroup.children.find(c => c.className === 'gb-git-actions');
  assert.equal(actionsRow.children.map(b => b.textContent).join(','), 'Commit,Push,Create PR,Clean Worktree');
  assert.equal(actionsRow.children[3].disabled, true, 'Clean Worktree disabled while dirty');
  const resultRow = gitGroup.children.find(c => c.className === 'gb-git-result');
  assert.equal(resultRow.children[0].href, 'https://github.com/o/r/compare/main...feat/wt?expand=1');
});

test('Channels render Kanban board strip, inline controls, SuperAgent dispatch, Kanban create, and Join Prompt preview', () => {
  const dispatches = [];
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
    pharosTransport: {
      dispatch(action, payload) { dispatches.push({ action, payload }); },
      start() {}
    },
    pharosAPI: { ...noopRenderers, setQueue() {} },
    addEventListener() {}
  };
  vm.runInNewContext(source, {
    window, document, crypto: { randomUUID: () => 'test-uuid' },
    setTimeout, clearTimeout, queueMicrotask, innerWidth: 1200, innerHeight: 800
  });
  root.querySelector('.gb-avatar-editor').hidden = true;

  window.pharosWorkspace.update(state({
    tab: 'channels',
    selection: 't-squad',
    title: 'Squad Room',
    members: [{ id: 'human', nick: 'Human' }, { id: 'codex@mini', nick: 'codex@mini' }],
    messages: [{ id: 'm1', senderId: 'human', senderName: 'Human', text: 'Coordinate launch', timestamp: '2026-11-15T00:00:00Z', attachments: [], receipt: 'delivered' }],
    channelKanbanCards: [
      { cardId: 'c1', channelId: 't-squad', title: 'Approve deploy', status: 'blocked', assigneeMemberId: 'codex@mini', blockerReason: 'Session requires human input' },
      { cardId: 'c2', channelId: 't-squad', title: 'Run smoke tests', status: 'in_progress', assigneeMemberId: 'codex@mini' }
    ],
    channelJoinPrompt: 'Join Pharos channel "t-squad" at http://127.0.0.1:18790'
  }));

  const channelStream = root.querySelector('#chat-stream');
  const strip = channelStream.children.find(c => c.className === 'gb-kanban-strip');
  assert.ok(strip, 'Kanban strip rendered in channel stream');
  assert.deepEqual(strip.children.map(col => col.dataset.column), ['in_progress', 'blocked']);
  const blockedCol = strip.children.find(col => col.dataset.column === 'blocked');
  const blockedCard = blockedCol.children[1];
  assert.equal(blockedCard.dataset.cardId, 'c1');
  assert.ok(blockedCard.children.some(c => c.className === 'gb-kanban-blocker' && c.textContent === 'Session requires human input'));
  const controls = blockedCard.children.find(c => c.className === 'gb-kanban-card-controls');
  assert.equal(controls.children[0].dataset.action, 'kanbanCardStatus');
  assert.equal(controls.children[1].dataset.action, 'deleteKanbanCard');

  const detailsContent = root.querySelector('.gb-detail-content');
  const labels = detailsContent.children.filter(c => c.className === 'gb-settings-label').map(c => c.textContent);
  assert.ok(labels.includes('SuperAgent'));
  assert.ok(labels.includes('Kanban'));
  assert.ok(labels.includes('Join'));
  const joinCode = detailsContent.children.flatMap(c => c.children ?? []).find(c => c.className === 'gb-join-prompt');
  assert.ok(joinCode && joinCode.textContent.includes('t-squad'));
});
