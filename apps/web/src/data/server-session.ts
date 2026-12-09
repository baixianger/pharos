import type { OwnerSession, SessionSelection } from './owner-session'

export type ServerSessionScope = { tenant: string; principal: string; authorizationRevision: string | number; session: Record<string, unknown> & { sessionId: string } }
const object = (value: unknown): Record<string, unknown> => { if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('Invalid session response'); return value as Record<string, unknown> }
const segment = (value: string) => { if (!value || value === '.' || value === '..') throw new Error('Invalid session scope'); return encodeURIComponent(value) }

/** Server session transport. A saved request or interrupt is never automatically resubmitted. */
export function createServerSession(scope: ServerSessionScope, selection: SessionSelection, fetcher: typeof fetch = fetch): OwnerSession {
  const prefix = `/api/v1/tenants/${segment(scope.tenant)}/nodes/${segment(selection.nodeId)}/sessions/${segment(selection.sessionId)}`
  if (!scope.principal || scope.session.sessionId !== selection.sessionId) throw new Error('Invalid session scope')
  const scopeKey = JSON.stringify([scope.tenant, scope.principal, scope.authorizationRevision, selection.nodeId, selection.sessionId])
  const submissionScope = JSON.stringify([scope.tenant, scope.principal, selection.nodeId, selection.sessionId])
  const controller = new AbortController()
  const streams = new Set<() => void>()
  let active: { requestId: string; operationId: string | null; stopped: boolean } | null = null
  let historyRead: Promise<unknown> | null = null
  async function key() { const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(submissionScope)); return `pharos.server-session.${Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, '0')).join('')}` }
  async function request(path: string, body?: unknown): Promise<unknown> {
    const response = await fetcher(`${prefix}${path}`, { method: body === undefined ? 'GET' : 'POST', credentials: 'include', cache: 'no-store', redirect: 'error', signal: controller.signal, ...(body === undefined ? {} : { headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }) })
    if (!response.ok) { const error = new Error(`Session request failed (${response.status})`) as Error & { status: number; code?: string }; error.status = response.status; try { const payload = object(await response.json()); error.code = String(object(payload.error).code) } catch { /* optional envelope */ } throw error }
    return response.json()
  }
  function receipt(value: unknown, requestId: string) { const r = object(value); if (r.sessionId !== selection.sessionId || r.requestId !== requestId || !['accepted','running','terminal','uncertain','not_found'].includes(String(r.state))) throw new Error('Invalid submission receipt'); return r }
  function interrupt(value: unknown, requestId: string, operationId: string) { const r = object(value); if (r.sessionId !== selection.sessionId || r.operationId !== operationId || (r.state === 'not_found' ? r.requestId !== null : r.requestId !== requestId) || !['not_found','pending','unknown','dispatched','terminal'].includes(String(r.state))) throw new Error('Invalid interrupt receipt'); if (r.state === 'not_found' && (r.turnId !== null || r.terminalStatus !== null)) throw new Error('Invalid interrupt receipt'); if (r.state === 'pending' && (r.turnId !== null || r.terminalStatus !== null)) throw new Error('Invalid interrupt receipt'); if (['unknown','dispatched','terminal'].includes(String(r.state)) && (typeof r.turnId !== 'string' || !r.turnId)) throw new Error('Invalid interrupt receipt'); if (['unknown','dispatched'].includes(String(r.state)) && r.terminalStatus !== null) throw new Error('Invalid interrupt receipt'); if (r.state === 'terminal' && !['completed','failed','cancelled'].includes(String(r.terminalStatus))) throw new Error('Invalid interrupt receipt'); return r }
  async function savedStops() { const raw = localStorage.getItem(`${await key()}.stops`); const items: unknown = raw ? JSON.parse(raw) : []; if (!Array.isArray(items)) throw new Error('Invalid interrupt recovery state'); return items.map(value => { const r = object(value); if (typeof r.requestId !== 'string' || typeof r.operationId !== 'string' || !r.requestId || !r.operationId) throw new Error('Invalid interrupt recovery state'); return { requestId: r.requestId, operationId: r.operationId } }) }
  async function invoke(method: string, args: unknown[]): Promise<unknown> {
    if (controller.signal.aborted) throw new Error('Session closed')
    if (method === 'listSessions') return [scope.session]
    if (args[0] !== selection.sessionId) throw new Error('Session scope mismatch')
    // A stopped adapter needs an explicit delivery mode; ask the Node which one
    // is possible instead of failing the send.
    async function deliveryMode(): Promise<string | undefined> {
      try {
        const value = object(await request('/delivery-options'))
        const mode = String(value.mode)
        // A read-only Session belongs to another process; refuse here rather
        // than posting a message the Node will reject.
        if (mode === 'readOnly') throw Object.assign(new Error('This Session is read-only'), { code: 'readOnly' })
        if (mode === 'dormant' || mode === 'nativeQueue') return mode
        return undefined
      } catch (error) {
        if ((error as {code?: string}).code === 'readOnly') throw error
        return undefined
      }
    }
    switch (method) {
      case 'history': {
        // The frame's transcript, projections and recovery may ask together.
        // Share only the in-flight read; a later recovery must see fresh turns.
        if (!historyRead) historyRead = request('/history').finally(() => { historyRead = null })
        return historyRead
      }
      case 'recoverInteractions': return []
      case 'surface': return null
      case 'interactions': return request('/interactions')
      case 'config': return request('/config')
      case 'progress': return request('/progress')
      case 'requestReceipt': { const id = args[1]; if (typeof id !== 'string' || !id) throw new Error('Invalid request ID'); return receipt(await request(`/requests/${segment(id)}`), id) }
      case 'recoverSubmission': { const k = await key(); const id = localStorage.getItem(k); if (!id) return { state: 'none' }; const r = receipt(await request(`/requests/${segment(id)}`), id); if (r.state !== 'terminal') return { state: 'pending' }; const turn = object(r.turn); if (turn.sessionId !== selection.sessionId || typeof turn.turnId !== 'string' || !['completed','failed','cancelled'].includes(String(turn.status))) throw new Error('Invalid submission receipt'); if (localStorage.getItem(k) !== id) throw new Error('Submission changed'); localStorage.removeItem(k); return { state: 'recovered', turn } }
      case 'sendMessage': { const k = await key(); if (localStorage.getItem(k)) throw new Error('Previous submission outcome is uncertain'); const options = object(args[2] ?? {}); if (options.mode === 'steer') throw new Error('Steer is unsupported'); const requestId = typeof options.requestId === 'string' && options.requestId ? options.requestId : crypto.randomUUID(); localStorage.setItem(k, requestId); const generation = { requestId, operationId: null, stopped: false }; active = generation; try { const delivery = await deliveryMode();
      const turn = object(await request('/messages', { text: String(args[1]), requestId, ...(delivery ? { delivery } : {}) })); if (turn.sessionId !== selection.sessionId || typeof turn.turnId !== 'string' || !['completed','failed','cancelled'].includes(String(turn.status))) throw new Error('Invalid turn receipt'); if (localStorage.getItem(k) !== requestId) throw new Error('Submission changed'); localStorage.removeItem(k); return turn } catch (error) { const status = (error as {status?: number}).status; if (((status !== undefined && status < 500) || ['notDispatched', 'readOnly'].includes(String((error as {code?: string}).code))) && localStorage.getItem(k) === requestId) { localStorage.removeItem(k); throw error } throw Object.assign(new Error('Submission outcome is uncertain; check status'), { code: 'outcomeUnknown' }) } finally { if (active === generation) active = null } }
      case 'recoverInterrupt': case 'recoverInterrupts': { const items = await savedStops(); const id = args[1]; if (id !== undefined && (typeof id !== 'string' || !id)) throw new Error('Invalid interrupt operation'); const chosen = id === undefined ? items : items.filter(item => item.operationId === id); const results = await Promise.all(chosen.map(async item => interrupt(await request(`/interrupt-operations/${segment(item.operationId)}`), item.requestId, item.operationId))); return method === 'recoverInterrupts' ? results : results.at(-1) ?? { state: 'none' } }
      case 'stopSession': { const generation = active; if (!generation) throw new Error('No current request can be stopped'); generation.operationId ??= crypto.randomUUID(); const operationId = generation.operationId; const k = `${await key()}.stops`; const items = await savedStops(); if (active !== generation || controller.signal.aborted) throw new Error('Session changed'); if (!items.some(item => item.operationId === operationId)) { items.push({requestId:generation.requestId,operationId}); localStorage.setItem(k, JSON.stringify(items)) } const check = async () => interrupt(await request(`/interrupt-operations/${segment(operationId)}`), generation.requestId, operationId); if (generation.stopped) return check(); generation.stopped = true; try { return interrupt(await request('/interrupt-request', { requestId:generation.requestId, interruptOperationId:operationId }), generation.requestId, operationId) } catch (error) { const status = (error as {status?: number}).status; if (((status !== undefined && status < 500) || (error as {code?: string}).code === 'notDispatched')) throw error; return check() } }
      default: throw new Error('Unsupported server session operation')
    }
  }
  function openStream(kind: 'surface' | 'terminal' | 'session-events', _streamId: string | null, _revision: number | null, handlers: {onFrame: (value: unknown) => void; onError: (error: Error) => void; onClose: () => void}) {
    if (kind !== 'session-events') { queueMicrotask(() => { handlers.onError(new Error('Unsupported stream')); handlers.onClose() }); return () => {} }
    let closed = false; let expected = 0
    const address = new URL(`${prefix}/events`, window.location.href); address.protocol = address.protocol === 'https:' ? 'wss:' : 'ws:'
    const socket = new WebSocket(address)
    const close = () => { if (closed) return; closed = true; streams.delete(close); socket.close() }
    streams.add(close)
    socket.onmessage = event => { if (closed) return; try { const frame = object(JSON.parse(String(event.data))); const eventSession = frame.eventType === 'sessionResyncRequired' ? frame.sessionId : frame.eventType === 'sessionUpdated' ? object(frame.session).sessionId : (frame.eventType === 'turnCompleted' || frame.eventType === 'turnUpdated') ? object(frame.turn).sessionId : null; if (!Number.isSafeInteger(frame.seq) || frame.seq !== expected || eventSession !== selection.sessionId || (expected === 0 && frame.eventType !== 'sessionResyncRequired')) throw new Error('Session event gap'); expected++; handlers.onFrame(frame) } catch { handlers.onError(new Error('Session events require resync')); close(); handlers.onClose() } }
    socket.onerror = () => { if (!closed) handlers.onError(new Error('Session stream failed')) }
    socket.onclose = () => { if (!closed) { closed = true; streams.delete(close); handlers.onClose() } }
    return close
  }
  return { scopeKey, invoke, openStream, close: () => { controller.abort(); for (const close of [...streams]) close() } }
}
