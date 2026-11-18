import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import vm from 'node:vm';

const script = await readFile(new URL('../../Sources/Pharos/Resources/WebCanvas/transport.js', import.meta.url), 'utf8');

const settle = () => new Promise(resolve => setImmediate(resolve));
const ok = body => ({ ok: true, json: async () => body });
const fail = (status, error, statusText = 'Error') => ({ ok: false, status, statusText, json: async () => ({ error }) });
const jsonBody = call => JSON.parse(call.options.body);
// Values created inside the vm realm have a different Object.prototype.
const plain = value => JSON.parse(JSON.stringify(value));

function boot({ data = {}, respond, open } = {}) {
  const calls = [], snapshots = [], sockets = [];
  const window = { pharosWorkspace: { update: value => snapshots.push(value) }, open };
  class FakeWebSocket {
    constructor(url) { this.url = url; sockets.push(this); queueMicrotask(() => this.onopen?.()); }
  }
  const fetch = async (path, options = {}) => {
    const call = { path, method: options.method || 'GET', options };
    calls.push(call);
    const reply = respond?.(call, { snapshots, calls, data });
    if (reply) return reply;
    const key = `${call.method} ${path}`;
    return ok(key in data ? data[key] : data[path]);
  };
  vm.runInNewContext(script, {
    window, fetch,
    document: { getElementById: () => ({}) },
    matchMedia: () => ({ matches: false }),
    location: { protocol: 'http:', host: 'localhost' },
    WebSocket: FakeWebSocket, URL, encodeURIComponent, setTimeout, clearTimeout
  });
  return { window, calls, snapshots, sockets };
}

function session(id, extra = {}) {
  return { sessionId: id, title: `Session ${id}`, agentType: 'fake', machineId: 'host-a', status: 'idle', ...extra };
}

function config(overrides = {}) {
  return {
    sessionId: 's', supported: true, supportedFields: ['model', 'mode'],
    model: 'gpt-5', mode: 'safe', models: ['gpt-5', 'gpt-6'],
    modes: [{ value: 'safe', name: 'Safe' }, { value: 'yolo', name: 'YOLO' }],
    capabilities: { attachments: true, commands: false, stop: false, revive: false },
    readonly: false, ...overrides
  };
}

function webData(overrides = {}) {
  return Object.assign({
    '/api/v1/sessions': [session('s')],
    '/api/v1/channels': { channels: [] },
    '/api/v1/projects': [],
    '/api/v1/sessions/s/history': [],
    '/api/v1/sessions/s/progress': { goal: null, todos: [] },
    '/api/v1/sessions/s/config': config(),
    '/api/v1/sessions/s/attachments': { attachments: [] },
    '/api/v1/members/human': { memberId: 'human', avatarShape: 'starFlower', avatarColor: 'blue' },
    '/api/v1/approvals?state=pending': { approvals: [] }
  }, overrides);
}

test('native transport forwards actions to WebKit without HTTP', async () => {
  const calls = [];
  const window = { webkit: { messageHandlers: { pharosBridge: { postMessage: value => calls.push(value) } } } };
  vm.runInNewContext(script, { window });
  await window.pharosTransport.dispatch('send', { text: 'hello' });
  await window.pharosTransport.dispatch('sessionConfig', { id: 's', configId: 'model', value: 'gpt-5' });
  await window.pharosTransport.dispatch('cancelled', { approvalId: 'a' });
  assert.equal(calls[0].action, 'send');
  assert.equal(calls[0].payload.text, 'hello');
  assert.equal(calls[1].action, 'sessionConfig');
  assert.equal(calls[2].action, 'cancelled');
});

test('queue enqueue reports rejection to the workspace', async () => {
  const data = webData({ '/api/v1/sessions/s/queue': { items: [] } });
  const { window, snapshots } = boot({ data, respond: call =>
    call.path === '/api/v1/sessions/s/queue' && call.method === 'POST'
      ? fail(503, 'queue unavailable') : null
  });
  window.pharosTransport.start();
  await settle();
  await window.pharosTransport.dispatch('enqueueSessionPrompt', { id: 's', text: 'keep me', requestID: 'queue-1' });
  assert.deepEqual(plain(snapshots.at(-1).submissionResults.s), { requestID: 'queue-1', accepted: false });
});

test('web transport loads session config, session attachments and the persisted human identity', async () => {
  const metadata = { attachmentId: 'att-1', sessionId: 's', filename: 'notes.txt', contentType: 'text/plain', sizeBytes: 5, sha256: 'abc', createdAt: '2026-01-01T00:00:00Z' };
  const data = webData({ '/api/v1/sessions/s/attachments': { attachments: [metadata] } });
  const { window, calls, snapshots } = boot({ data });
  window.pharosTransport.start();
  await settle();
  const state = snapshots.at(-1);

  assert.ok(calls.some(call => call.path === '/api/v1/sessions/s/config' && call.method === 'GET'), 'config is fetched with GET');
  assert.ok(calls.some(call => call.path === '/api/v1/sessions/s/attachments' && call.method === 'GET'), 'session attachments are fetched with GET');
  assert.ok(calls.some(call => call.path === '/api/v1/members/human' && call.method === 'GET'), 'human identity is fetched with GET');

  assert.deepEqual(plain(state.sessionConfiguration), [
    {
      type: 'select', id: 'model', name: 'Model', currentValue: 'gpt-5',
      options: [{ value: 'gpt-5', name: 'gpt-5' }, { value: 'gpt-6', name: 'gpt-6' }], readOnly: false
    },
    {
      type: 'select', id: 'mode', name: 'Mode', currentValue: 'safe',
      options: [{ value: 'safe', name: 'Safe' }, { value: 'yolo', name: 'YOLO' }], readOnly: false
    }
  ]);
  assert.equal(state.detail.model, 'gpt-5');
  assert.equal(state.detail.mode, 'safe');
  assert.deepEqual(plain(state.detail.models), ['gpt-5', 'gpt-6']);
  assert.equal(state.supportsTextAttachments, true, 'capability drives the composer attach menu');
  assert.equal(state.capabilities.attachments, true);
  assert.deepEqual(plain(state.identity), { shape: 'starFlower', color: 'blue' });
  assert.deepEqual(plain(state.rows[0].identity), { shape: 'starFlower', color: 'blue' });
  assert.equal(state.attachments.length, 1);
  assert.equal(state.attachments[0].filename, 'notes.txt');

  await window.pharosTransport.dispatch('send', { id: 's', tab: 'sessions', text: '/goal', requestID: 'r-cmd', files: [] });
  assert.match(snapshots.at(-1).error, /Session commands.*unavailable/);
  assert.equal(calls.filter(call => call.path.endsWith('/messages')).length, 0, 'commands never reach the message route');
});

test('web transport reports an unsupported config view honestly and never invents models', async () => {
  const unsupported = {
    sessionId: 's', supported: false, supportedFields: [], model: null, mode: null, models: [], modes: [],
    capabilities: { attachments: false, commands: false, stop: false, revive: false }, readonly: true
  };
  const data = webData({ '/api/v1/sessions/s/config': unsupported });
  const { window, calls, snapshots } = boot({ data });
  window.pharosTransport.start();
  await settle();
  const state = snapshots.at(-1);
  assert.deepEqual(plain(state.sessionConfiguration), [{ type: 'status', name: 'Configuration unavailable' }]);
  assert.equal(state.detail.model, '');
  assert.equal(state.detail.mode, '');
  assert.deepEqual(state.detail.models, []);
  assert.equal(state.supportsTextAttachments, false);
  assert.equal(state.attachments.length, 0);
  assert.equal(calls.filter(call => call.path === '/api/v1/sessions/s/attachments').length, 0, 'no attachment fetch without the capability');
});

test('web transport renders only the controls a supported config can fill', async () => {
  // A live dsh session advertises its permission mode but has no model list;
  // the Model dropdown must be omitted instead of rendered empty/"Unavailable".
  const modeOnly = {
    sessionId: 's', supported: true, supportedFields: ['mode'],
    model: null, mode: 'safe', models: [],
    modes: [{ value: 'safe', name: 'Safe' }, { value: 'yolo', name: 'YOLO' }],
    capabilities: { attachments: false, commands: false, stop: false, revive: false },
    readonly: false
  };
  const data = webData({ '/api/v1/sessions/s/config': modeOnly });
  const { window, snapshots } = boot({ data });
  window.pharosTransport.start();
  await settle();
  const state = snapshots.at(-1);
  assert.deepEqual(plain(state.sessionConfiguration), [
    {
      type: 'select', id: 'mode', name: 'Mode', currentValue: 'safe',
      options: [{ value: 'safe', name: 'Safe' }, { value: 'yolo', name: 'YOLO' }], readOnly: false
    }
  ]);
  assert.equal(
    JSON.stringify(state.sessionConfiguration).includes('Configuration unavailable'),
    false,
    'a supported config with real controls is never reported as unavailable'
  );
  assert.equal(state.detail.model, '', 'no model list means no invented model');
  assert.equal(state.detail.mode, 'safe');
});

test('web transport keeps the Configuration unavailable notice for supported:false or a null view', async () => {
  const unsupported = {
    sessionId: 's', supported: false, supportedFields: [], model: null, mode: null, models: [], modes: [],
    capabilities: { attachments: false, commands: false, stop: false, revive: false }, readonly: true
  };
  for (const config of [unsupported, null]) {
    const data = webData({ '/api/v1/sessions/s/config': config });
    const { window, snapshots } = boot({ data });
    window.pharosTransport.start();
    await settle();
    assert.deepEqual(
      plain(snapshots.at(-1).sessionConfiguration),
      [{ type: 'status', name: 'Configuration unavailable' }],
      `supported:${config === null ? 'null' : 'false'} is reported honestly`
    );
  }
});

test('web transport publishes no configuration notice for an empty session list', async () => {
  const data = webData({
    '/api/v1/sessions': [],
    '/api/v1/members/human': { memberId: 'human' }
  });
  const { window, calls, snapshots } = boot({ data });
  window.pharosTransport.start();
  await settle();
  const state = snapshots.at(-1);
  assert.deepEqual(plain(state.sessionConfiguration), [], 'no selection means no configuration controls');
  assert.equal(calls.some(call => call.path.endsWith('/config')), false, 'no config endpoint is fetched without a selection');
  assert.equal(
    snapshots.some(snapshot => JSON.stringify(snapshot.sessionConfiguration ?? []).includes('Configuration unavailable')),
    false,
    'the false "Configuration unavailable" notice is never published'
  );
});

test('web transport keeps the honest configuration notice when a selected session config fetch fails', async () => {
  const data = webData();
  const respond = call => call.method === 'GET' && call.path === '/api/v1/sessions/s/config'
    ? fail(502, { code: 'unsupportedField', field: 'model', message: 'config is not supported by this adapter' }, 'Bad Gateway')
    : undefined;
  const { window, calls, snapshots } = boot({ data, respond });
  window.pharosTransport.start();
  await settle();
  const state = snapshots.at(-1);
  assert.ok(calls.some(call => call.path === '/api/v1/sessions/s/config' && call.method === 'GET'), 'the selected session config is fetched');
  assert.deepEqual(plain(state.sessionConfiguration), [{ type: 'status', name: 'Configuration unavailable' }], 'a failed fetch is reported honestly');
  assert.match(state.error, /502/, 'the HTTP status is surfaced');
  assert.match(state.error, /config is not supported by this adapter/, 'the server error text is surfaced');
  assert.equal(state.detail.model, '', 'no config means no invented model');
  assert.equal(state.detail.mode, '');
});

test('web transport loads channel members, bindings and unbound binding candidates', async () => {
  const data = webData({
    '/api/v1/sessions': [session('s1'), session('s2'), session('s3')],
    '/api/v1/channels': { channels: [{ channelId: 't1', title: 'Channel', memberIds: ['human', 'bot'] }] },
    '/api/v1/sessions/s1/history': [],
    '/api/v1/sessions/s1/progress': { goal: null, todos: [] },
    '/api/v1/sessions/s1/config': config({ sessionId: 's1' }),
    '/api/v1/channels/t1/messages': { messages: [] },
    '/api/v1/channels/t1/members': {
      members: [
        { memberId: 'human', nick: 'human' },
        { memberId: 'bot', nick: 'Grok', agentType: 'fake', machineId: 'host-b', status: 'idle', sessionId: 's2', boundAt: '2026-01-01T00:00:00Z', settings: { memberId: 'bot', avatarShape: 'square', avatarColor: 'red' } }
      ]
    },
    '/api/v1/channels/t1/bindings': { bindings: [{ channelId: 't1', member: 'bot', sessionId: 's2' }] }
  });
  const { window, calls, snapshots } = boot({ data });
  window.pharosTransport.start();
  await settle();
  await window.pharosTransport.dispatch('selectTab', { tab: 'channels' });
  await settle();
  const state = snapshots.at(-1);

  assert.ok(calls.some(call => call.path === '/api/v1/channels/t1/members' && call.method === 'GET'), 'channel members fetched');
  assert.ok(calls.some(call => call.path === '/api/v1/channels/t1/bindings' && call.method === 'GET'), 'channel bindings fetched');
  assert.equal(state.members.length, 2);
  const bot = state.members.find(member => member.name === 'Grok');
  assert.ok(bot, 'nick is used as the member name');
  assert.equal(bot.id, 'bot');
  assert.equal(bot.agent, 'fake');
  assert.equal(bot.machine, 'host-b');
  assert.equal(bot.status, 'idle');
  assert.equal(bot.sessionId, 's2');
  assert.equal(bot.settings.avatarShape, 'square');
  assert.deepEqual(plain(bot.identity), { shape: 'square', color: 'red' }, 'persisted member avatar settings win');
  assert.equal(state.canBindChannelSession, true);
  assert.deepEqual(state.channelBindingCandidates.map(item => item.sessionId), ['s1', 's3'], 'already-bound sessions are excluded');
  assert.equal(state.channelBindings.length, 1);
});

test('web transport PATCHes session config with in-flight state and keeps the server view', async () => {
  const data = webData();
  let inFlightDuringPatch = null;
  const patches = [];
  const respond = (call, ctx) => {
    if (call.method === 'PATCH' && call.path === '/api/v1/sessions/s/config') {
      inFlightDuringPatch = ctx.snapshots.at(-1)?.configurationInFlight;
      patches.push(jsonBody(call));
      data['/api/v1/sessions/s/config'] = config({ model: 'gpt-6' });
      return ok(data['/api/v1/sessions/s/config']);
    }
  };
  const { window, snapshots } = boot({ data, respond });
  window.pharosTransport.start();
  await settle();
  await window.pharosTransport.dispatch('sessionConfig', { tab: 'sessions', id: 's', configId: 'model', value: 'gpt-6' });
  await settle();
  assert.deepEqual(patches, [{ model: 'gpt-6' }], 'sessionConfig PATCHes only the changed field');
  assert.equal(inFlightDuringPatch, true, 'controls are disabled while the PATCH is in flight');
  const state = snapshots.at(-1);
  assert.equal(state.configurationInFlight, false);
  assert.equal(state.detail.model, 'gpt-6');
  assert.equal(state.sessionConfiguration[0].currentValue, 'gpt-6');
});

test('web transport sends model/mode as single-field PATCH bodies and surfaces 502 unsupportedField', async () => {
  const data = webData();
  const patches = [];
  let failMode = true;
  const respond = (call) => {
    if (call.method === 'PATCH' && call.path === '/api/v1/sessions/s/config') {
      patches.push(jsonBody(call));
      if (failMode && jsonBody(call).mode) {
        return fail(502, { code: 'unsupportedField', field: 'mode', message: 'Adapter cannot change mode' }, 'Bad Gateway');
      }
      data['/api/v1/sessions/s/config'] = config({ ...data['/api/v1/sessions/s/config'], ...jsonBody(call) });
      return ok(data['/api/v1/sessions/s/config']);
    }
  };
  const { window, snapshots } = boot({ data, respond });
  window.pharosTransport.start();
  await settle();
  await window.pharosTransport.dispatch('model', { id: 's', tab: 'sessions', value: 'gpt-6' });
  await settle();
  assert.deepEqual(patches[0], { model: 'gpt-6' });
  assert.equal(snapshots.at(-1).detail.model, 'gpt-6');

  await window.pharosTransport.dispatch('mode', { id: 's', tab: 'sessions', value: 'yolo' });
  await settle();
  assert.deepEqual(patches[1], { mode: 'yolo' });
  assert.match(snapshots.at(-1).error, /502/, 'the HTTP status is surfaced');
  assert.match(snapshots.at(-1).error, /Adapter cannot change mode/, 'the server error text is surfaced');
  assert.equal(snapshots.at(-1).configurationInFlight, false);
  assert.equal(snapshots.at(-1).detail.mode, 'safe', 'a failed write never reports success');
});

test('web transport binds a channel session with PUT then refreshes', async () => {
  const data = webData({
    '/api/v1/channels': { channels: [{ channelId: 't1', title: 'Channel', memberIds: ['human', 'bot'] }] },
    '/api/v1/channels/t1/messages': { messages: [] },
    '/api/v1/channels/t1/members': { members: [{ memberId: 'human', nick: 'human' }] },
    '/api/v1/channels/t1/bindings': { bindings: [] }
  });
  let inFlightDuringPut = null;
  let putBody = null;
  const respond = (call, ctx) => {
    if (call.method === 'PUT' && call.path === '/api/v1/channels/t1/bindings/scout') {
      inFlightDuringPut = ctx.snapshots.at(-1)?.channelBindingInFlight;
      putBody = jsonBody(call);
      return ok({ channelId: 't1', member: 'scout', sessionId: 's1', boundAt: '2026-01-01T00:00:00Z' });
    }
  };
  const { window, calls, snapshots } = boot({ data, respond });
  window.pharosTransport.start();
  await settle();
  await window.pharosTransport.dispatch('selectTab', { tab: 'channels' });
  await settle();
  await window.pharosTransport.dispatch('bindChannelSession', { id: '["channel","t1"]', conversation: { kind: 'channel', channelId: 't1' }, tab: 'channels', sessionId: 's1', nickname: 'scout' });
  await settle();
  const put = calls.find(call => call.path === '/api/v1/channels/t1/bindings/scout');
  assert.ok(put, 'binding uses the channeled PUT route');
  assert.equal(put.method, 'PUT');
  assert.deepEqual(putBody, { sessionId: 's1' });
  assert.equal(inFlightDuringPut, true, 'the add button is disabled while binding');
  assert.equal(snapshots.at(-1).channelBindingInFlight, false);
});

test('web transport surfaces binding failures instead of pretending the member was added', async () => {
  const data = webData({
    '/api/v1/channels': { channels: [{ channelId: 't1', title: 'Channel', memberIds: ['human'] }] },
    '/api/v1/channels/t1/messages': { messages: [] },
    '/api/v1/channels/t1/members': { members: [{ memberId: 'human', nick: 'human' }] },
    '/api/v1/channels/t1/bindings': { bindings: [] }
  });
  const respond = call => call.method === 'PUT'
    ? fail(400, { code: 'invalidRequest', message: 'member not in ChannelSummary.memberIds' }, 'Bad Request')
    : undefined;
  const { window, snapshots } = boot({ data, respond });
  window.pharosTransport.start();
  await settle();
  await window.pharosTransport.dispatch('selectTab', { tab: 'channels' });
  await settle();
  await window.pharosTransport.dispatch('bindChannelSession', { id: '["channel","t1"]', conversation: { kind: 'channel', channelId: 't1' }, tab: 'channels', sessionId: 's1', nickname: 'scout' });
  await settle();
  assert.match(snapshots.at(-1).error, /member not in ChannelSummary\.memberIds/);
  assert.equal(snapshots.at(-1).channelBindingInFlight, false);
});

test('web transport persists avatar and reset through PATCH /members/human and reloads identity on start', async () => {
  const data = webData();
  const patches = [];
  const respond = call => {
    if (call.method === 'PATCH' && call.path === '/api/v1/members/human') {
      const body = jsonBody(call);
      patches.push(body);
      return ok({ memberId: 'human', avatarShape: body.avatarShape, avatarColor: body.avatarColor });
    }
  };
  const { window, snapshots } = boot({ data, respond });
  window.pharosTransport.start();
  await settle();
  assert.deepEqual(plain(snapshots.at(-1).identity), { shape: 'starFlower', color: 'blue' }, 'identity loaded from the member API');

  await window.pharosTransport.dispatch('avatar', { id: 's', tab: 'sessions', shape: 'hex', color: 'magenta' });
  await settle();
  assert.deepEqual(patches[0], { avatarShape: 'hex', avatarColor: 'magenta' });
  assert.deepEqual(plain(snapshots.at(-1).identity), { shape: 'hex', color: 'magenta' });
  assert.deepEqual(plain(snapshots.at(-1).rows[0].identity), { shape: 'hex', color: 'magenta' });

  await window.pharosTransport.dispatch('resetAvatar', { id: 's', tab: 'sessions' });
  await settle();
  assert.deepEqual(patches[1], { avatarShape: 'sphere', avatarColor: 'black' });
  assert.deepEqual(plain(snapshots.at(-1).identity), { shape: 'sphere', color: 'black' });
});

test('web transport uploads attachments then sends the message with attachmentIds', async () => {
  const data = webData();
  const uploads = [], messages = [];
  const respond = call => {
    if (call.method === 'POST' && call.path === '/api/v1/sessions/s/attachments') {
      const body = jsonBody(call);
      uploads.push(body);
      return ok({ attachmentId: `att-${uploads.length}`, sessionId: 's', filename: body.filename, contentType: body.contentType });
    }
    if (call.method === 'POST' && call.path === '/api/v1/sessions/s/messages') {
      messages.push(jsonBody(call));
      return ok({ turnId: 'turn-1' });
    }
  };
  const { window, snapshots } = boot({ data, respond });
  window.pharosTransport.start();
  await settle();
  await window.pharosTransport.dispatch('send', {
    id: 's', tab: 'sessions', text: 'see files', requestID: 'r1', steer: false,
    files: [
      { name: 'notes.txt', contentType: '', data: 'aGVsbG8=' },
      { name: 'report', contentType: 'text/markdown', data: 'I2hp' }
    ]
  });
  await settle();
  assert.equal(uploads.length, 2, 'every file is uploaded first');
  assert.deepEqual(uploads[0], { filename: 'notes.txt', contentType: 'text/plain', dataBase64: 'aGVsbG8=' });
  assert.deepEqual(uploads[1], { filename: 'report', contentType: 'text/markdown', dataBase64: 'I2hp' });
  assert.deepEqual(messages[0], { text: 'see files', requestId: 'r1', attachmentIds: ['att-1', 'att-2'] });
  assert.equal(snapshots.at(-1).submissionResults.s.accepted, true);
});

test('web transport refuses attachments when the adapter capability is false', async () => {
  const data = webData({ '/api/v1/sessions/s/config': config({ capabilities: { attachments: false, commands: false, stop: false, revive: false } }) });
  const { window, calls, snapshots } = boot({ data });
  window.pharosTransport.start();
  await settle();
  await window.pharosTransport.dispatch('send', {
    id: 's', tab: 'sessions', text: 'see file', requestID: 'r2', steer: false,
    files: [{ name: 'notes.txt', contentType: 'text/plain', data: 'aGVsbG8=' }]
  });
  await settle();
  assert.match(snapshots.at(-1).error, /Attachments are unavailable/);
  assert.equal(calls.filter(call => call.path === '/api/v1/sessions/s/attachments').length, 0, 'no upload attempted');
  assert.equal(calls.filter(call => call.path.endsWith('/messages')).length, 0, 'no message sent');
  assert.equal(snapshots.at(-1).submissionResults.s.accepted, false);
});

test('web transport posts questionnaireAnswers and the cancelled decision, and keeps plain approvals unchanged', async () => {
  const data = webData();
  const approval = {
    approvalId: 'a', sessionId: 's', state: 'pending', createdAt: '2026-01-01T00:00:00Z',
    availableChoices: ['allowedOnce', 'cancelled', 'rejected'],
    kind: {
      type: 'structuredQuestionnaire',
      questions: [
        { id: 'q1', question: 'Pick', options: ['alpha', 'beta'], isMultiSelect: true, allowsFreeText: true },
        { id: 'q2', question: 'Other', options: [] }
      ]
    }
  };
  const bodies = [];
  const respond = call => {
    if (call.method === 'POST' && call.path === '/api/v1/sessions/s/approval') {
      bodies.push(jsonBody(call));
      return ok({ ok: true, approvalId: 'a', state: 'resolved', decision: jsonBody(call).decision });
    }
  };
  const { window, snapshots, sockets } = boot({ data, respond });
  window.pharosTransport.start();
  await settle();
  sockets[0].onmessage({ data: JSON.stringify({ eventType: 'approvalRequired', approval }) });
  assert.equal(snapshots.at(-1).approval.approvalId, 'a');

  await window.pharosTransport.dispatch('resolveApproval', {
    choice: 'cancelled', approvalId: 'a', sessionId: 's',
    answers: { q1: ['alpha', 'free text'], q2: ['typed answer'] }
  });
  await settle();
  assert.deepEqual(bodies[0], {
    approvalId: 'a', decision: 'cancelled',
    questionnaireAnswers: [
      { questionId: 'q1', selected: ['alpha'], text: 'free text' },
      { questionId: 'q2', selected: [], text: 'typed answer' }
    ]
  });
  assert.equal(snapshots.at(-1).approval, null);

  sockets[0].onmessage({ data: JSON.stringify({ eventType: 'approvalRequired', approval: { ...approval, kind: { type: 'toolCall', toolName: 'Shell' } } }) });
  await window.pharosTransport.dispatch('resolveApproval', { choice: 'allowed_once', approvalId: 'a', sessionId: 's' });
  await settle();
  assert.deepEqual(bodies[1], { approvalId: 'a', decision: 'allowedOnce' }, 'plain approvals keep the frozen body');
});

test('web transport POSTs stop/revive and surfaces 502 unsupported adapter errors', async () => {
  const data = webData();
  let succeedRevive = false;
  const respond = call => {
    if (call.method === 'POST' && call.path === '/api/v1/sessions/s/stop') {
      return fail(502, { code: 'unsupportedField', field: 'stop', message: 'stop is not supported by this adapter' }, 'Bad Gateway');
    }
    if (call.method === 'POST' && call.path === '/api/v1/sessions/s/revive') {
      return succeedRevive
        ? ok({ ok: true, sessionId: 's', status: 'idle' })
        : fail(502, { code: 'unsupportedField', field: 'revive', message: 'revive is not supported by this adapter' }, 'Bad Gateway');
    }
  };
  const { window, calls, snapshots } = boot({ data, respond });
  window.pharosTransport.start();
  await settle();

  await window.pharosTransport.dispatch('stop', { id: 's', tab: 'sessions' });
  await settle();
  const stop = calls.find(call => call.path === '/api/v1/sessions/s/stop');
  assert.ok(stop);
  assert.equal(stop.method, 'POST');
  assert.match(snapshots.at(-1).error, /502/);
  assert.match(snapshots.at(-1).error, /stop is not supported by this adapter/, 'the server error text is surfaced');
  assert.equal(snapshots.at(-1).detail.status, 'idle', 'a failed stop never fakes a stopped status');

  await window.pharosTransport.dispatch('revive', { id: 's', tab: 'sessions' });
  await settle();
  assert.ok(calls.some(call => call.path === '/api/v1/sessions/s/revive' && call.method === 'POST'));
  assert.match(snapshots.at(-1).error, /revive is not supported by this adapter/);

  succeedRevive = true;
  await window.pharosTransport.dispatch('revive', { id: 's', tab: 'sessions' });
  await settle();
  assert.equal(snapshots.at(-1).error, null, 'a successful lifecycle write clears the surfaced error');
});

test('web transport restores pending approvals, dedupes live events, and recovers after reconnect', async () => {
  const pending = {
    approvalId: 'a', sessionId: 's', kind: { type: 'toolCall', toolName: 'Shell' },
    availableChoices: ['allowedOnce', 'allowedAlways'], state: 'pending',
    createdAt: '2026-01-01T00:00:00Z', expiresAt: '2026-01-01T00:45:00Z'
  };
  const data = webData({
    '/api/v1/approvals?state=pending': { approvals: [pending] },
    // The combined hydration route is fetched for the selected Session on
    // refresh; the fixture must answer it (a real server returns this shape) or
    // refresh would clear the approvals restored by the additive snapshot.
    '/api/v1/sessions/s/interactions': { approvals: [pending], questions: [], capabilities: [] }
  });
  const { window, calls, snapshots, sockets } = boot({ data });
  window.pharosTransport.start();
  await settle();
  const approvalsPath = '/api/v1/approvals?state=pending';
  assert.ok(calls.some(call => call.path === approvalsPath), 'approvals snapshot was fetched');
  assert.equal(snapshots.at(-1).approval.approvalId, 'a');
  assert.equal(snapshots.at(-1).approval.availableChoices[0], 'allowed_once');
  assert.equal(snapshots.at(-1).pendingApprovals.length, 1);

  sockets[0].onmessage({ data: JSON.stringify({ eventType: 'approvalUpdated', approval: { ...pending, kind: { type: 'toolCall', toolName: 'Write' } } }) });
  assert.equal(snapshots.at(-1).pendingApprovals.length, 1, 'dedupe by approvalId');
  assert.equal(snapshots.at(-1).approval.kind.toolName, 'Write');

  sockets[0].onmessage({ data: JSON.stringify({ eventType: 'approvalResolved', approvalId: 'a' }) });
  assert.equal(snapshots.at(-1).approval, null);
  assert.equal(snapshots.at(-1).pendingApprovals.length, 0);

  sockets[0].onmessage({ data: JSON.stringify({ eventType: 'approvalRequired', approval: pending }) });
  assert.equal(snapshots.at(-1).approval.approvalId, 'a');
  await window.pharosTransport.dispatch('resolveApproval', { choice: 'allowed_once', approvalId: 'a', sessionId: 's' });
  const posted = JSON.parse(calls.find(call => call.path === '/api/v1/sessions/s/approval').options.body);
  assert.deepEqual(posted, { approvalId: 'a', decision: 'allowedOnce' });
  assert.equal(snapshots.at(-1).approval, null);
  assert.equal(snapshots.at(-1).pendingApprovals.length, 0);

  // Reconnect hydration is session-scoped: `refreshLive` reloads the selected
  // Session's combined interactions snapshot, which restores the pending card.
  const interactionsPath = '/api/v1/sessions/s/interactions';
  const interactionFetches = calls.filter(call => call.path === interactionsPath).length;
  const socketCount = sockets.length;
  sockets[0].onclose();
  assert.match(snapshots.at(-1).error, /reconnecting/);
  await new Promise(resolve => setTimeout(resolve, 400));
  assert.equal(sockets.length, socketCount + 1, 'a second WebSocket was constructed');
  assert.ok(calls.filter(call => call.path === interactionsPath).length > interactionFetches, 'session interactions reloaded on reconnect');
  assert.equal(snapshots.at(-1).approval?.approvalId, 'a', 'the pending approval is restored after reconnect');
});

test('web transport handles session archive filter, 409 sessionActive modal, 6s undo toast, delete confirmSessionId, and WS lifecycle events', async () => {
  let archiveAttempts = 0;
  let archivedSet = new Set();
  let deletedSet = new Set();
  const makeSessionList = path => {
    const all = [session('s', { archived: archivedSet.has('s') })].filter(item => !deletedSet.has(item.sessionId));
    if (path.includes('archived=true')) return all.filter(item => item.archived);
    if (path.includes('archived=all')) return all;
    return all.filter(item => !item.archived);
  };
  const respond = call => {
    if (call.path.startsWith('/api/v1/sessions') && call.method === 'GET' && !call.path.includes('/sessions/')) {
      return ok(makeSessionList(call.path));
    }
    if (call.path === '/api/v1/sessions/s/archive' && call.method === 'POST') {
      archiveAttempts += 1;
      const body = jsonBody(call);
      if (archiveAttempts === 1 && !body.stopActivity) {
        return fail(409, { code: 'sessionActive', message: 'Session is active' });
      }
      archivedSet.add('s');
      return ok({ payloadVersion: 1, sessionId: 's', action: 'archive', applied: true, archived: true, deleted: false });
    }
    if (call.path === '/api/v1/sessions/s/restore' && call.method === 'POST') {
      archivedSet.delete('s');
      return ok({ payloadVersion: 1, sessionId: 's', action: 'restore', applied: true, archived: false, deleted: false });
    }
    if (call.path === '/api/v1/sessions/s' && call.method === 'DELETE') {
      const body = jsonBody(call);
      assert.equal(body.confirmSessionId, 's');
      deletedSet.add('s');
      return ok({ payloadVersion: 1, sessionId: 's', action: 'delete', applied: true, archived: true, deleted: true });
    }
  };
  const { window, calls, snapshots, sockets } = boot({ data: webData(), respond });
  window.pharosTransport.start();
  await settle();

  await window.pharosTransport.dispatch('setSessionArchiveFilter', { filter: 'archived' });
  await settle();
  assert.ok(calls.some(call => call.path === '/api/v1/sessions?archived=true'));
  await window.pharosTransport.dispatch('setSessionArchiveFilter', { filter: 'all' });
  await settle();
  assert.ok(calls.some(call => call.path === '/api/v1/sessions?archived=all'));
  await window.pharosTransport.dispatch('setSessionArchiveFilter', { filter: 'active' });
  await settle();

  // First archive hits 409 sessionActive -> sets archive-active confirm modal without surfacing error banner.
  await window.pharosTransport.dispatch('archiveSession', { id: 's', title: 'Session s' });
  await settle();
  assert.equal(snapshots.at(-1).error, null);
  assert.equal(snapshots.at(-1).lifecycleConfirmModal?.kind, 'archive-active');

  // Confirming modal retries archive with stopActivity: true, sets undo toast, removes session from active view.
  await window.pharosTransport.dispatch('confirmLifecycleModal');
  await settle();
  const stopArchive = calls.filter(call => call.path === '/api/v1/sessions/s/archive').at(-1);
  assert.equal(jsonBody(stopArchive).stopActivity, true);
  assert.equal(snapshots.at(-1).lifecycleConfirmModal, null);
  assert.equal(snapshots.at(-1).archivedToast?.sessionId, 's');
  assert.equal(snapshots.at(-1).rows.length, 0);

  // Undo restores session and clears toast.
  await window.pharosTransport.dispatch('undoArchiveSession');
  await settle();
  assert.ok(calls.some(call => call.path === '/api/v1/sessions/s/restore' && call.method === 'POST'));
  assert.equal(snapshots.at(-1).archivedToast, null);
  assert.equal(snapshots.at(-1).rows.length, 1);

  // Delete flow requires confirmation modal then sends DELETE with confirmSessionId.
  await window.pharosTransport.dispatch('promptDeleteSession', { id: 's', title: 'Session s' });
  assert.equal(snapshots.at(-1).lifecycleConfirmModal?.kind, 'delete');
  await window.pharosTransport.dispatch('confirmLifecycleModal');
  await settle();
  assert.ok(calls.some(call => call.path === '/api/v1/sessions/s' && call.method === 'DELETE'));
  assert.equal(snapshots.at(-1).lifecycleConfirmModal, null);

  // WS sessionDeleted clears stale selection and refreshes.
  snapshots.at(-1).selection = 's';
  sockets[0].onmessage({ data: JSON.stringify({ eventType: 'sessionDeleted', sessionId: 's' }) });
  await settle();
  assert.equal(snapshots.at(-1).rows.length, 0);
});

test('web transport newSessionModal drives hosts, agents, fs, mkdir, worktrees, and NewSessionIntent creation', async () => {
  const data = webData({
    '/api/v1/hosts': { hosts: [{ hostId: 'local', displayName: 'This Mac', isThisHost: true, reachable: true, agents: [] }] },
    '/api/v1/hosts/local/agents': { agents: [{ provider: 'codex', displayName: 'Codex', installed: true, loggedIn: true }] },
    '/api/v1/hosts/local/fs': { path: '/Users/dev', crumbs: [], entries: [{ name: 'pharos', path: '/Users/dev/pharos', hidden: false, isGitRepo: true }], truncated: false },
    '/api/v1/hosts/local/fs/mkdir': { entry: { name: 'new-app', path: '/Users/dev/new-app', hidden: false, isGitRepo: false } },
    '/api/v1/hosts/local/fs?path=%2FUsers%2Fdev%2Fnew-app': { path: '/Users/dev/new-app', crumbs: [], entries: [], truncated: false },
    '/api/v1/hosts/local/worktrees?repoPath=%2FUsers%2Fdev%2Fpharos': { worktrees: [{ path: '/Users/dev/pharos', branch: 'main', head: 'abc', isMain: true }] }
  });
  const respond = call => {
    if (call.path === '/api/v1/sessions' && call.method === 'POST') {
      return ok(session('created-1', { workspacePath: '/Users/dev/pharos' }));
    }
  };
  const { window, calls, snapshots } = boot({ data, respond });
  window.pharosTransport.start();
  await settle();

  await window.pharosTransport.dispatch('openNewSessionModal');
  await settle();
  assert.equal(snapshots.at(-1).newSessionModal?.open, true);
  assert.equal(snapshots.at(-1).newSessionModal?.selectedProvider, 'codex');
  assert.equal(snapshots.at(-1).newSessionModal?.currentDir, '/Users/dev');

  await window.pharosTransport.dispatch('mkdirNewSessionDir', { name: 'new-app' });
  await settle();
  const mkdirCall = calls.find(call => call.path === '/api/v1/hosts/local/fs/mkdir');
  assert.deepEqual(jsonBody(mkdirCall), { parentPath: '/Users/dev', name: 'new-app' });
  assert.equal(snapshots.at(-1).newSessionModal?.currentDir, '/Users/dev/new-app');

  await window.pharosTransport.dispatch('setNewSessionTargetKind', { targetKind: 'worktree' });
  await window.pharosTransport.dispatch('loadNewSessionWorktrees', { repoPath: '/Users/dev/pharos' });
  await settle();
  assert.equal(snapshots.at(-1).newSessionModal?.worktrees?.[0]?.branch, 'main');

  await window.pharosTransport.dispatch('createNewSession', { permissionPreset: 'yolo', branchName: 'feat/wt' });
  await settle();
  const postSession = calls.find(call => call.path === '/api/v1/sessions' && call.method === 'POST');
  assert.deepEqual(jsonBody(postSession), {
    hostId: 'local',
    provider: 'codex',
    permissionPreset: 'yolo',
    target: { kind: 'worktree', repo: '/Users/dev/pharos', baseBranch: 'main', branchName: 'feat/wt' }
  });
  assert.equal(snapshots.at(-1).newSessionModal, null);
});

test('named agent instances preserve their provider when creating a session', async () => {
  const data = webData({
    '/api/v1/hosts': { hosts: [{ hostId: 'local', isThisHost: true, reachable: true }] },
    '/api/v1/hosts/local/agents': { agents: [] },
    '/api/v1/hosts/local/fs': { path: '/repo', crumbs: [], entries: [] },
    '/api/v1/agent-instances': { instances: [{ id: 'same', provider: 'acp' }, { id: 'same', provider: 'opencode' }] }
  });
  const { window, calls, snapshots } = boot({ data, respond: call =>
    call.path === '/api/v1/sessions' && call.method === 'POST' ? ok(session('created')) : null
  });
  window.pharosTransport.start();
  await settle();
  for (const provider of ['acp', 'opencode']) {
    await window.pharosTransport.dispatch('openNewSessionModal');
    assert.deepEqual(plain(snapshots.at(-1).newSessionModal.agents.map(a => a.provider)), ['acp:same', 'opencode:same']);
    await window.pharosTransport.dispatch('selectNewSessionAgent', { provider: `${provider}:same` });
    await window.pharosTransport.dispatch('createNewSession');
    const post = calls.filter(call => call.path === '/api/v1/sessions' && call.method === 'POST').at(-1);
    assert.equal(jsonBody(post).provider, provider);
    assert.equal(jsonBody(post).providerInstanceId, 'same');
  }
});

test('web transport preserves Channel members, explicit recipients and immutable creation IDs with Session bindings', async () => {
  const channels = [
    { channelId: 'dm-codex', title: 'dm-codex', memberIds: ['codex@mini'] },
    { channelId: 'group-squad', title: 'group-squad', memberIds: ['human', 'codex@mini', 'claude@air'] }
  ];
  const data = webData({
    '/api/v1/sessions': [
      session('s-mini', { title: 'Mini Codex', agentType: 'codex', machineId: 'mini' }),
      session('s-air', { title: 'Air Claude', agentType: 'claude', machineId: 'air' })
    ],
    '/api/v1/sessions/s-mini/history': [],
    '/api/v1/sessions/s-mini/progress': { goal: null, todos: [] },
    '/api/v1/sessions/s-mini/config': config({ sessionId: 's-mini' }),
    '/api/v1/channels': { channels },
    '/api/v1/channels/dm-codex/messages': { messages: [] },
    '/api/v1/channels/dm-codex/members': { members: [{ memberId: 'codex@mini', nick: 'codex@mini', agentType: 'codex', machineId: 'mini', status: 'idle', sessionId: 's-mini' }] },
    '/api/v1/channels/dm-codex/bindings': { bindings: [{ channelId: 'dm-codex', member: 'codex@mini', sessionId: 's-mini' }] },
    '/api/v1/channels/group-squad/messages': { messages: [] },
    '/api/v1/channels/group-squad/members': {
      members: [
        { memberId: 'human', nick: 'Human' },
        { memberId: 'codex@mini', nick: 'codex@mini', agentType: 'codex', machineId: 'mini', status: 'idle', sessionId: 's-mini' },
        { memberId: 'claude@air', nick: 'claude@air', agentType: 'claude', machineId: 'air', status: 'idle', sessionId: 's-air' }
      ]
    },
    '/api/v1/channels/group-squad/bindings': { bindings: [] },
    '/api/v1/channels/release-id/messages': { messages: [] },
    '/api/v1/channels/release-id/members': { members: [{ memberId: 'human', nick: 'Human' }, { memberId: 'codex@mini', nick: 'codex@mini', sessionId: 's-mini' }, { memberId: 'claude@air', nick: 'claude@air', sessionId: 's-air' }] },
    '/api/v1/channels/release-id/bindings': { bindings: [] }
  });
  const respond = call => {
    if (call.path === '/api/v1/channels' && call.method === 'POST') {
      const body = jsonBody(call);
      const created = { channelId: 'release-id', title: body.title, memberIds: body.memberIds };
      channels.push(created);
      return ok(created);
    }
    if (call.path.startsWith('/api/v1/channels/') && call.path.includes('/bindings/') && call.method === 'PUT') {
      return ok({ ok: true });
    }
    if (call.path.startsWith('/api/v1/channels/') && call.path.endsWith('/messages') && call.method === 'POST') {
      return ok({ id: 'msg-new', conversation: { kind: 'channel', channelId: 'group-squad' }, text: jsonBody(call).text, receipt: 'stored' });
    }
  };
  const { window, calls, snapshots } = boot({ data, respond });
  window.pharosTransport.start();
  await settle();

  await window.pharosTransport.dispatch('selectTab', { tab: 'channels' });
  await settle();
  const initialState = snapshots.at(-1);
  assert.equal(initialState.rows.length, 2);
  assert.deepEqual(plain(initialState.rows[0].members.map(m => m.id)), ['human', 'codex@mini']);
  assert.ok(initialState.members[0].id === 'human');

  await window.pharosTransport.dispatch('selectRow', { id: '["channel","group-squad"]', conversation: { kind: 'channel', channelId: 'group-squad' } });
  await window.pharosTransport.dispatch('send', { id: '["channel","group-squad"]', conversation: { kind: 'channel', channelId: 'group-squad' }, tab: 'channels', text: 'hey @claude@air check tests', targetMemberIds: ['claude@air'] });
  await settle();
  const singleMentionPost = calls.filter(c => c.path === '/api/v1/channels/group-squad/messages' && c.method === 'POST').at(-1);
  assert.deepEqual(jsonBody(singleMentionPost).targetMemberIds, ['claude@air']);

  await window.pharosTransport.dispatch('send', { id: '["channel","group-squad"]', conversation: { kind: 'channel', channelId: 'group-squad' }, tab: 'channels', text: '@all sync now', targetMemberIds: ['codex@mini', 'claude@air'] });
  await settle();
  const broadcastPost = calls.filter(c => c.path === '/api/v1/channels/group-squad/messages' && c.method === 'POST').at(-1);
  assert.deepEqual(jsonBody(broadcastPost).targetMemberIds, ['codex@mini', 'claude@air']);

  // Create new group channel via modal actions and bind selected cross-machine sessions.
  await window.pharosTransport.dispatch('openNewChannelModal');
  await window.pharosTransport.dispatch('toggleNewChannelSession', { sessionId: 's-mini', title: 'release room' });
  await window.pharosTransport.dispatch('toggleNewChannelSession', { sessionId: 's-air', title: 'release room' });
  await window.pharosTransport.dispatch('createNewChannel', {});
  await settle();
  const createCall = calls.find(c => c.path === '/api/v1/channels' && c.method === 'POST');
  assert.equal(jsonBody(createCall).title, 'release room');
  assert.deepEqual(jsonBody(createCall).memberIds, ['human', 'codex@mini', 'claude@air']);
  assert.deepEqual(jsonBody(createCall).projectIds, []);
  assert.ok(jsonBody(createCall).idempotencyKey);
  assert.equal('channelId' in jsonBody(createCall), false);
  assert.ok(calls.some(c => c.path === '/api/v1/channels/release-id/bindings/codex%40mini' && c.method === 'PUT'));
  assert.ok(calls.some(c => c.path === '/api/v1/channels/release-id/bindings/claude%40air' && c.method === 'PUT'));
  assert.equal(snapshots.at(-1).newChannelModal, null);
  assert.equal(snapshots.at(-1).selection, '["channel","release-id"]');
});

test('web transport loads /api/v1/hosts, /api/v1/machines/{id}/usage, and /api/v1/machines/{id}/sessions on Machines tab', async () => {
  const data = webData({
    '/api/v1/sessions': [session('live-s1', { machineId: 'mini', agentType: 'codex', title: 'Live Mini' })],
    '/api/v1/channels': { channels: [] },
    '/api/v1/hosts': {
      hosts: [
        { hostId: 'mini', displayName: 'Mac Mini', reachable: true, isThisHost: true },
        { hostId: 'air', displayName: 'MacBook Air', reachable: false, isThisHost: false }
      ]
    },
    '/api/v1/machines/mini/usage': {
      machineId: 'mini',
      displayName: 'Mac Mini',
      reachable: true,
      providers: [
        { id: 'codex', name: 'Codex', status: 'connected', sessionCount: 2, windows: [{ label: '5h', usedPercent: 28, resetsAt: '2026-11-15T00:00:00Z' }] }
      ]
    },
    '/api/v1/machines/mini/sessions': {
      machineId: 'mini',
      inventoryStale: true,
      staleProviders: ['claude'],
      sessions: [
        session('live-s1', { machineId: 'mini', agentType: 'codex', provenance: 'both', resumeCommand: 'codex resume live-s1' }),
        { sessionId: 'discovered:codex:mini:old-1', machineId: 'mini', agentType: 'codex', title: 'Old Codex', status: 'stopped', provenance: 'discovered', resumeCommand: 'codex resume old-1', workspacePath: '/repo/old' }
      ]
    }
  });

  const { window, calls, snapshots } = boot({ data });
  window.pharosTransport.start();
  await settle();

  await window.pharosTransport.dispatch('selectTab', { tab: 'machines' });
  await settle();

  const s = snapshots.at(-1);
  assert.ok(calls.some(c => c.path === '/api/v1/hosts'));
  assert.ok(calls.some(c => c.path === '/api/v1/machines/mini/usage'));
  assert.ok(calls.some(c => c.path === '/api/v1/machines/mini/sessions'));
  assert.equal(s.rows.length, 2);
  assert.equal(s.rows[0].title, 'Mac Mini');
  assert.match(s.rows[1].subtitle, /offline/);
  assert.equal(s.machineInventoryStale, true);
  assert.deepEqual(plain(s.machineStaleProviders), ['claude']);
  assert.equal(s.machineUsage.providers[0].id, 'codex');
  assert.equal(s.projectSessions.length, 2);

  await window.pharosTransport.dispatch('setMachineSessionFilter', { filter: 'discovered' });
  assert.equal(snapshots.at(-1).machineSessionFilter, 'discovered');

  await window.pharosTransport.dispatch('openProjectSession', {
    sessionId: 'discovered:codex:mini:old-1',
    provenance: 'discovered',
    resumeCommand: 'codex resume old-1'
  });
  assert.equal(snapshots.at(-1).machineResumeHint, 'codex resume old-1');

  await window.pharosTransport.dispatch('openProjectSession', {
    sessionId: 'live-s1',
    provenance: 'both',
    resumeCommand: 'codex resume live-s1'
  });
  await settle();
  assert.equal(snapshots.at(-1).tab, 'sessions');
  assert.equal(snapshots.at(-1).selection, 'live-s1');
});

test('web transport syncs session queue reorder/delete and worktree git commit/push/pr/cleanup', async () => {
  const data = webData({
    '/api/v1/sessions/s/queue': {
      sessionId: 's',
      items: [
        { itemId: 'q-1', sessionId: 's', text: 'first queued', position: 0 },
        { itemId: 'q-2', sessionId: 's', text: 'second queued', position: 1 }
      ]
    },
    '/api/v1/sessions/s/git': {
      workspacePath: '/tmp/wt-feat',
      isGitRepo: true,
      isLinkedWorktree: true,
      mainRepositoryRoot: '/tmp/main',
      branch: 'feat/wt',
      baseBranch: 'main',
      dirty: true,
      stagedCount: 0,
      modifiedCount: 1,
      untrackedCount: 0,
      ahead: 1,
      behind: 0
    },
    'POST /api/v1/sessions/s/queue': {
      sessionId: 's',
      items: [
        { itemId: 'q-1', sessionId: 's', text: 'first queued', position: 0 },
        { itemId: 'q-2', sessionId: 's', text: 'second queued', position: 1 },
        { itemId: 'q-3', sessionId: 's', text: 'third queued', position: 2 }
      ]
    },
    'PATCH /api/v1/sessions/s/queue/q-2': {
      sessionId: 's',
      items: [
        { itemId: 'q-2', sessionId: 's', text: 'second queued', position: 0 },
        { itemId: 'q-1', sessionId: 's', text: 'first queued', position: 1 },
        { itemId: 'q-3', sessionId: 's', text: 'third queued', position: 2 }
      ]
    },
    'POST /api/v1/sessions/s/git/commit': { ok: true, commitSha: 'abc1234', branch: 'feat/wt', message: 'ship' },
    'POST /api/v1/sessions/s/git/pr': { ok: true, created: false, method: 'compareUrl', compareUrl: 'https://github.com/o/r/compare/main...feat/wt?expand=1' },
    'DELETE /api/v1/sessions/s/worktree': { ok: true, removedPath: '/tmp/wt-feat', branch: 'feat/wt', branchDeleted: false }
  });

  const { window, calls, snapshots } = boot({ data });
  window.pharosTransport.start();
  await settle();

  assert.equal(snapshots.at(-1).sessionQueue.length, 2);
  assert.equal(snapshots.at(-1).sessionGitStatus.branch, 'feat/wt');
  assert.equal(snapshots.at(-1).sessionGitStatus.isLinkedWorktree, true);

  await window.pharosTransport.dispatch('enqueueSessionPrompt', { id: 's', text: 'third queued' });
  assert.equal(snapshots.at(-1).sessionQueue.length, 3);

  await window.pharosTransport.dispatch('updateSessionQueueItem', { id: 's', itemId: 'q-2', action: 'moveUp' });
  assert.equal(snapshots.at(-1).sessionQueue[0].itemId, 'q-2');

  await window.pharosTransport.dispatch('commitSessionGit', { id: 's', message: 'ship', stageAll: true });
  await settle();
  const commitCall = calls.find(c => c.path === '/api/v1/sessions/s/git/commit');
  assert.deepEqual(jsonBody(commitCall), { message: 'ship', stageAll: true });
  assert.equal(snapshots.at(-1).sessionGitResult.kind, 'commit');

  await window.pharosTransport.dispatch('createSessionPr', { id: 's' });
  assert.equal(snapshots.at(-1).sessionGitResult.kind, 'pr');
  assert.match(snapshots.at(-1).sessionGitResult.compareUrl, /compare/);

  await window.pharosTransport.dispatch('deleteSessionWorktree', { id: 's' });
  await settle();
  assert.ok(calls.some(c => c.path === '/api/v1/sessions/s/worktree' && c.method === 'DELETE'));
});

test('web transport refreshes machine hardware metrics via ?refresh=1 without background polling', async () => {
  const data = webData({
    '/api/v1/hosts': {
      hosts: [{ hostId: 'local', displayName: 'This Mac', reachable: true, isThisHost: true }]
    },
    '/api/v1/machines/local/sessions': { machineId: 'local', inventoryStale: false, staleProviders: [], sessions: [] },
    '/api/v1/machines/local/usage': {
      machineId: 'local',
      displayName: 'This Mac',
      reachable: true,
      providers: [],
      systemMetrics: { cpuPercent: 10, gpuPercent: null, memoryPercent: 40, diskPercent: 55, sampledAt: '2026-11-15T00:00:00Z' }
    },
    '/api/v1/machines/local/usage?refresh=1': {
      machineId: 'local',
      displayName: 'This Mac',
      reachable: true,
      providers: [],
      systemMetrics: { cpuPercent: 25, gpuPercent: 18, memoryPercent: 45, diskPercent: 55, sampledAt: '2026-11-15T00:05:00Z' }
    }
  });

  const { window, calls, snapshots } = boot({ data });
  window.pharosTransport.start();
  await settle();
  await window.pharosTransport.dispatch('selectTab', { tab: 'machines' });
  await settle();

  assert.equal(snapshots.at(-1).machineUsage.systemMetrics.cpuPercent, 10);
  assert.equal(calls.some(c => c.path === '/api/v1/machines/local/usage?refresh=1'), false);

  await window.pharosTransport.dispatch('refreshMachineUsage', { id: 'local' });
  await settle();

  assert.ok(calls.some(c => c.path === '/api/v1/machines/local/usage?refresh=1' && c.method === 'GET'));
  assert.equal(snapshots.at(-1).machineUsageRefreshing, false);
  assert.equal(snapshots.at(-1).machineUsage.systemMetrics.cpuPercent, 25);
  assert.equal(snapshots.at(-1).machineUsage.systemMetrics.gpuPercent, 18);
});

test('web transport drives channel Kanban CRUD, SuperAgent dispatch, and join prompt generation', async () => {
  const cards = [
    { cardId: 'c1', channelId: 't1', title: 'Initial task', status: 'backlog', position: 0 }
  ];
  const data = webData({
    '/api/v1/channels': { channels: [{ channelId: 't1', title: 'Squad', memberIds: ['human', 'codex@mini'] }] },
    '/api/v1/channels/t1/messages': { messages: [] },
    '/api/v1/channels/t1/members': { members: [{ memberId: 'human', nick: 'Human' }, { memberId: 'codex@mini', nick: 'codex@mini' }] },
    '/api/v1/channels/t1/bindings': { bindings: [{ channelId: 't1', member: 'codex@mini', sessionId: 's' }] }
  });
  const respond = call => {
    if (call.path === '/api/v1/channels/t1/kanban' && call.method === 'GET') {
      return ok({ channelId: 't1', cards: [...cards] });
    }
    if (call.path === '/api/v1/channels/t1/kanban' && call.method === 'POST') {
      const body = jsonBody(call);
      const created = { cardId: 'c2', channelId: 't1', title: body.title, status: body.status || 'backlog', position: 1 };
      cards.push(created);
      return ok(created);
    }
    if (call.path === '/api/v1/channels/t1/kanban/c1' && call.method === 'PATCH') {
      cards[0] = { ...cards[0], ...jsonBody(call) };
      return ok(cards[0]);
    }
    if (call.path === '/api/v1/channels/t1/kanban/c2' && call.method === 'DELETE') {
      const idx = cards.findIndex(c => c.cardId === 'c2');
      if (idx >= 0) cards.splice(idx, 1);
      return ok({ channelId: 't1', cards: [...cards] });
    }
    if (call.path === '/api/v1/channels/t1/superagent/dispatch' && call.method === 'POST') {
      return ok({ conversation: { kind: 'channel', channelId: 't1' }, memberId: 'codex@mini', messageId: 'msg-sa', message: { id: 'msg-sa', receipt: 'pending' }, admission: {} });
    }
    if (call.path.startsWith('/api/v1/channels/t1/join-prompt') && call.method === 'GET') {
      return ok({
        channelId: 't1',
        prompt: 'Join Pharos channel t1. Use GET /api/v1/channels/t1/messages, POST /api/v1/channels/t1/ack, GET /api/v1/channels/t1/kanban, and POST /hooks.'
      });
    }
    if (call.path === '/api/v1/channels/t1/deliveries/m1/codex/reconcile' && call.method === 'POST') {
      return ok({ channelId: 't1', updated: true });
    }
    if (call.path === '/api/v1/channels/t1/superagent' && call.method === 'PUT') {
      return ok({ channelId: 't1', mode: jsonBody(call).mode });
    }
    if (call.path === '/api/v1/channels/t1/github-repos' && call.method === 'POST') {
      return ok({ channelId: 't1', fullName: jsonBody(call).fullName });
    }
    if (call.path === '/api/v1/channels/t1/github-repos/github.com/42' && call.method === 'DELETE') {
      return ok({ channelId: 't1', removed: true });
    }
  };

  const { window, calls, snapshots } = boot({ data, respond });
  window.pharosTransport.start();
  await settle();
  await window.pharosTransport.dispatch('selectTab', { tab: 'channels' });
  await settle();

  assert.equal(snapshots.at(-1).channelKanbanCards.length, 1);

  await window.pharosTransport.dispatch('createKanbanCard', { id: '["channel","t1"]', conversation: { kind: 'channel', channelId: 't1' }, title: 'Add smoke test' });
  await settle();
  assert.equal(snapshots.at(-1).channelKanbanCards.length, 2);

  await window.pharosTransport.dispatch('updateKanbanCard', { id: '["channel","t1"]', conversation: { kind: 'channel', channelId: 't1' }, cardId: 'c1', status: 'in_progress' });
  await settle();
  assert.equal(snapshots.at(-1).channelKanbanCards[0].status, 'in_progress');

  await window.pharosTransport.dispatch('deleteKanbanCard', { id: '["channel","t1"]', conversation: { kind: 'channel', channelId: 't1' }, cardId: 'c2' });
  await settle();
  assert.equal(snapshots.at(-1).channelKanbanCards.length, 1);

  await window.pharosTransport.dispatch('dispatchSuperAgent', { id: '["channel","t1"]', conversation: { kind: 'channel', channelId: 't1' }, objective: 'Ship release', maxAutomaticDeliveries: 8 });
  await settle();
  const saCall = calls.find(c => c.path === '/api/v1/channels/t1/superagent/dispatch');
  assert.equal(jsonBody(saCall).maxAutomaticDeliveries, 6);
  assert.equal(jsonBody(saCall).maxRounds, undefined);
  assert.equal(snapshots.at(-1).channelSuperAgentInFlight, false);

  await window.pharosTransport.dispatch('copyChannelJoinPrompt', { id: '["channel","t1"]', conversation: { kind: 'channel', channelId: 't1' } });
  await settle();
  assert.match(snapshots.at(-1).channelJoinPrompt, /\/api\/v1\/channels\/t1\/kanban/);
  assert.match(snapshots.at(-1).channelJoinPrompt, /\/hooks/);

  await window.pharosTransport.dispatch('reconcileChannelDelivery', { id: '["channel","t1"]', conversation: { kind: 'channel', channelId: 't1' }, messageId: 'm1', memberId: 'codex', state: 'consumed' });
  await settle();
  assert.ok(calls.some(c => c.path === '/api/v1/channels/t1/deliveries/m1/codex/reconcile' && c.method === 'POST'));

  await window.pharosTransport.dispatch('setChannelSuperAgent', { id: '["channel","t1"]', conversation: { kind: 'channel', channelId: 't1' }, mode: 'grokbot', memberId: 'sa-1' });
  await settle();
  const saCfgCall = calls.find(c => c.path === '/api/v1/channels/t1/superagent' && c.method === 'PUT');
  assert.equal(jsonBody(saCfgCall).mode, 'grokbot');

  await window.pharosTransport.dispatch('bindChannelGitHubRepo', { id: '["channel","t1"]', conversation: { kind: 'channel', channelId: 't1' }, githubHost: 'github.com', repoId: '42', fullName: 'octocat/pharos', allowedEvents: ['pull_request'] });
  await settle();
  assert.ok(calls.some(c => c.path === '/api/v1/channels/t1/github-repos' && c.method === 'POST'));

  await window.pharosTransport.dispatch('unbindChannelGitHubRepo', { id: '["channel","t1"]', conversation: { kind: 'channel', channelId: 't1' }, githubHost: 'github.com', repoId: '42' });
  await settle();
  assert.ok(calls.some(c => c.path === '/api/v1/channels/t1/github-repos/github.com/42' && c.method === 'DELETE'));
});

test('server questions stay visible without a selected session and route by request id', async () => {
  const questions = [
    { requestId:'one', scope:{kind:'server',providerInstance:'opencode:one',directory:'/one'}, questions:[{id:'v',options:[{label:'red'}]}] },
    { requestId:'two', scope:{kind:'server',providerInstance:'opencode:two',directory:'/two'}, questions:[{id:'v',options:[{label:'blue'}]}] }
  ];
  const data = webData({ '/api/v1/sessions':[], '/api/v1/questions?state=pending':{questions} });
  const { window, calls, snapshots } = boot({ data, respond: call => call.path === '/api/v1/server-questions/two/resolve' ? ok({ok:true}) : null });
  window.pharosTransport.start();
  await settle(); await settle();
  assert.equal(snapshots.at(-1).selection, null);
  assert.deepEqual(plain(snapshots.at(-1).serverQuestions.map(q => q.requestId)), ['one','two']);
  await window.pharosTransport.dispatch('resolveQuestion', {requestId:'two',scope:questions[1].scope,choice:'allowed_once',answers:{v:['blue']}});
  const post = calls.find(c => c.path === '/api/v1/server-questions/two/resolve');
  assert.ok(post);
  assert.equal(jsonBody(post).outcome, 'accepted');
  assert.equal(jsonBody(post).answers[0].selected[0], 'blue');
  assert.ok(!calls.some(c => c.path.includes('/sessions/') && c.path.includes('/questions/')));
});

test('server external links use the request id and do not enter workspace state', async () => {
  const q = {requestId:'server-1',scope:{kind:'server',providerInstance:'opencode:one',directory:'/work'},questions:[]};
  const popup = {opener:{},location:{href:''},close(){}};
  const {window,calls,snapshots} = boot({data:webData({'/api/v1/questions?state=pending':{questions:[q]}}),open:()=>popup,respond:call => call.path === '/api/v1/server-questions/server-1/external/auth' ? ok({url:'https://example.test/?token=synthetic'}) : null});
  window.pharosTransport.start(); await settle(); await settle();
  await window.pharosTransport.dispatch('openQuestionExternal',{requestId:'server-1',fieldId:'auth',scope:q.scope});
  assert.ok(calls.some(c=>c.path==='/api/v1/server-questions/server-1/external/auth'));
  assert.equal(popup.location.href,'https://example.test/?token=synthetic');
  assert.equal(popup.opener,null);
  assert.ok(!JSON.stringify(snapshots).includes('synthetic'));
});

test('late failed reply does not resurrect a server question resolved by another client', async () => {
  const q = {requestId:'server-race',scope:{kind:'server',providerInstance:'opencode:one',directory:'/work'},questions:[{id:'v',options:[{label:'yes'}]}]};
  let release;
  const pending = new Promise(resolve => { release=resolve; });
  const {window,snapshots,sockets} = boot({data:webData({'/api/v1/questions?state=pending':{questions:[q]}}), respond:call=>call.path==='/api/v1/server-questions/server-race/resolve' ? pending : null});
  window.pharosTransport.start(); await settle(); await settle();
  const action = window.pharosTransport.dispatch('resolveQuestion',{requestId:q.requestId,scope:q.scope,choice:'allowed_once',answers:{v:['yes']}});
  sockets[0].onmessage({data:JSON.stringify({eventType:'question.resolved',requestId:q.requestId})});
  release(fail(503,{code:'backendUnavailable',message:'offline'}));
  await action;
  assert.ok(!snapshots.at(-1).serverQuestions.some(item=>item.requestId===q.requestId));
});
