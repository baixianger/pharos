import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import vm from 'node:vm';

const source = await readFile(new URL('../../webui/transport.js', import.meta.url), 'utf8');
const samples = JSON.parse(await readFile(process.env.PHAROS_KANBAN_CONTRACT_SAMPLES, 'utf8'));
const board = samples.find(s => s.schema === 'ChannelKanbanBoard' && s.body.cards.length).body;
const card = samples.find(s => s.schema === 'ChannelKanbanCard' && s.body.assigneeMemberId).body;
const cleared = samples.find(s => s.schema === 'ChannelKanbanCard' && !('assigneeMemberId' in s.body)).body;
const empty = samples.find(s => s.schema === 'ChannelKanbanBoard' && !s.body.cards.length).body;
const channelId = card.channelId, cardId = card.cardId;
const base = `/api/v1/channels/${encodeURIComponent(channelId)}`;
const conversation = { kind: 'channel', channelId };
const key = JSON.stringify(['channel', channelId]);
const settle = () => new Promise(resolve => setImmediate(resolve));

test('existing transport consumes real Kanban router samples and emits CRUD requests', async () => {
  let cards = [card];
  const calls = [], snapshots = [];
  const ok = body => ({ok: true, json: async () => body});
  const fetch = async (path, options = {}) => {
    const method = options.method || 'GET';
    calls.push({path, method, body: options.body ? JSON.parse(options.body) : null});
    if (path === '/api/v1/sessions') return ok([]);
    if (path === '/api/v1/channels') return ok({channels:[{channelId, title:'Contract', memberIds:['human']}]});
    if (path === `${base}/threads`) return ok({threads:[]});
    if (path === `${base}/messages`) return ok({messages:[]});
    if (path === `${base}/members`) return ok({members:[]});
    if (path === `${base}/bindings`) return ok({bindings:[]});
    if (path === `${base}/kanban` && method === 'GET') return ok({...board, cards});
    if (path === `${base}/kanban` && method === 'POST') { cards = [card]; return ok(card); }
    if (path === `${base}/kanban/${encodeURIComponent(cardId)}` && method === 'PATCH') { cards = [cleared]; return ok(cleared); }
    if (path === `${base}/kanban/${encodeURIComponent(cardId)}` && method === 'DELETE') { cards = []; return ok(empty); }
    return ok({});
  };
  const window = {pharosWorkspace:{update:s => snapshots.push(JSON.parse(JSON.stringify(s)))}};
  class WebSocket { constructor() {} }
  vm.runInNewContext(source, {window, fetch, WebSocket, URL, encodeURIComponent, setTimeout, clearTimeout,
    document:{getElementById:()=>({})}, matchMedia:()=>({matches:false}), location:{protocol:'http:',host:'fixture.invalid'}});
  window.pharosTransport.start(); await settle();
  await window.pharosTransport.dispatch('selectTab',{tab:'channels'}); await settle();
  assert.deepEqual(snapshots.at(-1).channelKanbanCards, [card]);
  await window.pharosTransport.dispatch('createKanbanCard',{id:key,conversation,title:' Decision ',assigneeMemberId:'human'});
  assert.deepEqual(calls.find(c=>c.method==='POST' && c.path===`${base}/kanban`).body,{title:'Decision',assigneeMemberId:'human'});
  await window.pharosTransport.dispatch('updateKanbanCard',{id:key,conversation,cardId,assigneeMemberId:'',sessionId:null});
  assert.deepEqual(calls.find(c=>c.method==='PATCH' && c.path.endsWith(encodeURIComponent(cardId))).body,{assigneeMemberId:'',sessionId:null});
  assert.deepEqual(snapshots.at(-1).channelKanbanCards, [cleared]);
  await window.pharosTransport.dispatch('deleteKanbanCard',{id:key,conversation,cardId});
  assert.deepEqual(snapshots.at(-1).channelKanbanCards, []);
  assert.ok(calls.some(c=>c.method==='DELETE' && c.path===`${base}/kanban/${encodeURIComponent(cardId)}`));
});
