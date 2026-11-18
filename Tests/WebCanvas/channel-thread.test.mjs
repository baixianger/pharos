import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import vm from 'node:vm';

const source = await readFile(new URL('../../Sources/Pharos/Resources/WebCanvas/transport.js', import.meta.url), 'utf8');
const plain = value => JSON.parse(JSON.stringify(value));
const settle = async () => { for (let i = 0; i < 8; i++) await new Promise(resolve => setImmediate(resolve)); };
const main = { kind: 'channel', channelId: 'parent A/&' };
const childA = { kind: 'thread', channelId: 'parent A/&', threadId: 'child A/%' };
const childB = { kind: 'thread', channelId: 'parent A/&', threadId: 'child B/%' };
const mainKey = '["channel","parent A/&"]';
const aKey = '["thread","parent A/&","child A/%"]';
const bKey = '["thread","parent A/&","child B/%"]';
const parentPath = '/api/v1/channels/parent%20A%2F%26';
const aPath = `${parentPath}/threads/child%20A%2F%25`;
const bPath = `${parentPath}/threads/child%20B%2F%25`;
function message(id, conversation, text) {
  return { id, conversation, senderId: 'human', senderName: 'Human', text, timestamp: '2026-11-17T00:00:00Z', receipt: 'stored', targetMemberIds: [], replyTo: null };
}
function boot({ delaySend = false, rejectSend = false } = {}) {
  const calls = [], snapshots = [], sockets = [];
  const transcripts = new Map([
    [parentPath, [message('main-1', main, 'MAIN_ONLY')]],
    [aPath, [message('a-1', childA, 'A_ONLY')]],
    [bPath, [message('b-1', childB, 'B_ONLY')]],
  ]);
  const members = [{ memberId: 'human', nick: 'Human' }, { memberId: 'agent-a', nick: 'Builder' }, { memberId: 'agent-b', nick: 'Reviewer' }];
  const children = [
    { ...childA, title: 'Thread A', participantIds: ['agent-a'], defaultAssigneeMemberId: 'agent-a', status: 'open', unreadCount: 1 },
    { ...childB, title: 'Thread B', participantIds: [], defaultAssigneeMemberId: null, status: 'open', unreadCount: 1 },
  ];
  let completeSend;
  const fetch = async (path, options = {}) => {
    const method = options.method || 'GET';
    calls.push({ path, method, body: options.body ? JSON.parse(options.body) : null });
    const ok = body => ({ ok: true, json: async () => body });
    if (path.startsWith('/api/v1/threads')) return { ok: false, status: 410, json: async () => ({ error: { code: 'upgradeRequired', message: 'retired group API' } }) };
    if (path === '/api/v1/channels') return ok({ channels: [{ channelId: main.channelId, title: 'Channel title', memberIds: members.map(m => m.memberId), projectIds: [], unreadCount: 1 }] });
    if (path === `${parentPath}/threads`) return ok({ threads: children });
    if (path === '/api/v1/sessions') return ok([]);
    if (path === '/api/v1/hosts') return ok({ hosts: [] });
    if (path === '/api/v1/members/human') return ok({ memberId: 'human' });
    for (const [prefix, messages] of transcripts) {
      if (path === prefix && method === 'PATCH') {
        const child = children.find(child => child.threadId === (prefix === aPath ? childA : childB).threadId);
        Object.assign(child, JSON.parse(options.body));
        return ok(child);
      }
      if (path === `${prefix}/messages`) {
        if (method === 'GET') return ok({ messages });
        const body = JSON.parse(options.body);
        const saved = { ...message('sent-a', childA, body.text), targetMemberIds: body.targetMemberIds || [], receipt: 'pending' };
        const finish = () => { messages.push(saved); return ok(saved); };
        if (delaySend) return new Promise((resolve, reject) => { completeSend = () => rejectSend ? reject(new Error('synthetic lost response; outcome unknown')) : resolve(finish()); });
        return finish();
      }
      if (path === `${prefix}/members`) return ok({ members });
      if (path === `${prefix}/bindings`) return ok({ bindings: [] });
      if (path.endsWith('/members/human/ack')) return ok({});
    }
    return ok({});
  };
  const window = { pharosWorkspace: { update: value => snapshots.push(plain(value)) } };
  class WebSocket { constructor() { sockets.push(this); } }
  vm.runInNewContext(source, { window, fetch, WebSocket, URL, encodeURIComponent, setTimeout, clearTimeout,
    document: { getElementById: () => ({}) }, matchMedia: () => ({ matches: false }), location: { protocol: 'http:', host: 'owned.invalid' },
  });
  window.pharosTransport.start();
  return { calls, snapshots, sockets, transcripts, window, complete: () => { assert.ok(completeSend, 'send reached the HTTP seam'); completeSend(); } };
}

test('Channel main and true children navigate with exact typed scope and escaped canonical paths', async () => {
  const f = boot();
  await settle();
  await f.window.pharosTransport.dispatch('selectTab', { tab: 'channels' });
  const state = f.snapshots.at(-1);
  assert.equal(f.calls.some(call => call.path.startsWith('/api/v1/threads')), false);
  assert.deepEqual(state.rows.map(row => row.conversation), [main, childA, childB]);
  assert.deepEqual(state.conversation, main);
  assert.deepEqual(state.messages.map(m => m.text), ['MAIN_ONLY']);
  await f.window.pharosTransport.dispatch('selectRow', { id: aKey, conversation: childA });
  assert.deepEqual(f.snapshots.at(-1).conversation, childA);
  assert.deepEqual(f.snapshots.at(-1).messages.map(m => m.text), ['A_ONLY']);
  assert.ok(f.calls.some(call => call.path === `${aPath}/messages`));
  await f.window.pharosTransport.dispatch('selectRow', { id: bKey, conversation: childB });
  assert.equal(f.snapshots.at(-1).chatThread.defaultAssigneeMemberId, null);
  assert.deepEqual(f.snapshots.at(-1).messages.map(m => m.text), ['B_ONLY']);
});

test('delayed_send_keeps_original_conversation_and_explicit_recipients_after_switching', async () => {
  const f = boot({ delaySend: true });
  await settle();
  await f.window.pharosTransport.dispatch('selectTab', { tab: 'channels' });
  await f.window.pharosTransport.dispatch('selectRow', { id: aKey, conversation: childA });
  const send = f.window.pharosTransport.dispatch('send', { tab: 'channels', id: aKey, conversation: childA, text: 'Captured A', targetMemberIds: ['agent-b'], requestID: 'send-a' });
  await settle();
  await f.window.pharosTransport.dispatch('selectRow', { id: bKey, conversation: childB });
  f.complete();
  await send;
  const request = f.calls.find(call => call.method === 'POST' && call.path.endsWith('/messages'));
  assert.equal(request.path, `${aPath}/messages`);
  assert.deepEqual(request.body, { text: 'Captured A', targetMemberIds: ['agent-b'], idempotencyKey: 'send-a' });
  const state = f.snapshots.at(-1);
  assert.deepEqual(state.conversation, childB);
  assert.deepEqual(state.messages.map(m => m.text), ['B_ONLY']);
  assert.deepEqual(state.submissionResults[aKey], { requestID: 'send-a', accepted: true, conversation: childA, messageId: 'sent-a', receipt: 'pending' });
  await f.window.pharosTransport.dispatch('selectRow', { id: aKey, conversation: childA });
  assert.deepEqual(f.snapshots.at(-1).messages.map(m => m.text), ['A_ONLY', 'Captured A']);
});

test('chat sends refuse bare IDs and never derive recipients from textual mentions', async () => {
  const f = boot();
  await settle();
  await f.window.pharosTransport.dispatch('selectTab', { tab: 'channels' });
  await f.window.pharosTransport.dispatch('send', { tab: 'channels', id: mainKey, text: 'missing scope', requestID: 'missing' });
  assert.equal(f.calls.some(call => call.method === 'POST' && call.path.endsWith('/messages')), false);
  await f.window.pharosTransport.dispatch('selectRow', { id: aKey, conversation: childA });
  await f.window.pharosTransport.dispatch('send', { tab: 'channels', id: aKey, conversation: childA, text: '@Reviewer remains text', targetMemberIds: [], requestID: 'explicit-none' });
  const sent = f.calls.find(call => call.method === 'POST' && call.path.endsWith('/messages'));
  assert.equal(sent.path, `${aPath}/messages`);
  assert.deepEqual(sent.body.targetMemberIds, []);
});

test('retired or contradictory chat payloads cannot fall through to a native Session message endpoint', async () => {
  const f = boot();
  await settle();
  for (const payload of [
    { tab: 'threads', id: 'legacy-group', text: 'must not be a Session send' },
    { tab: 'sessions', id: aKey, conversation: childA, text: 'mixed destination' },
    { tab: 'channels', id: aKey, conversation: childA, text: 'no child steering', steer: true },
  ]) await f.window.pharosTransport.dispatch('send', payload);
  assert.equal(f.calls.some(call => call.method === 'POST' && /\/(messages|steer)$/.test(call.path)), false);
});

test('child assignment and archive use the child scope while Kanban remains owned by its Channel', async () => {
  const f = boot();
  await settle();
  await f.window.pharosTransport.dispatch('selectTab', { tab: 'channels' });
  await f.window.pharosTransport.dispatch('selectRow', { id: bKey, conversation: childB });
  await f.window.pharosTransport.dispatch('assignThread', { id: bKey, conversation: childB, memberId: 'agent-a' });
  assert.equal(f.snapshots.at(-1).chatThread.defaultAssigneeMemberId, 'agent-a');
  await f.window.pharosTransport.dispatch('archiveThread', { id: bKey, conversation: childB });
  assert.equal(f.snapshots.at(-1).canSend, false);
  await f.window.pharosTransport.dispatch('reopenThread', { id: bKey, conversation: childB });
  assert.equal(f.snapshots.at(-1).canSend, true);
  await f.window.pharosTransport.dispatch('createKanbanCard', { id: bKey, conversation: childB, title: 'Parent board' });
  assert.deepEqual(f.calls.filter(call => call.method === 'PATCH').map(call => ({ path: call.path, body: call.body })), [
    { path: bPath, body: { defaultAssigneeMemberId: 'agent-a' } },
    { path: bPath, body: { status: 'archived' } },
    { path: bPath, body: { status: 'open' } },
  ]);
  assert.ok(f.calls.some(call => call.method === 'POST' && call.path === `${parentPath}/kanban` && call.body.title === 'Parent board'));
  assert.equal(f.calls.some(call => call.path.includes('/threads/') && call.path.endsWith('/kanban')), false);
});

test('GitHub subscriptions selected from a child use the canonical parent-only route', async () => {
  const f = boot();
  await settle();
  await f.window.pharosTransport.dispatch('selectTab', { tab: 'channels' });
  await f.window.pharosTransport.dispatch('selectRow', { id: aKey, conversation: childA });
  await f.window.pharosTransport.dispatch('bindChannelGitHubRepo', { id: aKey, conversation: childA, githubHost: 'github.com', repoId: '42', fullName: 'pai/owned-fixture', allowedEvents: ['pull_request'] });
  await f.window.pharosTransport.dispatch('unbindChannelGitHubRepo', { id: aKey, conversation: childA, githubHost: 'github.com', repoId: '42' });
  const mutations = f.calls.filter(call => call.path.includes('github') && call.method !== 'GET');
  assert.deepEqual(mutations.map(call => [call.method, call.path]), [
    ['POST', `${parentPath}/github-repos`], ['DELETE', `${parentPath}/github-repos/github.com/42`]
  ]);
});

test('late child events and receipts stay scoped and replayed message IDs render once', async () => {
  const f = boot();
  await settle();
  await f.window.pharosTransport.dispatch('selectTab', { tab: 'channels' });
  await f.window.pharosTransport.dispatch('selectRow', { id: aKey, conversation: childA });
  await f.window.pharosTransport.dispatch('send', { id: aKey, tab: 'channels', conversation: childA, text: 'A reply pending', targetMemberIds: [], requestID: 'event-a' });
  await f.window.pharosTransport.dispatch('selectRow', { id: bKey, conversation: childB });
  const saved = f.transcripts.get(aPath).find(message => message.id === 'sent-a');
  saved.receipt = 'consumed';
  f.sockets[0].onmessage({ data: JSON.stringify({ eventType: 'chatReceiptUpdated', conversation: childA, messageId: 'sent-a', receipt: 'consumed' }) });
  assert.deepEqual(f.snapshots.at(-1).messages.map(message => message.text), ['B_ONLY']);
  assert.equal(f.snapshots.at(-1).submissionResults[aKey].receipt, 'consumed');
  const late = message('late-a', childA, 'LATE_A_ONLY');
  f.transcripts.get(aPath).push(late);
  const event = { data: JSON.stringify({ eventType: 'chatMessageReceived', chatMessage: late }) };
  f.sockets[0].onmessage(event);
  const unread = f.snapshots.at(-1).rows.find(row => row.id === aKey).unreadCount;
  f.sockets[0].onmessage(event);
  assert.equal(f.snapshots.at(-1).rows.find(row => row.id === aKey).unreadCount, unread);
  assert.deepEqual(f.snapshots.at(-1).messages.map(message => message.text), ['B_ONLY']);
  await settle();
  await f.window.pharosTransport.dispatch('selectRow', { id: aKey, conversation: childA });
  const state = f.snapshots.at(-1);
  assert.equal(state.messages.filter(message => message.id === 'late-a').length, 1);
  assert.equal(state.messages.find(message => message.id === 'sent-a').receipt, 'consumed');
  assert.ok(f.calls.some(call => call.path === `${aPath}/members/human/ack` && call.body.upToMessageId === 'late-a'));
  assert.equal(f.calls.some(call => call.path === `${bPath}/members/human/ack` && call.body.upToMessageId === 'late-a'), false);
});

test('collapsing a Channel hides its children and returns a selected child to that Channel main stream', async () => {
  const f = boot();
  await settle();
  await f.window.pharosTransport.dispatch('selectTab', { tab: 'channels' });
  await f.window.pharosTransport.dispatch('selectRow', { id: aKey, conversation: childA });
  await f.window.pharosTransport.dispatch('toggleChannel', { conversation: main });
  assert.deepEqual(f.snapshots.at(-1).rows.map(row => row.id), [mainKey]);
  assert.deepEqual(f.snapshots.at(-1).conversation, main);
  assert.deepEqual(f.snapshots.at(-1).messages.map(message => message.text), ['MAIN_ONLY']);
  await f.window.pharosTransport.dispatch('toggleChannel', { conversation: main });
  assert.deepEqual(f.snapshots.at(-1).rows.map(row => row.id), [mainKey, aKey, bKey]);
});

test('a delayed failed send reports the original child and cannot replace another view with its error', async () => {
  const f = boot({ delaySend: true, rejectSend: true });
  await settle();
  await f.window.pharosTransport.dispatch('selectTab', { tab: 'channels' });
  await f.window.pharosTransport.dispatch('selectRow', { id: aKey, conversation: childA });
  const pending = f.window.pharosTransport.dispatch('send', { id: aKey, tab: 'channels', conversation: childA, text: 'Maybe stored in A', targetMemberIds: [], requestID: 'uncertain-a' });
  await settle();
  await f.window.pharosTransport.dispatch('selectRow', { id: bKey, conversation: childB });
  f.complete(); await pending;
  const state = f.snapshots.at(-1);
  assert.equal(state.error, null);
  assert.deepEqual(state.messages.map(message => message.text), ['B_ONLY']);
  assert.deepEqual(state.submissionResults[aKey], { requestID: 'uncertain-a', accepted: false, conversation: childA });
  assert.equal(f.calls.filter(call => call.method === 'POST' && call.path.endsWith('/messages')).length, 1, 'unknown outcomes must not trigger an automatic retry');
  await f.window.pharosTransport.dispatch('selectRow', { id: aKey, conversation: childA });
  assert.match(f.snapshots.at(-1).error, /outcome unknown/);
});

test('SuperAgent dispatch sends the shared automatic-delivery budget and explicit bound coordinator', async () => {
  const f = boot();
  await settle();
  await f.window.pharosTransport.dispatch('selectTab', { tab: 'channels' });
  await f.window.pharosTransport.dispatch('selectRow', { id: aKey, conversation: childA });
  await f.window.pharosTransport.dispatch('setChannelSuperAgent', { id: aKey, conversation: childA, mode: 'builtin', memberId: 'agent-a' });
  await f.window.pharosTransport.dispatch('dispatchSuperAgent', { id: aKey, conversation: childA, objective: 'Coordinate explicit work', maxAutomaticDeliveries: 3 });
  const configured = f.calls.find(call => call.path === `${aPath}/superagent` && call.method === 'PUT');
  assert.deepEqual(configured.body, { mode: 'builtin', memberId: 'agent-a' });
  const dispatched = f.calls.find(call => call.path === `${aPath}/superagent/dispatch`);
  assert.equal(dispatched.body.maxAutomaticDeliveries, 3);
  assert.equal(dispatched.body.objective, 'Coordinate explicit work');
  assert.ok(dispatched.body.idempotencyKey);
  assert.equal('maxRounds' in dispatched.body, false);
});
