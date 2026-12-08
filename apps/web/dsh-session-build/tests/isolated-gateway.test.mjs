import test from 'node:test'
import assert from 'node:assert/strict'
import { createHostGateway } from '../src/pharos-host/dsh-gateway.js'

const tick = () => new Promise(resolve => setTimeout(resolve, 20))
test('isolated subpath intercepts the stock relative RPC and mux paths', async () => {
  const oldFetch = globalThis.fetch, oldSocket = globalThis.WebSocket, oldLocation = globalThis.location
  const api = { listSessions: async () => [{ sessionId: 's', status: 'idle', workspacePath: '/', updatedAt: '2026-01-01T00:00:00Z' }], progress: async () => ({}), config: async () => ({}), openEvents: () => () => {} }
  globalThis.location = { href: 'http://localhost/dsh-session/index.html' }
  const gateway = createHostGateway({ api, chrome: {}, hostRemotePrefix: '/dsh-session' })
  try {
    gateway.install()
    const response = await fetch('api/session/list', { method: 'POST', body: JSON.stringify({ rpcId: 'r', payload: { args: {} } }) })
    assert.equal((await response.json()).result.value.items[0].sessionId, 's')
    const socket = new WebSocket('ws://localhost/dsh-session/api/remote.mux')
    await tick()
    assert.equal(socket.readyState, 1)
    socket.close()
  } finally { globalThis.fetch = oldFetch; globalThis.WebSocket = oldSocket; globalThis.location = oldLocation }
})
test('session resync refetches canonical history and asks the client to reopen its follow stream', async () => {
  const oldFetch = globalThis.fetch, oldSocket = globalThis.WebSocket
  let events
  let reads = 0
  const recovered = []
  let turns = []
  const session = { sessionId: 's', machineId: 'm', title: 'Session', workspacePath: '/', status: 'idle', updatedAt: '2026-01-01T00:00:00Z' }
  const api = {
    listSessions: async () => [session], progress: async () => ({}), config: async () => ({}),
    history: async () => { reads += 1; return structuredClone(turns) },
    surface: async () => null, interactions: async () => ({ approvals: [], questions: [] }),
    openEvents: handlers => { events = handlers; return () => {} },
  }
  const gateway = createHostGateway({ api, chrome: {}, sessionScopedEvents: true, strictHistory: true, resyncSession: async id => { recovered.push(id) } })
  try {
    gateway.install()
    await gateway.openStreamForTest('workspace', 'workspace/follow', {}, { keep: true })
    const frames = await gateway.openStreamForTest('follow', 'session/follow', { request: { address: { kind: 'session', sessionId: 's' } } }, { keep: true })
    assert.equal(frames.filter(frame => frame.streamId === 'follow').length, 1)
    assert.equal(frames[0].value.type, 'snapshot')
    turns = [{ turnId: 't1', sessionId: 's', turnNumber: 1, status: 'completed', createdAt: '2026-01-01T00:00:00Z', assistantText: ['real history'] }]
    events.onEvent({ eventType: 'sessionResyncRequired', sessionId: 's' })
    await tick()
    assert.equal(reads, 2)
    assert.equal(frames.filter(frame => frame.streamId === 'follow').length, 1)
    assert.deepEqual(recovered, ['s'])
    const reopened = await gateway.openStreamForTest('reopened', 'session/follow', { request: { address: { kind: 'session', sessionId: 's' } } }, { keep: true })
    assert.equal(reopened[0].value.type, 'snapshot')
    assert.ok(JSON.stringify(reopened[0]).includes('real history'))
    events.onEvent({ eventType: 'sessionResyncRequired', sessionId: 'other' })
    await tick()
    assert.equal(reads, 2)
    assert.equal(frames.filter(frame => frame.streamId === 'follow').length, 1)
  } finally {
    globalThis.fetch = oldFetch
    globalThis.WebSocket = oldSocket
    gateway.disposeTestSockets()
  }
})

test('decision uses the version actually shown even when the owner card changes', async () => {
  const oldFetch = globalThis.fetch, oldSocket = globalThis.WebSocket
  const calls = []
  let revision = 1
  const session = { sessionId: 's', machineId: 'm', title: 'Session', workspacePath: '/', status: 'idle', updatedAt: '2026-01-01T00:00:00Z' }
  const api = {
    listSessions: async () => [session], progress: async () => ({}), config: async () => ({}),
    interactions: async () => ({ approvals: [{ approvalId: 'a', sessionId: 's', state: 'pending', revision, fingerprint: `f${revision}`, deliveryState: 'pending', withdrawn: false, kind: { type: 'toolPermission', toolName: 'shell', params: { command: 'echo visible' } } }], questions: [] }),
    resolveApproval: async (...args) => { calls.push(args); return { deliveryState: 'acknowledged' } },
    openEvents: () => () => {},
  }
  const gateway = createHostGateway({ api, chrome: {}, fencedInteractions: true })
  try {
    gateway.install()
    await gateway.openStreamForTest('workspace', 'workspace/follow', {}, { keep: true })
    const frames = await gateway.openStreamForTest('events', '$events', {}, { keep: true })
    const card = frames.find(frame => frame.value?.event === 'approval/request')
    assert.ok(card)
    assert.match(card.value.request.reason, /echo visible/)
    revision = 2
    const response = await fetch('/api/$events/result', { method: 'POST', body: JSON.stringify({ rpcId: 'r', payload: { args: { eventId: card.value.eventId, outcome: { kind: 'result', value: 'allowed-once' } } } }) })
    assert.equal((await response.json()).result.ok, true)
    assert.deepEqual(calls, [['s', 'a', 'allowedOnce', { revision: 1, fingerprint: 'f1' }]])
  } finally { globalThis.fetch = oldFetch; globalThis.WebSocket = oldSocket; gateway.disposeTestSockets() }
})

test('unsupported mutations and unknown operations fail on the wire while supported calls retain their semantics', async () => {
  const oldFetch = globalThis.fetch, oldSocket = globalThis.WebSocket, oldLocation = globalThis.location
  const sent = []
  const session = { sessionId: 's', status: 'idle', workspacePath: '/', updatedAt: '2026-01-01T00:00:00Z' }
  const api = {
    listSessions: async () => [session], progress: async () => ({}), config: async () => ({}),
    sendMessage: async (...args) => { sent.push(args); return { sessionId: 's', turnId: 'turn', status: 'completed' } },
    openEvents: () => () => {},
  }
  globalThis.location = { href: 'http://localhost/dsh-session/index.html' }
  const gateway = createHostGateway({ api, chrome: {}, hostRemotePrefix: '/dsh-session', retainedTerminalOnly: true })
  const rpc = async (method, args = {}) => {
    const response = await fetch(`api/${method}`, { method: 'POST', body: JSON.stringify({ rpcId: 'r', payload: { args } }) })
    assert.equal(response.status, 200)
    const envelope = await response.json()
    assert.equal(envelope.rpcId, 'r')
    return envelope.result
  }
  try {
    gateway.install()
    for (const method of ['session/rename', 'workspace/archiveSession', 'session/fork', 'unknown/action', 'session/create']) {
      const result = await rpc(method, { sessionId: 's' })
      assert.equal(result.ok, false, method)
      assert.equal(result.error.code, 'gateway/unsupported', method)
      assert.equal('value' in result, false, method)
    }
    const list = await rpc('session/list')
    assert.equal(list.ok, true)
    assert.equal(list.value.items[0].sessionId, 's')
    const prompt = await rpc('session/prompt', { request: { sessionId: 's', requestId: 'request-1', mode: 'queue', content: [{ type: 'text', text: 'synthetic' }] } })
    assert.equal(prompt.ok, true)
    assert.deepEqual(prompt.value, { accepted: true })
    assert.deepEqual(sent, [['s', 'synthetic', { requestId: 'request-1', mode: 'queue' }]])
    for (const [method, args] of [['terminal/rename', { id: 'terminal', title: 'local title' }], ['terminal/close', { agentId: 's', id: 'terminal' }]]) {
      const result = await rpc(method, args)
      assert.equal(result.ok, true, method)
      assert.equal('value' in result, false, method)
    }
  } finally {
    globalThis.fetch = oldFetch; globalThis.WebSocket = oldSocket; globalThis.location = oldLocation
    gateway.disposeTestSockets()
  }
})
test('cancel returns the real nonterminal receipt without inventing acceptance', async () => {
  const oldFetch=globalThis.fetch, oldSocket=globalThis.WebSocket, oldLocation=globalThis.location
  let calls=0
  const receipt={sessionId:'s',operationId:'stop',requestId:'request',turnId:'t',state:'unknown',terminalStatus:null}
  const api={openEvents:()=>()=>{},stopSession:async id=>{assert.equal(id,'s');calls++;return receipt}}
  globalThis.location={href:'http://localhost/dsh-session/index.html'}
  const gateway=createHostGateway({api,chrome:{},hostRemotePrefix:"/dsh-session"})
  try {
    gateway.install()
    const response=await fetch('api/session/cancel',{method:'POST',body:JSON.stringify({rpcId:'r',payload:{args:{sessionId:'s'}}})})
    const body=await response.json()
    assert.deepEqual(body.result.value,receipt)
    assert.equal(calls,1)
  } finally {gateway.disposeTestSockets();globalThis.fetch=oldFetch;globalThis.WebSocket=oldSocket;globalThis.location=oldLocation}
})

test('session snapshot projects the agent plan as todos', async () => {
  const { projectionValues } = await import('../src/pharos-host/map-session.js')
  const values = projectionValues(
    { sessionId: 's' },
    [],
    { goal: { objective: 'Ship parity', status: 'active' }, todos: [
      { text: 'read history', status: 'completed' },
      { text: 'send message', status: 'inProgress' },
    ] },
    { mode: 'safe' },
  )
  assert.deepEqual(values.todos.map(todo => [todo.content, todo.status]), [['read history', 'completed'], ['send message', 'in_progress']])
  assert.deepEqual(values.goal, { objective: 'Ship parity', status: 'active' })
})
