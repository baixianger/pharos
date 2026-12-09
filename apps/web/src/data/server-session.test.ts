// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest'
import { createServerSession } from './server-session'
const scope = { tenant: 'tenant', principal: 'user', authorizationRevision: 1, session: { sessionId: 'session', name: 'Session' } }
const selection = { nodeId: 'node', sessionId: 'session' }
afterEach(() => { localStorage.clear(); vi.unstubAllGlobals() })
it('shares overlapping history reads and permits a fresh read after failure', async () => {
  let finish!: (value: Response) => void
  const fetcher = vi.fn(() => new Promise<Response>(resolve => { finish = resolve }))
  const client = createServerSession(scope, selection, fetcher)
  const first = client.invoke('history', ['session'])
  const second = client.invoke('history', ['session'])
  expect(fetcher).toHaveBeenCalledTimes(1)
  const result = Promise.allSettled([first, second])
  finish(Response.json({ error: { code: 'executionFailed' } }, { status: 502 }))
  expect((await result).every(item => item.status === 'rejected')).toBe(true)
  const recovery = client.invoke('history', ['session'])
  expect(fetcher).toHaveBeenCalledTimes(2)
  finish(Response.json([]))
  expect(await recovery).toEqual([])
  client.close()
})
it('keeps an uncertain send across reload and checks the same receipt without resending', async () => {
  const fetcher = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === 'POST') throw new TypeError('lost')
    expect(String(input)).toContain('/requests/request-a')
    return Response.json({ sessionId: 'session', requestId: 'request-a', state: 'running', turn: null })
  })
  const first = createServerSession(scope, selection, fetcher)
  await expect(first.invoke('sendMessage', ['session', 'hello', { requestId: 'request-a' }])).rejects.toThrow()
  first.close()
  const next = createServerSession(scope, selection, fetcher)
  expect(await next.invoke('recoverSubmission', ['session'])).toEqual({ state: 'pending' })
  await expect(next.invoke('sendMessage', ['session', 'again', {}])).rejects.toThrow('uncertain')
  expect(fetcher.mock.calls.filter(([,init]) => init?.method === 'POST')).toHaveLength(1)
  expect(fetcher.mock.calls[0][1]).toMatchObject({ credentials: 'include' })
})
it('correlates stop with the active request and checks the same interrupt after a lost response', async () => {
  let finish!: (value: Response) => void; let operation = ''
  const fetcher = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (String(input).endsWith('/messages')) return new Promise<Response>(resolve => { finish = resolve })
    if (String(input).endsWith('/interrupt-request')) { const body = JSON.parse(String(init?.body)); expect(body.requestId).toBe('req'); operation = body.interruptOperationId; throw new TypeError('lost') }
    expect(String(input)).toContain(`/interrupt-operations/${operation}`)
    return Response.json({ sessionId: 'session', requestId: 'req', operationId: operation, turnId: 'turn', state: 'unknown', terminalStatus: null })
  })
  const client = createServerSession(scope, selection, fetcher)
  const sending = client.invoke('sendMessage', ['session', 'hello', { requestId: 'req' }])
  await vi.waitFor(() => expect(finish).toBeTypeOf('function'))
  expect(await client.invoke('stopSession', ['session'])).toMatchObject({ state: 'unknown', requestId: 'req' })
  expect(await client.invoke('stopSession', ['session'])).toMatchObject({ operationId: operation })
  expect(fetcher.mock.calls.filter(([url]) => String(url).endsWith('/interrupt-request'))).toHaveLength(1)
  finish(Response.json({ sessionId: 'session', turnId: 'turn', status: 'cancelled' })); await sending
})
it('requires an initial resync and closes on an event sequence gap', () => {
  class Socket { static instance: Socket; onmessage: ((event: {data: string}) => void) | null = null; onerror: (() => void) | null = null; onclose: (() => void) | null = null; close = vi.fn(); url: URL; constructor(url: URL) { this.url = url; Socket.instance = this } }
  vi.stubGlobal('WebSocket', Socket)
  const client = createServerSession(scope, selection); const onFrame = vi.fn(); const onError = vi.fn(); const onClose = vi.fn()
  client.openStream('session-events', null, null, { onFrame, onError, onClose })
  const socket = Socket.instance
  expect(String(socket.url)).toContain('/tenants/tenant/nodes/node/sessions/session/events')
  socket.onmessage?.({ data: JSON.stringify({ eventType: 'sessionResyncRequired', sessionId: 'session', seq: 0 }) })
  socket.onmessage?.({ data: JSON.stringify({ eventType: 'sessionUpdated', session: { sessionId: 'session' }, seq: 2 }) })
  expect(onFrame).toHaveBeenCalledTimes(1); expect(onError).toHaveBeenCalledTimes(1); expect(onClose).toHaveBeenCalledTimes(1); expect(socket.close).toHaveBeenCalledTimes(1)
})
it('accepts turnUpdated frames as session-scoped progress', () => {
  class Socket { static instance: Socket; onmessage: ((event: {data: string}) => void) | null = null; onerror: (() => void) | null = null; onclose: (() => void) | null = null; close = vi.fn(); constructor(_url: URL) { Socket.instance = this } }
  vi.stubGlobal('WebSocket', Socket)
  const client = createServerSession(scope, selection); const onFrame = vi.fn(); const onError = vi.fn(); const onClose = vi.fn()
  client.openStream('session-events', null, null, { onFrame, onError, onClose })
  const socket = Socket.instance
  socket.onmessage?.({ data: JSON.stringify({ eventType: 'sessionResyncRequired', sessionId: 'session', seq: 0 }) })
  socket.onmessage?.({ data: JSON.stringify({ eventType: 'turnUpdated', turn: { sessionId: 'session', turnId: 'turn-1' }, seq: 1 }) })
  expect(onFrame).toHaveBeenCalledTimes(2)
  expect(onError).not.toHaveBeenCalled()
  client.close()
})
it('encodes canonical node and colon-containing session IDs in HTTP and event URLs', async () => {
  const fetcher = vi.fn(async (input: RequestInfo | URL) => { void input; return Response.json([]) })
  class Socket { static address = ''; onmessage = null; onerror = null; onclose = null; close() {} constructor(url: URL) { Socket.address = String(url) } }
  vi.stubGlobal('WebSocket', Socket)
  const client = createServerSession({ ...scope, session: { sessionId: 'codex:abc' } }, { nodeId: 'machine:one', sessionId: 'codex:abc' }, fetcher)
  await client.invoke('history', ['codex:abc'])
  expect(String(fetcher.mock.calls[0][0])).toContain('/nodes/machine%3Aone/sessions/codex%3Aabc/history')
  client.openStream('session-events', null, null, { onFrame: vi.fn(), onError: vi.fn(), onClose: vi.fn() })
  expect(Socket.address).toContain('/nodes/machine%3Aone/sessions/codex%3Aabc/events')
  client.close()
})

it('releases a proven pre-dispatch refusal but keeps an ambiguous 503 fenced', async () => {
  const messages = [
    () => Response.json({error:{code:'notDispatched'}}, {status:503}),
    () => Response.json({sessionId:'session',turnId:'t',status:'completed'}),
    () => Response.json({error:{code:'unavailable'}}, {status:503}),
  ]
  let sent = 0
  const fetcher = vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input)
    if (url.endsWith('/delivery-options')) return Response.json({ mode: 'live' })
    if (url.endsWith('/messages')) return messages[Math.min(sent++, messages.length - 1)]()
    if (url.includes('/requests/unknown')) return Response.json({sessionId:'session',requestId:'unknown',state:'not_found',turn:null})
    return Response.json({})
  })
  const client = createServerSession(scope, selection, fetcher)
  await expect(client.invoke('sendMessage', ['session','draft',{requestId:'first'}])).rejects.toThrow('503')
  expect(await client.invoke('recoverSubmission', ['session'])).toEqual({state:'none'})
  await expect(client.invoke('sendMessage', ['session','draft',{requestId:'second'}])).resolves.toMatchObject({turnId:'t'})
  await expect(client.invoke('sendMessage', ['session','draft',{requestId:'unknown'}])).rejects.toThrow('uncertain')
  expect(await client.invoke('recoverSubmission', ['session'])).toEqual({state:'pending'})
  await expect(client.invoke('sendMessage', ['session','draft',{}])).rejects.toThrow('uncertain')
})

it('forwards interactions and config reads to the remote session', async () => {
  const fetcher = vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input)
    if (url.endsWith('/interactions')) return Response.json({ approvals: [], questions: [] })
    if (url.endsWith('/config')) return Response.json({ sessionId: 'session' })
    return Response.json([])
  })
  const client = createServerSession(scope, selection, fetcher)
  await expect(client.invoke('interactions', ['session'])).resolves.toMatchObject({ approvals: [], questions: [] })
  await expect(client.invoke('config', ['session'])).resolves.toMatchObject({ sessionId: 'session' })
})

it('forwards progress reads to the remote session', async () => {
  const fetcher = vi.fn(async (input: RequestInfo | URL) => String(input).endsWith('/progress')
    ? Response.json({ goal: null, todos: [{ text: 'read history', status: 'inProgress' }] })
    : Response.json([]))
  const client = createServerSession(scope, selection, fetcher)
  await expect(client.invoke('progress', ['session'])).resolves.toMatchObject({ todos: [{ text: 'read history', status: 'inProgress' }] })
  expect(fetcher.mock.calls.some(([url]) => String(url).endsWith('/progress'))).toBe(true)
})

it('refuses to send into a read-only Session', async () => {
  const fetcher = vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input)
    if (url.endsWith('/delivery-options')) return Response.json({ sessionId: 'session', provider: 'claude', mode: 'readOnly', reason: 'notOwned' })
    return Response.json({})
  })
  const client = createServerSession(scope, selection, fetcher)
  await expect(client.invoke('sendMessage', ['session', 'hello', { requestId: 'readonly-1' }])).rejects.toThrow('read-only')
  expect(fetcher.mock.calls.some(([url]) => String(url).endsWith('/messages'))).toBe(false)
})
