import assert from 'node:assert/strict'
import test from 'node:test'
import net from 'node:net'
import { mkdtemp, rm } from 'node:fs/promises'
import path from 'node:path'
import { apply } from './index.mjs'
import { PharosRuntimeClient } from './runtime-client.mjs'

async function runtimeFixture(t, handler) {
  const dir = await mkdtemp('/private/tmp/pharos-dsh-')
  const socketPath = path.join(dir, 'rpc.sock')
  const requests = []
  const sockets = new Set()
  const server = net.createServer(socket => {
    sockets.add(socket)
    socket.on('close', () => sockets.delete(socket))
    let input = ''
    socket.setEncoding('utf8')
    socket.on('data', chunk => { input += chunk })
    socket.on('end', () => {
      const request = JSON.parse(input)
      requests.push(request)
      const result = handler(request)
      socket.end(JSON.stringify({ jsonrpc: '2.0', id: request.id, result }))
    })
  })
  await new Promise((resolve, reject) => { server.once('error', reject); server.listen(socketPath, resolve) })
  t.after(async () => {
    for (const socket of sockets) socket.destroy()
    await new Promise(resolve => server.close(resolve))
    await rm(dir, { recursive: true })
  })
  return { requests, socketPath }
}

test('explicit chat replies preserve exact parent, capability and retry identity over the runtime socket', async t => {
  const fixture = await runtimeFixture(t, request => ({ id: 'reply-stable', conversation: request.params.conversation }))
  const client = new PharosRuntimeClient({ socketPath: fixture.socketPath })
  const input = {
    conversation: { kind: 'thread', channelId: 'parent A/&', threadId: 'child B/%' },
    asMember: 'agent-1', memberToken: 'synthetic-test-capability', text: 'explicit answer',
    messageId: 'original-1', targetMemberIds: ['agent-2'],
  }
  const result = await client.chatReply(input)
  assert.deepEqual(result, { id: 'reply-stable', conversation: input.conversation })
  await client.chatReply(input)
  assert.deepEqual(fixture.requests.map(({ method, params }) => ({ method, params })), [
    { method: 'chat.reply', params: input }, { method: 'chat.reply', params: input },
  ])
  for (const invalid of [
    { ...input, conversation: { kind: 'thread', threadId: 'child' } },
    { ...input, conversation: { kind: 'channel', channelId: 'p', threadId: 'child' } },
    { ...input, memberToken: '' }, { ...input, asMember: 'human' },
    { ...input, messageId: undefined }, { room: 'old', asMember: 'agent-1', text: 'no' },
  ]) await assert.rejects(async () => client.chatReply(invalid), /explicit chat reply/i)
  assert.equal(fixture.requests.length, 2, 'invalid input must fail before opening the socket')
})

test('a claimed native DSH delivery and completed assistant turn never automatically publishes chat text', async t => {
  const handlers = new Map()
  let delivered = false
  let consumed
  const done = new Promise(resolve => { consumed = resolve })
  const fixture = await runtimeFixture(t, ({ method, params }) => {
    if (method === 'conversation.register') return { id: 'native-session-1' }
    if (method === 'delivery.poll') {
      if (delivered) return []
      delivered = true
      return [{ id: 'transport-1', payload: JSON.stringify({ room: 'old-room', messageID: 'original-1', sender: 'human', body: 'native input' }) }]
    }
    if (method === 'delivery.ack' && params.state === 'consumed') consumed()
    return { ok: true }
  })
  const previous = process.env.PHAROS_RUNTIME_SOCKET
  process.env.PHAROS_RUNTIME_SOCKET = fixture.socketPath
  t.after(() => { if (previous === undefined) delete process.env.PHAROS_RUNTIME_SOCKET; else process.env.PHAROS_RUNTIME_SOCKET = previous })
  const emit = (name, ...args) => { for (const handler of handlers.get(name) ?? []) handler(...args) }
  const agent = {
    session: { id: 'dsh-session-1', meta: { cwd: '/synthetic/workspace' } }, status: 'idle',
    followup(message) {
      emit('agent/inbox/claimed', { agent, message, turn: 7 })
      emit('session/event', agent.session, { type: 'assistant/message', data: { turn: 7, message: { content: [{ type: 'text', text: 'Private native Session answer' }] } } })
      emit('session/event', agent.session, { type: 'turn/end', data: { turn: 7, reason: { kind: 'completed' } } })
    },
  }
  apply({
    agents: { list: () => [agent] },
    on(name, handler) { handlers.set(name, [...(handlers.get(name) ?? []), handler]) },
    effect(start) { const stop = start(); t.after(stop) },
  })
  await Promise.race([done, new Promise((_, reject) => { const timer = setTimeout(() => reject(new Error('delivery did not reach the durable inbox')), 2000); timer.unref() })])
  await new Promise(resolve => setTimeout(resolve, 30))
  assert.equal(delivered, true)
  assert.equal(fixture.requests.some(request => ['thread.reply', 'chat.reply'].includes(request.method)), false)
  assert.equal(fixture.requests.some(request => request.method === 'conversation.state'), true)
})
