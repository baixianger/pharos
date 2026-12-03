import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createOwnerSession } from './owner-session'

const connection = { source: 'node-owner' as const, endpoint: 'https://owner.example', principalId: 'p', nodeId: 'm', authorizationRevision: 'r1', bearerToken: 'private' }
const selection = { nodeId: 'm', sessionId: 's' }
function fixture(send?: () => Promise<Response>) {
  return vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input)
    if (url.endsWith('/hosts')) return Response.json({ hosts: [{ nodeId: 'm', isThisHost: true }] })
    if (url.endsWith('/machines/m/sessions')) return Response.json({ machineId: 'm', sessions: [{ nodeId: 'm', sessionId: 's', title: 'Session' }] })
    if (url.endsWith('/messages')) return send ? send() : Response.json({ sessionId: 's', turnId: 'turn', status: 'completed' })
    return Response.json([{ turnId: 't' }])
  }) as unknown as typeof fetch
}
describe('owner session', () => {
  beforeEach(() => {
    const values = new Map<string, string>()
    vi.stubGlobal('localStorage', { get length() { return values.size }, key: (index: number) => Array.from(values.keys())[index] ?? null, getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => values.set(key, value), removeItem: (key: string) => values.delete(key) })
  })
  afterEach(() => vi.unstubAllGlobals())
  it('binds requests to verified local host and selected session', async () => {
    const fetcher = fixture(); const client = createOwnerSession(connection, selection, fetcher)
    await expect(client.invoke('history', ['other'])).rejects.toThrow('scope mismatch')
    expect(await client.invoke('history', ['s'])).toEqual([{ turnId: 't' }])
    expect(fetcher).toHaveBeenLastCalledWith('https://owner.example/api/v1/sessions/s/history', expect.objectContaining({ credentials: 'omit', headers: { Authorization: 'Bearer private' } }))
    expect(() => createOwnerSession(connection, { nodeId: 'other', sessionId: 's' })).toThrow()
    await expect(client.invoke('stopSession', ['s'])).rejects.toThrow('No current request')
    client.close()
  })
  it('reconciles a lost stop response by GET and reload never reposts', async () => {
    let started!: () => void; const sent = new Promise<void>(resolve => { started = resolve })
    let release!: (v: Response) => void; const pendingSend = new Promise<Response>(resolve => { release = resolve })
    let requestId = ''; let operationId = ''; let posts = 0; let gets = 0
    const base = fixture()
    const fetcher = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const path = String(input)
      if (path.endsWith('/messages')) { requestId = JSON.parse(String(init?.body)).requestId; started(); return pendingSend }
      if (path.endsWith('/interrupt-request')) { const body=JSON.parse(String(init?.body)); posts++; expect(body.requestId).toBe(requestId); operationId=body.interruptOperationId; throw new TypeError('lost response') }
      if (path.includes('/interrupt-operations/')) { gets++; return Response.json({sessionId:'s',operationId,requestId,turnId:'t',state:'unknown',terminalStatus:null}) }
      return base(input,init)
    }) as unknown as typeof fetch
    const client=createOwnerSession(connection,selection,fetcher)
    const sending=client.invoke('sendMessage',['s','hello',{}]); await sent
    expect(await client.invoke('stopSession',['s'])).toMatchObject({state:'unknown',requestId,operationId})
    expect(posts).toBe(1); expect(gets).toBe(1)
    client.close(); release(Response.json({sessionId:'s',turnId:'t',status:'cancelled'})); await sending.catch(() => {})
    const reopened=createOwnerSession(connection,selection,fetcher)
    expect(await reopened.invoke('recoverInterrupt',['s'])).toMatchObject({state:'unknown',operationId})
    expect(posts).toBe(1); expect(gets).toBe(2)
    await expect(reopened.invoke('stopSession',['s'])).rejects.toThrow('No current request')
    reopened.close()
  })
  it('never reposts after lost stop response and not-found recovery', async () => {
    let started!: () => void; const sent = new Promise<void>(resolve => { started = resolve })
    let release!: (v: Response) => void; const pending = new Promise<Response>(resolve => { release = resolve })
    let requestId = ''; let operationId = ''; let posts = 0; let gets = 0
    const base = fixture()
    const fetcher = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const path = String(input)
      if (path.endsWith('/messages')) { requestId = JSON.parse(String(init?.body)).requestId; started(); return pending }
      if (path.endsWith('/interrupt-request')) { posts++; operationId = JSON.parse(String(init?.body)).interruptOperationId; throw new TypeError('lost response') }
      if (path.includes('/interrupt-operations/')) { gets++; return Response.json({sessionId:'s',operationId,requestId:null,turnId:null,state:'not_found',terminalStatus:null}) }
      return base(input,init)
    }) as unknown as typeof fetch
    const client = createOwnerSession(connection,selection,fetcher)
    const sending = client.invoke('sendMessage',['s','hello',{}]); await sent
    await expect(client.invoke('stopSession',['s'])).rejects.toThrow('Interrupt outcome is unknown')
    await expect(client.invoke('stopSession',['s'])).rejects.toThrow('Interrupt outcome is unknown')
    expect(posts).toBe(1); expect(gets).toBe(2); expect(operationId).not.toBe(requestId)
    client.close(); release(Response.json({sessionId:'s',turnId:'t',status:'cancelled'})); await sending.catch(() => {})
  })
  it('concurrent stop clicks dispatch once and otherwise only read', async () => {
    let started!: () => void; const sent = new Promise<void>(resolve => { started = resolve })
    let releaseSend!: (value: Response) => void; const pendingSend = new Promise<Response>(resolve => { releaseSend = resolve })
    let releasePost!: (value: Response) => void; const pendingPost = new Promise<Response>(resolve => { releasePost = resolve })
    let postStarted!: () => void; const postEntered = new Promise<void>(resolve => { postStarted = resolve })
    let posts = 0; let gets = 0; let op = ''; let requestId = ''
    const base = fixture()
    const fetcher = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const path = String(input)
      if (path.endsWith('/messages')) { requestId = JSON.parse(String(init?.body)).requestId; started(); return pendingSend }
      if (path.endsWith('/interrupt-request')) { posts++; op = JSON.parse(String(init?.body)).interruptOperationId; postStarted(); return pendingPost }
      if (path.includes('/interrupt-operations/')) { gets++; return Response.json({sessionId:'s',operationId:op,requestId,turnId:'t',state:'unknown',terminalStatus:null}) }
      return base(input,init)
    }) as unknown as typeof fetch
    const client = createOwnerSession(connection,selection,fetcher)
    const sending = client.invoke('sendMessage',['s','hello',{}]); await sent
    const first = client.invoke('stopSession',['s']); await postEntered
    await expect(client.invoke('stopSession',['s'])).resolves.toMatchObject({state:'unknown'})
    releasePost(Response.json({sessionId:'s',operationId:op,requestId,turnId:'t',state:'unknown',terminalStatus:null}))
    await expect(first).resolves.toMatchObject({state:'unknown'}); expect(posts).toBe(1); expect(gets).toBe(1)
    releaseSend(Response.json({sessionId:'s',turnId:'t',status:'completed'})); await sending; client.close()
  })
  it('retains both generations for scoped GET recovery without replay', async () => {
    const releases: Array<(response: Response) => void> = []
    const starts: Array<() => void> = []
    const bodies: Array<{requestId: string; interruptOperationId: string}> = []
    const reads: string[] = []; let deny = false; const base = fixture()
    const fetcher = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const path = String(input)
      if (path.endsWith('/messages')) { starts.shift()?.(); return new Promise<Response>(resolve => releases.push(resolve)) }
      if (path.endsWith('/interrupt-request')) { bodies.push(JSON.parse(String(init?.body))); throw new TypeError('lost response') }
      if (path.includes('/interrupt-operations/')) {
        const operationId = decodeURIComponent(path.split('/').pop()!); reads.push(operationId)
        if (deny) return Response.json({error:{code:'unauthorized'}},{status:401})
        const body = bodies.find(item => item.interruptOperationId === operationId)!
        return Response.json({sessionId:'s',operationId,requestId:body.requestId,turnId:'t',state:'unknown',terminalStatus:null})
      }
      return base(input,init)
    }) as unknown as typeof fetch
    const client = createOwnerSession(connection,selection,fetcher)
    for (const requestId of ['request-a','request-b']) {
      const started = new Promise<void>(resolve => starts.push(resolve))
      const sending = client.invoke('sendMessage',['s','hello',{requestId}]); await started
      await expect(client.invoke('stopSession',['s'])).resolves.toMatchObject({state:'unknown',requestId})
      releases.shift()!(Response.json({sessionId:'s',turnId:'t',status:'completed'})); await sending
    }
    expect(bodies).toHaveLength(2); expect(bodies[0].requestId).toBe('request-a'); expect(bodies[1].requestId).toBe('request-b')
    expect(bodies[0].interruptOperationId).not.toBe(bodies[1].interruptOperationId)
    // An old single-slot record can coexist with its new per-operation copy.
    const names = Array.from({length: localStorage.length}, (_, i) => localStorage.key(i)!)
    const entry = names.find(name => name.includes('.interrupt.op.') && localStorage.getItem(name)?.includes('request-a'))!
    const legacyKey = entry.slice(0, entry.indexOf('.op.'))
    localStorage.setItem(legacyKey, localStorage.getItem(entry)!)
    client.close(); reads.length = 0
    const rejected = createOwnerSession(connection,selection,fetcher)
    deny = true; await expect(rejected.invoke('recoverInterrupts',['s'])).rejects.toThrow('401'); rejected.close()
    expect(localStorage.getItem(legacyKey)).toContain('request-a')
    deny = false; reads.length = 0
    const reopened = createOwnerSession({...connection, authorizationRevision:'r2', bearerToken:'new-token'},selection,fetcher)
    const receipts = await reopened.invoke('recoverInterrupts',['s']) as Array<{requestId:string;operationId:string}>
    expect(receipts.map(r => [r.requestId,r.operationId])).toEqual(bodies.map(b => [b.requestId,b.interruptOperationId]))
    expect(reads).toEqual(bodies.map(b => b.interruptOperationId)); expect(bodies).toHaveLength(2)
    await expect(reopened.invoke('recoverInterrupt',['s',bodies[0].interruptOperationId])).resolves.toMatchObject({requestId:'request-a'})
    reopened.close()
  })
  it('rejects an endpoint for a different owner before session data', async () => {
    const fetcher = vi.fn(async () => Response.json({ hosts: [{ nodeId: 'm', isThisHost: false }] })) as unknown as typeof fetch
    const client = createOwnerSession(connection, selection, fetcher)
    await expect(client.invoke('history', ['s'])).rejects.toThrow('does not match')
    expect(fetcher).toHaveBeenCalledTimes(1)
  })
  it('does not send legacy interaction decisions without a card fence', async () => {
    const fetcher = fixture(); const client = createOwnerSession(connection, selection, fetcher)
    await expect(client.invoke('resolveApproval', ['s', 'a', 'allowedOnce', {}])).rejects.toThrow('not presented')
    await expect(client.invoke('resolveQuestion', ['s', 'q', { outcome: 'answered' }, {}])).rejects.toThrow('not presented')
    expect(vi.mocked(fetcher).mock.calls).toHaveLength(2)
    client.close()
  })
  it('binds a decision to the displayed card and retains its operation after a lost response', async () => {
    const base = fixture()
    const card = { approvalId: 'a', sessionId: 's', revision: 1, fingerprint: 'f', state: 'pending', deliveryState: 'pending', withdrawn: false }
    const fetcher = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      if (String(url).endsWith('/interactions')) return Response.json({ approvals: [card], questions: [] })
      if (String(url).endsWith('/approval')) throw new TypeError('lost response')
      return base(url, init)
    }) as unknown as typeof fetch
    const client = createOwnerSession({ ...connection, principalId: 'hitl-lost' }, selection, fetcher)
    await client.invoke('interactions', ['s'])
    await expect(client.invoke('resolveApproval', ['s', 'a', 'rejected', { revision: 2, fingerprint: 'f' }])).rejects.toThrow('not presented')
    await expect(client.invoke('resolveApproval', ['s', 'a', 'rejected', { revision: 1, fingerprint: 'f' }])).rejects.toThrow('lost response')
    const calls = vi.mocked(fetcher).mock.calls.filter(([url]) => String(url).endsWith('/approval'))
    expect(calls).toHaveLength(1)
    expect(JSON.parse(String(calls[0][1]?.body))).toMatchObject({ approvalId: 'a', revision: 1, fingerprint: 'f', decision: 'rejected', operationId: expect.any(String) })
    client.close()
    const restored = createOwnerSession({ ...connection, principalId: 'hitl-lost', authorizationRevision: 'r2' }, selection, fetcher)
    expect(await restored.invoke('interactions', ['s'])).toEqual({ approvals: [], questions: [] })
    await expect(restored.invoke('resolveApproval', ['s', 'a', 'rejected', { revision: 1, fingerprint: 'f' }])).rejects.toThrow('not presented')
    expect(vi.mocked(fetcher).mock.calls.filter(([url]) => String(url).endsWith('/approval'))).toHaveLength(1)
  })
  it('recovers only a matching operation from owner records without another decision POST', async () => {
    const base = fixture(); let operationId = ''
    const card = { approvalId: 'a', sessionId: 's', revision: 1, fingerprint: 'f', state: 'pending', deliveryState: 'pending', withdrawn: false }
    const fetcher = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      const path = String(url)
      if (path.endsWith('/interactions')) return Response.json({ approvals: [card], questions: [] })
      if (path.endsWith('/approval')) { operationId = JSON.parse(String(init?.body)).operationId; throw new TypeError('lost response') }
      if (path.includes('/hitl/approval/a/operations/')) return Response.json({ sessionId: 's', kind: 'approval', interactionId: 'a', operationId, status: 'uncertain' })
      return base(url, init)
    }) as unknown as typeof fetch
    const client = createOwnerSession({ ...connection, principalId: 'hitl-recovery' }, selection, fetcher)
    await client.invoke('interactions', ['s'])
    await expect(client.invoke('resolveApproval', ['s', 'a', 'rejected', { revision: 1, fingerprint: 'f' }])).rejects.toThrow()
    expect(await client.invoke('recoverInteractions', ['s'])).toEqual([{ kind: 'approval', state: 'uncertain' }])
    expect(vi.mocked(fetcher).mock.calls.filter(([url]) => String(url).endsWith('/approval'))).toHaveLength(1)
  })
  it('unlocks only the exact durably rejected operation without posting again', async () => {
    const base = fixture(); let operationId = ''; let receipt: unknown
    const card = { approvalId: 'a', sessionId: 's', revision: 1, fingerprint: 'f', state: 'pending', deliveryState: 'pending', withdrawn: false }
    const fetcher = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      const path = String(url)
      if (path.endsWith('/interactions')) return Response.json({ approvals: [card], questions: [] })
      if (path.endsWith('/approval')) { operationId = JSON.parse(String(init?.body)).operationId; throw new TypeError('lost response') }
      if (path.includes('/hitl/approval/a/operations/')) return receipt === undefined ? new Response('', { status: 404 }) : Response.json(receipt)
      return base(url, init)
    }) as unknown as typeof fetch
    const client = createOwnerSession({ ...connection, principalId: 'hitl-rejected' }, selection, fetcher)
    await client.invoke('interactions', ['s'])
    await expect(client.invoke('resolveApproval', ['s', 'a', 'rejected', { revision: 1, fingerprint: 'f' }])).rejects.toThrow()
    expect(await client.invoke('recoverInteractions', ['s'])).toEqual([{ kind: 'approval', state: 'uncertain' }])
    expect(await client.invoke('interactions', ['s'])).toEqual({ approvals: [], questions: [] })
    receipt = { sessionId: 'other', kind: 'approval', interactionId: 'a', operationId, status: 'rejected' }
    await expect(client.invoke('recoverInteractions', ['s'])).rejects.toThrow('Invalid interaction receipt')
    receipt = { sessionId: 's', kind: 'approval', interactionId: 'a', operationId, status: 'rejected' }
    expect(await client.invoke('recoverInteractions', ['s'])).toEqual([{ kind: 'approval', state: 'rejected' }])
    await expect(client.invoke('resolveApproval', ['s', 'a', 'rejected', { revision: 1, fingerprint: 'f' }])).rejects.toThrow('not presented')
    expect(await client.invoke('interactions', ['s'])).toEqual({ approvals: [card], questions: [] })
    expect(vi.mocked(fetcher).mock.calls.filter(([url]) => String(url).endsWith('/approval'))).toHaveLength(1)
  })
  it('sends a question answer only with its displayed fence', async () => {
    const base = fixture()
    const card = { requestId: 'q', sessionId: 's', revision: 3, fingerprint: 'fq', state: 'pending', deliveryState: 'pending', withdrawn: false, answerable: true }
    const fetcher = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      if (String(url).endsWith('/interactions')) return Response.json({ approvals: [], questions: [card] })
      if (String(url).endsWith('/questions/q/resolve')) return Response.json({ deliveryState: 'sentUnconfirmed' })
      return base(url, init)
    }) as unknown as typeof fetch
    const client = createOwnerSession({ ...connection, principalId: 'question' }, selection, fetcher)
    await client.invoke('interactions', ['s'])
    await expect(client.invoke('resolveQuestion', ['s', 'q', { outcome: 'answered', answers: [{ questionId: 'env', selected: ['prod'] }] }, { revision: 3, fingerprint: 'fq' }])).rejects.toThrow('provider confirmation')
    const post = vi.mocked(fetcher).mock.calls.find(([url]) => String(url).endsWith('/questions/q/resolve'))
    expect(JSON.parse(String(post?.[1]?.body))).toMatchObject({ revision: 3, fingerprint: 'fq', operationId: expect.any(String), outcome: 'answered' })
    await expect(client.invoke('resolveQuestion', ['s', 'q', { outcome: 'answered', answers: [] }, { revision: 3, fingerprint: 'fq' }])).rejects.toThrow('pending or uncertain')
  })
  it('passes a stable request id and returns the actual canonical turn', async () => {
    const fetcher = fixture(); const client = createOwnerSession({ ...connection, principalId: 'send-ok' }, selection, fetcher)
    expect(await client.invoke('sendMessage', ['s', 'hello', { requestId: 'stable', mode: 'queue' }])).toEqual({ sessionId: 's', turnId: 'turn', status: 'completed' })
    const post = vi.mocked(fetcher).mock.calls.at(-1)?.[1]
    expect(JSON.parse(String(post?.body))).toEqual({ text: 'hello', requestId: 'stable' })
    client.close()
  })
  it('preserves an unknown canonical result as uncertain', async () => {
    const fetcher = fixture(async () => Response.json({ sessionId: 's', turnId: 'turn', status: 'unknown' }))
    const client = createOwnerSession({ ...connection, principalId: 'unknown' }, selection, fetcher)
    await expect(client.invoke('sendMessage', ['s', 'hello', {}])).rejects.toThrow('uncertain')
    await expect(client.invoke('sendMessage', ['s', 'again', {}])).rejects.toThrow('uncertain')
    expect(vi.mocked(fetcher).mock.calls.filter(([url]) => String(url).endsWith('/messages'))).toHaveLength(1)
    client.close()
  })
  it('retains unknown sends and refuses another send across a remount in the same scope', async () => {
    const c = { ...connection, principalId: 'uncertain' }
    const fetcher = fixture(async () => { throw new TypeError('connection lost') })
    const first = createOwnerSession(c, selection, fetcher)
    await expect(first.invoke('sendMessage', ['s', 'hello', {}])).rejects.toThrow('uncertain')
    first.close()
    const second = createOwnerSession({ ...c, authorizationRevision: 'rotated' }, selection, fetcher)
    await expect(second.invoke('sendMessage', ['s', 'hello', {}])).rejects.toThrow('uncertain')
    const posts = vi.mocked(fetcher).mock.calls.filter(([url]) => String(url).endsWith('/messages'))
    expect(posts).toHaveLength(1)
    expect(JSON.parse(String(posts[0][1]?.body)).requestId).toBeTruthy()
  })
  it('allows another send after an explicit pre-dispatch refusal', async () => {
    let attempts = 0
    const fetcher = fixture(async () => ++attempts === 1 ? Response.json({error:{code:'notDispatched'}}, {status:503}) : Response.json({sessionId:'s',turnId:'t',status:'completed'}))
    const client = createOwnerSession({...connection,principalId:'not-dispatched'},selection,fetcher)
    await expect(client.invoke('sendMessage',['s','draft',{}])).rejects.toThrow('503')
    expect(await client.invoke('recoverSubmission',['s'])).toEqual({state:'none'})
    await expect(client.invoke('sendMessage',['s','draft',{}])).resolves.toMatchObject({turnId:'t'})
    expect(attempts).toBe(2)
  })
  it('only clears an uncertain submission after a matching terminal receipt', async () => {
    let receipt: unknown = { sessionId: 's', requestId: 'req', state: 'not_found', turn: null }
    const baseFetch = fixture(async () => { throw new TypeError('lost') })
    const fetcher = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => String(url).endsWith('/requests/req') ? Response.json(receipt) : baseFetch(url, init)) as unknown as typeof fetch
    const client = createOwnerSession({ ...connection, principalId: 'receipt' }, selection, fetcher)
    await expect(client.invoke('sendMessage', ['s', 'hello', { requestId: 'req' }])).rejects.toThrow('uncertain')
    expect(await client.invoke('recoverSubmission', ['s'])).toEqual({ state: 'pending' })
    receipt = { sessionId: 's', requestId: 'foreign', state: 'terminal', turn: { sessionId: 's', turnId: 't', status: 'completed' } }
    await expect(client.invoke('recoverSubmission', ['s'])).rejects.toThrow('Invalid submission receipt')
    receipt = { sessionId: 's', requestId: 'req', state: 'terminal', turn: { sessionId: 's', turnId: 't', status: 'needs_human' } }
    await expect(client.invoke('recoverSubmission', ['s'])).rejects.toThrow('Invalid submission receipt')
    receipt = { sessionId: 's', requestId: 'req', state: 'terminal', turn: { sessionId: 's', turnId: 't', status: 'completed' } }
    expect(await client.invoke('recoverSubmission', ['s'])).toEqual({ state: 'recovered', turn: { sessionId: 's', turnId: 't', status: 'completed' } })
    expect(await client.invoke('recoverSubmission', ['s'])).toEqual({ state: 'none' })
    expect(vi.mocked(fetcher).mock.calls.filter(([url]) => String(url).endsWith('/messages'))).toHaveLength(1)
  })
  it('aborts outstanding requests when the scope closes', async () => {
    const fetcher = fixture(); const client = createOwnerSession(connection, selection, fetcher)
    await client.invoke('listSessions', [])
    const signal = vi.mocked(fetcher).mock.calls[0][1]?.signal as AbortSignal
    client.close()
    expect(signal.aborted).toBe(true)
  })
  it('authenticates a scoped surface socket with a ticket and closes it on scope change', async () => {
    const sockets: FakeSocket[] = []
    class FakeSocket {
      onopen?: () => void
      onmessage?: (event: { data: string }) => void
      onerror?: () => void
      onclose?: () => void
      send = vi.fn()
      close = vi.fn()
      url: URL
      constructor(url: URL) { this.url = url; sockets.push(this) }
    }
    vi.stubGlobal('WebSocket', FakeSocket)
    const baseFetch = fixture()
    const fetcher = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => String(input).endsWith('/stream-tickets') ? Response.json({ ticket: 'one-use', expiresInSeconds: 30 }) : baseFetch(input, init)) as unknown as typeof fetch
    const client = createOwnerSession(connection, selection, fetcher)
    const frame = vi.fn()
    client.openStream('surface', null, 7, { onFrame: frame, onError: vi.fn(), onClose: vi.fn() })
    await vi.waitFor(() => expect(sockets).toHaveLength(1))
    const socket = sockets[0]
    expect(socket?.url.href).toBe('wss://owner.example/api/v1/sessions/s/surface/stream?sinceRevision=7')
    expect(vi.mocked(fetcher).mock.calls.at(-1)?.[1]?.body).toBe('{"kind":"surface"}')
    socket?.onopen?.()
    expect(socket?.send).toHaveBeenCalledWith('{"type":"authenticate","ticket":"one-use"}')
    socket?.onmessage?.({ data: '{"eventType":"ready"}' })
    expect(frame).toHaveBeenCalledOnce()
    client.close()
    expect(socket?.close).toHaveBeenCalledOnce()
    socket?.onmessage?.({ data: '{"eventType":"snapshot"}' })
    expect(frame).toHaveBeenCalledOnce()
  })
})
