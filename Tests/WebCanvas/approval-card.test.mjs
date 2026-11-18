import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import vm from 'node:vm';

const canvas = name => new URL(`../../Sources/Pharos/Resources/WebCanvas/${name}`, import.meta.url);
const source = await readFile(canvas('dsh-stream.js'), 'utf8');
const css = await readFile(canvas('dsh-stream.css'), 'utf8');

// Minimal DOM good enough to boot the stream IIFE and inspect the rendered
// approval card. It is deliberately not a browser: no layout is tested, only
// the text/structure that the card exposes (plus the CSS contract for the
// one-line truncation/expansion).
function element(tag = 'div') {
  const children = [];
  const attributes = new Map();
  const classes = new Set();
  const listeners = new Map();
  let text = '';
  const node = {
    tagName: tag.toUpperCase(),
    children,
    dataset: {},
    style: { setProperty() {} },
    hidden: false,
    open: false,
    id: '',
    title: '',
    type: '',
    value: '',
    disabled: false,
    scrollHeight: 0,
    scrollTop: 0,
    clientHeight: 0,
    offsetHeight: 0,
    classList: {
      add: (...names) => names.forEach(name => classes.add(name)),
      remove: (...names) => names.forEach(name => classes.delete(name)),
      toggle: (name, force) => {
        const next = force === undefined ? !classes.has(name) : Boolean(force);
        if (next) classes.add(name); else classes.delete(name);
        return next;
      },
      contains: name => classes.has(name)
    },
    append: (...items) => { for (const item of items) children.push(item); },
    prepend: (...items) => { children.unshift(...items); },
    replaceChildren: (...items) => { children.length = 0; node.append(...items); },
    setAttribute: (key, value) => attributes.set(key, String(value)),
    getAttribute: key => (attributes.has(key) ? attributes.get(key) : null),
    removeAttribute: key => attributes.delete(key),
    addEventListener: (type, handler) => {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(handler);
    },
    removeEventListener: () => {},
    focus: () => {},
    blur: () => {},
    remove: () => {},
    click: () => { for (const fn of listeners.get('click') ?? []) fn({ target: node }); },
    scrollTo: () => {},
    requestSubmit: () => {},
    contains: child => children.includes(child) || children.some(entry => entry?.contains?.(child)),
    getBoundingClientRect: () => ({ width: 0, height: 0, top: 0, right: 0, bottom: 0, left: 0 }),
    closest: () => null,
    querySelector(selector) { return node.querySelectorAll(selector)[0] ?? null; },
    querySelectorAll(selector) {
      const wanted = String(selector).split('.').filter(Boolean);
      const found = [];
      const visit = current => {
        for (const child of current.children ?? []) {
          if (wanted.every(name => child.classList?.contains(name))) found.push(child);
          visit(child);
        }
      };
      visit(node);
      return found;
    }
  };
  Object.defineProperty(node, 'className', {
    get: () => [...classes].join(' '),
    set: value => {
      classes.clear();
      String(value).split(/\s+/).filter(Boolean).forEach(name => classes.add(name));
    }
  });
  Object.defineProperty(node, 'textContent', {
    get: () => text + children.map(child => child?.textContent ?? '').join(''),
    set: value => { text = value == null ? '' : String(value); children.length = 0; }
  });
  Object.defineProperty(node, 'innerText', { get: () => node.textContent });
  return node;
}

function boot() {
  const stream = element('div');
  stream.id = 'session-stream';
  stream.closest = () => stream;
  const container = element('div');
  container.id = 'stream-container';
  container.closest = () => stream;
  const nodes = new Map([['stream-container', container]]);
  const documentElement = element('html');
  documentElement.lang = 'en';
  const document = {
    documentElement,
    activeElement: null,
    getElementById(id) {
      if (!nodes.has(id)) {
        const created = element();
        created.id = id;
        nodes.set(id, created);
      }
      return nodes.get(id);
    },
    createElement: tag => element(tag),
    createElementNS: (_namespace, tag) => element(tag),
    querySelector: () => null,
    querySelectorAll: () => [],
    addEventListener() {},
    dispatchEvent() {}
  };
  const markdownit = () => ({
    renderer: { rules: {} },
    utils: { escapeHtml: value => String(value) },
    render: value => String(value ?? '')
  });
  const events = [];
  const window = {
    markdownit,
    pharosTransport: { dispatch() {} },
    addEventListener() {},
    dispatchEvent: event => { events.push(event); }
  };
  vm.runInNewContext(source, {
    window, document, navigator: { language: 'en-US' },
    crypto: { randomUUID: () => 'test-uuid' },
    CustomEvent: globalThis.CustomEvent ?? class CustomEvent { constructor(type, init = {}) { this.type = type; this.detail = init.detail; } },
    setTimeout, clearTimeout, queueMicrotask
  });
  return { window, document, slot: nodes.get('live-approval-slot'), queueDock: nodes.get('dsh-queue-dock'), events };
}

function collapse(value) {
  return String(value).replace(/\s+/g, ' ').trim();
}

function renderApproval(harness, approval) {
  harness.window.pharosAPI.setApproval(approval, [], null);
  assert.equal(harness.slot.children.length, 1, 'one approval card is rendered');
  return harness.slot.children[0];
}

const displayReason = {
  en: 'Allow this operation with danger-full-access permissions: The task requires installing a copy of the finished CLI to /tmp/pharos-dsh-real-install/keyring-lite.py, which is outside the workspace sandbox.',
  zh: '允许本次操作使用 danger-full-access 权限：任务需要将完成的 CLI 副本安装到 /tmp/pharos-dsh-real-install/keyring-lite.py，该路径在工作区沙箱之外。',
  ja: 'danger-full-access 権限でこの操作を許可します：完成した CLI のコピーを /tmp/pharos-dsh-real-install/keyring-lite.py にインストールする必要があります。',
  es: 'Permitir esta operación con permisos danger-full-access: hay que instalar la copia del CLI en /tmp/pharos-dsh-real-install/keyring-lite.py.',
  fr: 'Autoriser cette opération avec les permissions danger-full-access : il faut installer la copie du CLI dans /tmp/pharos-dsh-real-install/keyring-lite.py.',
  de: 'Diesen Vorgang mit danger-full-access-Berechtigungen zulassen: Die fertige CLI muss nach /tmp/pharos-dsh-real-install/keyring-lite.py installiert werden.',
  ru: 'Разрешить эту операцию с правами danger-full-access: нужно установить копию CLI в /tmp/pharos-dsh-real-install/keyring-lite.py.',
  pt: 'Permitir esta operação com permissões danger-full-access: é preciso instalar a cópia da CLI em /tmp/pharos-dsh-real-install/keyring-lite.py.'
};

// Shape of the live r5 approval (pharos-live-r5/dsh-approval-card-light.png):
// toolPermission/bash with a displayReason map plus agent/call/client ids and
// no command. The bug rendered the whole params object here.
const liveApproval = {
  approvalId: 'approval-33c1a195',
  sessionId: 'session-a00e0d8d-2153-47fb-9501-6874726ce02c',
  state: 'pending',
  kind: {
    type: 'toolPermission',
    toolName: 'bash',
    params: {
      agentId: 'session-a00e0d8d-2153-47fb-9501-6874726ce02c',
      callId: 'call_b5e9197e31fb44859c730818',
      clientId: '2a4fb52e-246f-48a8-8b91-17444cefc01f',
      eventId: 'd6a25810-6a0b-468d-bac2-79170142a018',
      toolName: 'bash',
      reason: 'escalate sandbox to danger-full-access: The task requires installing a copy of the finished CLI to /tmp/pharos-dsh-real-install/keyring-lite.py, which is outside the workspace sandbox.',
      displayReason
    }
  }
};

const longCommand = 'install -D -m 0755 keyring_lite.py /tmp/pharos-dsh-real-install/keyring-lite.py && ls -l /tmp/pharos-dsh-real-install/keyring-lite.py';

test('live-shaped dsh approval shows tool name + localized reason, never raw params', () => {
  const harness = boot();
  const presentation = harness.window.pharosAPI.approvalPresentation(liveApproval);
  assert.equal(presentation.toolName, 'bash');
  assert.equal(presentation.reason, collapse(displayReason.en));
  assert.equal(presentation.command, null, 'the live approval has no command to extract');
  assert.doesNotMatch(presentation.reason, /\n/, 'the reason is one line');

  const card = renderApproval(harness, liveApproval);
  assert.ok(card.classList.contains('dsh-approval-card'));
  assert.equal(card.querySelector('.approval-strip').textContent, 'Waiting for approval');
  assert.equal(card.querySelector('.approval-tool-name').textContent, 'bash');
  assert.equal(card.querySelector('.approval-title').textContent, collapse(displayReason.en));
  assert.equal(card.querySelector('.approval-command'), null, 'no command line when no command exists');

  const text = card.textContent;
  for (const leak of ['agentId', 'callId', 'clientId', 'eventId', 'displayReason', '"en":', '{', '}']) {
    assert.ok(!text.includes(leak), `card text must not contain ${JSON.stringify(leak)}`);
  }
});

test('reason follows the document UI language, then its primary subtag', () => {
  const harness = boot();
  const presentation = () => harness.window.pharosAPI.approvalPresentation(liveApproval);

  harness.document.documentElement.lang = 'zh';
  assert.equal(presentation().reason, collapse(displayReason.zh));

  harness.document.documentElement.lang = 'fr-CA';
  assert.equal(presentation().reason, collapse(displayReason.fr), 'primary subtag fallback fr-CA -> fr');

  harness.document.documentElement.lang = 'ko';
  assert.equal(presentation().reason, collapse(displayReason.en), 'unknown language falls back to en');

  harness.document.documentElement.lang = 'en';
  assert.equal(presentation().reason, collapse(displayReason.en));

  const card = renderApproval(harness, liveApproval);
  assert.equal(card.querySelector('.approval-title').textContent, collapse(displayReason.en));
});

test('plain reason strings are used and whitespace-collapsed; objects are never stringified', () => {
  const harness = boot();
  const presentation = approval => harness.window.pharosAPI.approvalPresentation(approval);

  assert.equal(
    presentation({ kind: { type: 'toolPermission', toolName: 'bash', params: { reason: '  line one\n\tline   two  ' } } }).reason,
    'line one line two'
  );
  assert.equal(
    presentation({ kind: { type: 'toolPermission', toolName: 'bash', params: { reason: null }, explanation: 'why it stopped' } }).reason,
    'why it stopped'
  );
  // An object is never serialized into the reason slot.
  const objectReason = presentation({ kind: { type: 'toolPermission', toolName: 'bash', params: { reason: { nested: 'x' }, displayReason: {} } } });
  assert.equal(objectReason.reason, '');
  assert.equal(objectReason.command, null);

  const card = renderApproval(harness, { kind: { type: 'toolPermission', toolName: 'bash', params: { reason: 'one\n two' } } });
  assert.equal(card.querySelector('.approval-title').textContent, 'one two');
  assert.ok(!card.textContent.includes('[object Object]'));
});

test('command is extracted and rendered as one truncated line that expands to the full text', () => {
  const harness = boot();
  const approval = { kind: { type: 'toolPermission', toolName: 'bash', params: { command: longCommand } } };
  const presentation = harness.window.pharosAPI.approvalPresentation(approval);
  assert.equal(presentation.command, longCommand);

  const card = renderApproval(harness, approval);
  const details = card.querySelector('.approval-command-details');
  assert.ok(details, 'the command line is an expandable <details>');
  assert.equal(details.open, false, 'collapsed by default');
  const line = card.querySelector('.approval-command');
  assert.equal(line.textContent, longCommand, 'the collapsed line carries the full command text');
  assert.equal(line.title, longCommand);
  assert.equal(card.querySelector('.approval-command-full').textContent, longCommand, 'expandable content contains the full command');

  // The one-line truncation and expanded full text are a CSS contract: the
  // collapsed `.approval-command` ellipsizes, `.approval-command-full` wraps.
  assert.match(css, /\.approval-command\s*\{[^}]*white-space:\s*nowrap[^}]*text-overflow:\s*ellipsis/);
  assert.match(css, /\.approval-command-full\s*\{[^}]*white-space:\s*pre-wrap/);
  assert.match(css, /\.approval-command-details\[open\]/, 'expanded state has its own styling');

  details.open = true;
  assert.equal(details.open, true, 'details can be expanded');
  assert.equal(card.querySelector('.approval-command-full').textContent, longCommand);
});

test('command extraction covers arguments.command, kind.command and target aliases (reason never becomes the command)', () => {
  const harness = boot();
  const presentation = approval => harness.window.pharosAPI.approvalPresentation(approval);

  assert.equal(presentation({ kind: { toolName: 'bash', params: { arguments: { command: 'echo hi' } } } }).command, 'echo hi');
  assert.equal(presentation({ kind: { toolName: 'bash', command: 'npm test' } }).command, 'npm test');
  assert.equal(presentation({ kind: { toolName: 'write', params: { file: '/tmp/out.py' } } }).command, '/tmp/out.py');
  // Reason/displayReason are text, not commands.
  const noCommand = presentation({ kind: { toolName: 'bash', params: { reason: 'rm -rf /tmp/x', displayReason: { en: 'rm -rf /tmp/x' } } } });
  assert.equal(noCommand.command, null);
  assert.equal(noCommand.reason, 'rm -rf /tmp/x');
  // Non-string command values are ignored instead of being stringified.
  assert.equal(presentation({ kind: { toolName: 'bash', params: { command: { script: 'x' } } } }).command, null);
});

test('an approval with neither reason nor command still renders the tool name and strip without dumping params', () => {
  const harness = boot();
  const approval = {
    kind: {
      type: 'toolPermission',
      toolName: 'bash',
      params: { agentId: 'session-x', callId: 'call-x', clientId: 'client-x' }
    }
  };
  const presentation = harness.window.pharosAPI.approvalPresentation(approval);
  assert.deepEqual({ ...presentation }, { toolName: 'bash', reason: '', command: null });

  const card = renderApproval(harness, approval);
  assert.equal(card.querySelector('.approval-strip').textContent, 'Waiting for approval');
  assert.equal(card.querySelector('.approval-tool-name').textContent, 'bash');
  assert.equal(card.querySelector('.approval-command'), null);
  const text = card.textContent;
  for (const leak of ['agentId', 'callId', 'clientId', '{', '}']) {
    assert.ok(!text.includes(leak), `card text must not contain ${JSON.stringify(leak)}`);
  }
});

test('dsh-stream setQueue renders moveUp and moveDown reorder buttons with boundary disabled states', () => {
  const harness = boot();
  harness.window.pharosAPI.setQueue([
    { id: 'q1', text: 'First item' },
    { id: 'q2', text: 'Second item' }
  ], { running: true });
  harness.queueDock.querySelector('.dsh-queue-header')?.click();
  const rows = harness.queueDock.querySelectorAll('.dsh-queue-row');
  assert.equal(rows.length, 2);
  const upBtns = harness.queueDock.querySelectorAll('.dsh-queue-action').filter(b => b.dataset.queueAction === 'moveUp');
  const downBtns = harness.queueDock.querySelectorAll('.dsh-queue-action').filter(b => b.dataset.queueAction === 'moveDown');
  assert.equal(upBtns.length, 2);
  assert.equal(downBtns.length, 2);
  assert.equal(upBtns[0].disabled, true, 'first row moveUp disabled');
  assert.equal(upBtns[1].disabled, false, 'second row moveUp enabled');
  assert.equal(downBtns[0].disabled, false, 'first row moveDown enabled');
  assert.equal(downBtns[1].disabled, true, 'last row moveDown disabled');

  upBtns[1].click();
  assert.equal(harness.events.at(-1).type, 'pharos-queue');
  assert.deepEqual({ ...harness.events.at(-1).detail }, { action: 'moveUp', id: 'q2', text: undefined });
});

test('stale question is read-only and can be explicitly dismissed', () => {
  const harness = boot();
  const calls = [];
  harness.window.pharosTransport.dispatch = (action, payload) => calls.push({ action, payload });
  harness.window.pharosAPI.setApproval(null, [], null, { requestId: 'q1', sessionId: 's1', answerable: false, questions: [] }, []);
  const button = harness.slot.querySelector('.dsh-question-action');
  assert.equal(button.textContent, 'Dismiss');
  button.click();
  assert.equal(calls[0].action, 'dismissStaleQuestion');
  assert.equal(calls[0].payload.requestId, 'q1');
});

test('typed ACP numbers render with the provider bounds', () => {
  const harness = boot();
  harness.window.pharosAPI.setApproval(null, [], null, {
    requestId: 'q-number', sessionId: 's1', answerable: true,
    questions: [{ id: 'count', prompt: 'Count', options: [], allowFreeText: true,
      valueSchema: { type: 'integer', minimum: 2, maximum: 8 } }]
  }, []);
  const field = harness.slot.querySelector('.dsh-question-field');
  assert.equal(field.tagName, 'INPUT');
  assert.equal(field.type, 'number');
  assert.equal(field.min, '2');
  assert.equal(field.max, '8');
  assert.equal(field.step, '1');
});

test('conditional form reveals only active fields and skips hidden defaults', () => {
  const harness = boot();
  harness.window.pharosAPI.setApproval(null, [], null, {
    requestId: 'q-condition', sessionId: 's1', answerable: true,
    questions: [
      { id: 'confirm', prompt: 'Continue?', required: true, options: [{id:'true',label:'Yes'},{id:'false',label:'No'}], valueSchema: {type:'boolean'} },
      { id: 'hidden', prompt: 'Hidden', valueSchema: {type:'string', default:'seed', 'x-pharos-hidden':true} },
      { id: 'reason', prompt: 'Why not?', required: true, options:[], allowFreeText:true, valueSchema: {type:'string', 'x-pharos-when':[{key:'confirm',op:'eq',value:false}]} }
    ]
  }, []);
  assert.equal(harness.slot.querySelector('.dsh-question-title').textContent, 'Continue?');
  const buttons = harness.slot.querySelectorAll('.dsh-question-option');
  buttons[1].click();
  harness.slot.querySelector('.primary').click();
  assert.equal(harness.slot.querySelector('.dsh-question-title').textContent, 'Why not?');
});

test('conditional form omits inactive answers on submission', () => {
  const harness = boot();
  const calls = [];
  harness.window.pharosTransport.dispatch = (action, payload) => calls.push({action,payload});
  harness.window.pharosAPI.setApproval(null, [], null, {
    requestId:'conditional', sessionId:'s1', answerable:true,
    questions:[
      {id:'confirm',prompt:'Continue?',required:true,options:[{id:'true',label:'Yes'},{id:'false',label:'No'}],valueSchema:{type:'boolean'}},
      {id:'reason',prompt:'Why not?',required:true,options:[],allowFreeText:true,valueSchema:{type:'string','x-pharos-when':[{key:'confirm',op:'eq',value:false}]}},
      {id:'hidden',prompt:'Hidden',valueSchema:{type:'string',default:'seed','x-pharos-hidden':true}}
    ]
  }, []);
  harness.slot.querySelectorAll('.dsh-question-option')[0].click();
  harness.slot.querySelector('.primary').click();
  assert.equal(calls[0].action,'resolveQuestion');
  assert.deepEqual(JSON.parse(JSON.stringify(calls[0].payload.answers)), {confirm:['Yes']});
});

test('webui and packaged dsh-stream assets stay byte-identical (asset_sync)', async () => {
  for (const name of ['dsh-stream.js', 'dsh-stream.css']) {
    const webui = await readFile(new URL(`../../webui/${name}`, import.meta.url));
    const packaged = await readFile(canvas(name));
    assert.ok(webui.equals(packaged), `${name} must be identical in webui/ and Sources/.../WebCanvas/`);
  }
});

test('server question cards remain independent and display instance and directory', () => {
  const harness = boot();
  const questions = [
    {requestId:'first', scope:{kind:'server',providerInstance:'opencode:one',directory:'/one'}, questions:[{id:'a',prompt:'First',options:[]}]},
    {requestId:'second', scope:{kind:'server',providerInstance:'opencode:two',directory:'/two'}, questions:[{id:'b',prompt:'Second',options:[]}]}
  ];
  harness.window.pharosAPI.setServerQuestions(questions);
  const slot = harness.document.getElementById('server-question-slot');
  assert.equal(slot.hidden, false);
  assert.equal(slot.children.length, 2);
  assert.match(slot.children[0].textContent, /opencode:one.*\/one/);
  assert.match(slot.children[1].textContent, /opencode:two.*\/two/);
  const old = slot.children[0];
  harness.window.pharosAPI.setServerQuestions([questions[0]]);
  assert.equal(slot.children[0], old, 'unchanged card preserves the draft');
  harness.window.pharosAPI.setServerQuestions([questions[0]], {first:1});
  assert.notEqual(slot.children[0], old, 'a rejected submission unlocks a fresh retry card');
});
