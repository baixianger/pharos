import type { OwnerConnection } from './machine-read'

export type SessionSelection = { nodeId: string; sessionId: string }
type StreamHandlers = { onFrame: (value: unknown) => void; onError: (error: Error) => void; onClose: () => void }
export type OwnerSession = { scopeKey: string; invoke(method: string, args: unknown[]): Promise<unknown>; openStream(kind: 'surface' | 'terminal' | 'session-events', streamId: string | null, revision: number | null, handlers: StreamHandlers): () => void; close(): void }

// Never retry uncertain submissions implicitly. Storage contains only a scope hash and request ID.
const uncertain = new Map<string, string>()
const record = (value: unknown): Record<string, unknown> => {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('Invalid owner response')
  return value as Record<string, unknown>
}
const segment = (value: string) => encodeURIComponent(value)

export function createOwnerSession(connection: OwnerConnection, selection: SessionSelection, fetcher: typeof fetch = fetch): OwnerSession {
  const url = new URL(connection.endpoint)
  if (connection.source !== 'node-owner' || !['http:', 'https:'].includes(url.protocol) || url.username || url.password || url.search || url.hash || !connection.principalId.trim() || !connection.nodeId.trim() || !connection.authorizationRevision.trim() || !connection.bearerToken.trim() || /[\r\n]/.test(connection.bearerToken) || selection.nodeId !== connection.nodeId || !selection.sessionId.trim()) throw new Error('Invalid owner session scope')
  const base = url.href.replace(/\/$/, '')
  const scopeKey = JSON.stringify([base, connection.principalId, connection.nodeId, connection.authorizationRevision, selection.sessionId])
  const submissionScope = JSON.stringify([base, connection.principalId, connection.nodeId, selection.sessionId])
  async function submissionKey(): Promise<string> {
    const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(submissionScope))
    return `pharos.pending.${Array.from(new Uint8Array(digest), byte => byte.toString(16).padStart(2, '0')).join('')}`
  }
  async function interactionKey(kind: string, id: string): Promise<string> {
    const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(JSON.stringify([kind, id])))
    return `${await submissionKey()}.interaction.${Array.from(new Uint8Array(digest), byte => byte.toString(16).padStart(2, '0')).join('')}`
  }
  function interruptReceipt(value: unknown, requestId: string, operationId: string): Record<string, unknown> {
    const receipt = record(value)
    if (receipt.sessionId !== selection.sessionId || receipt.operationId !== operationId) throw new Error('Invalid interrupt receipt')
    if (receipt.state === 'not_found') {
      if (receipt.requestId !== null || receipt.turnId !== null || receipt.terminalStatus !== null) throw new Error('Invalid interrupt receipt')
    } else {
      if (receipt.requestId !== requestId) throw new Error('Invalid interrupt receipt')
      if (receipt.state === 'pending') {
        if (receipt.turnId !== null || receipt.terminalStatus !== null) throw new Error('Invalid interrupt receipt')
      } else if (receipt.state === 'unknown' || receipt.state === 'dispatched') {
        if (typeof receipt.turnId !== 'string' || !receipt.turnId || receipt.terminalStatus !== null) throw new Error('Invalid interrupt receipt')
      } else if (receipt.state === 'terminal') {
        if (typeof receipt.turnId !== 'string' || !receipt.turnId || !['cancelled','completed','failed'].includes(String(receipt.terminalStatus))) throw new Error('Invalid interrupt receipt')
      } else throw new Error('Invalid interrupt receipt')
    }
    return receipt
  }
  function savedInterrupts(raw: string | null): Array<{requestId: string; operationId: string}> {
    if (raw === null) return []
    let parsed: unknown
    try { parsed = JSON.parse(raw) } catch { throw new Error('Invalid saved interrupt receipt') }
    const items = Array.isArray(parsed) ? parsed : [parsed] // Preserve the earlier single-record draft.
    return items.map(value => {
      const item = record(value)
      if (typeof item.requestId !== 'string' || !item.requestId || typeof item.operationId !== 'string' || !item.operationId || item.operationId === item.requestId) throw new Error('Invalid interrupt recovery state')
      return { requestId: item.requestId, operationId: item.operationId }
    })
  }
  function allSavedInterrupts(key: string): Array<{requestId: string; operationId: string}> {
    const items = savedInterrupts(localStorage.getItem(key))
    const prefix = `${key}.op.`
    for (let i = 0; i < localStorage.length; i++) {
      const name = localStorage.key(i)
      if (!name?.startsWith(prefix)) continue
      const found = savedInterrupts(localStorage.getItem(name))
      if (found.length !== 1 || name !== `${prefix}${encodeURIComponent(found[0].requestId)}.${found[0].operationId}`) throw new Error('Invalid interrupt recovery state')
      const previous = items.find(item => item.operationId === found[0].operationId)
      if (previous && previous.requestId !== found[0].requestId) throw new Error('Interrupt operation collision')
      if (!previous) items.push(found[0])
    }
    return items
  }
  const controller = new AbortController()
  const streams = new Set<() => void>()
  const shownCards = new Map<string, Record<string, unknown>>()
  let checked: Promise<unknown> | undefined
  // In-memory ownership only: persisted request IDs cannot grant a Stop.
  let active: { requestId: string; stopId: string | null; stopStarted: boolean } | null = null
  async function request(path: string, options: { method?: string; body?: unknown; bytes?: boolean } = {}): Promise<unknown> {
    const response = await fetcher(`${base}${path}`, { method: options.method ?? 'GET', headers: { Authorization: `Bearer ${connection.bearerToken}`, ...(options.body === undefined ? {} : { 'Content-Type': 'application/json' }) }, body: options.body === undefined ? undefined : JSON.stringify(options.body), credentials: 'omit', redirect: 'error', signal: controller.signal })
    if (!response.ok) {
      let code = `http_${response.status}`
      try { const body = record(await response.json()); const error = record(body.error); if (typeof error.code === 'string') code = error.code } catch { /* optional error envelope */ }
      const error = new Error(`Owner request failed (${response.status})`) as Error & { code: string; status: number }
      error.code = code; error.status = response.status; throw error
    }
    if (options.bytes) return { bytes: new Uint8Array(await response.arrayBuffer()), contentType: response.headers.get('content-type') ?? 'application/octet-stream' }
    return response.json()
  }
  async function verify(): Promise<unknown> {
    const hosts = record(await request('/api/v1/hosts')).hosts
    if (!Array.isArray(hosts) || !hosts.some(item => {
      const h = record(item)
      const id = h.hostId ?? h.nodeId
      return id === connection.nodeId && h.isThisHost === true
    })) throw new Error('Node endpoint does not match machine')
    const inventory = record(await request(`/api/v1/machines/${segment(connection.nodeId)}/sessions`))
    const inventoryNodeId = inventory.machineId ?? inventory.nodeId
    if (inventoryNodeId !== connection.nodeId || !Array.isArray(inventory.sessions)) throw new Error('Invalid machine inventory')
    const matches = inventory.sessions.filter(item => {
      const s = record(item)
      const id = s.machineId ?? s.nodeId
      return id === connection.nodeId && s.sessionId === selection.sessionId
    })
    if (matches.length !== 1) throw new Error('Session is not present on this machine')
    return matches[0]
  }
  const prefix = `/api/v1/sessions/${segment(selection.sessionId)}`
  async function invoke(method: string, args: unknown[]): Promise<unknown> {
    if (controller.signal.aborted) throw new Error('Owner session closed')
    checked ??= verify()
    const selected = await checked
    if (method === 'listSessions') return [selected]
    if (args[0] !== selection.sessionId) throw new Error('Session scope mismatch')
    switch (method) {
      case 'recoverInteractions': {
        const indexKey = `${await submissionKey()}.interactions`
        const entries = JSON.parse(localStorage.getItem(indexKey) ?? '[]') as Array<{ kind: 'approval' | 'question'; id: string; operationId: string }>
        if (!Array.isArray(entries)) throw new Error('Invalid interaction recovery state')
        const results = []
        for (const entry of entries) {
          if (!entry || !['approval', 'question'].includes(entry.kind) || typeof entry.id !== 'string' || typeof entry.operationId !== 'string') throw new Error('Invalid interaction recovery state')
          const path = `${prefix}/hitl/${entry.kind}/${segment(entry.id)}/operations/${segment(entry.operationId)}`
          let receipt: Record<string, unknown>
          try { receipt = record(await request(path)) } catch (error) {
            if ((error as { status?: number }).status === 404) { results.push({ kind: entry.kind, state: 'uncertain' }); continue }
            throw error
          }
          if (receipt.sessionId !== selection.sessionId || receipt.kind !== entry.kind || receipt.interactionId !== entry.id || receipt.operationId !== entry.operationId || !['rejected', 'applying', 'sentUnconfirmed', 'acknowledged', 'withdrawn', 'uncertain'].includes(String(receipt.status))) throw new Error('Invalid interaction receipt')
          if (receipt.status === 'rejected') {
            const operationKey = await interactionKey(entry.kind, entry.id)
            if (controller.signal.aborted || localStorage.getItem(operationKey) !== entry.operationId) throw new Error('Interaction changed during recovery')
            const current = JSON.parse(localStorage.getItem(indexKey) ?? '[]') as Array<{ kind: string; id: string; operationId: string }>
            if (!Array.isArray(current)) throw new Error('Invalid interaction recovery state')
            for (const shownKey of shownCards.keys()) {
              const [kind, id] = JSON.parse(shownKey) as [string, string]
              if (kind === entry.kind && id === entry.id) shownCards.delete(shownKey)
            }
            localStorage.removeItem(operationKey)
            localStorage.setItem(indexKey, JSON.stringify(current.filter(item => !(item.kind === entry.kind && item.id === entry.id && item.operationId === entry.operationId))))
          }
          results.push({ kind: entry.kind, state: receipt.status })
        }
        return results
      }
      case 'recoverSubmission': {
        const key = await submissionKey()
        const requestId = localStorage.getItem(key)
        if (!requestId) return { state: 'none' }
        const receipt = record(await request(`${prefix}/requests/${segment(requestId)}`))
        if (receipt.sessionId !== selection.sessionId || receipt.requestId !== requestId || !['accepted', 'running', 'terminal', 'uncertain', 'not_found'].includes(String(receipt.state))) throw new Error('Invalid submission receipt')
        if (receipt.state !== 'terminal') return { state: 'pending' }
        const turn = record(receipt.turn)
        if (turn.sessionId !== selection.sessionId || typeof turn.turnId !== 'string' || !['completed', 'failed', 'cancelled'].includes(String(turn.status))) throw new Error('Invalid submission receipt')
        if (localStorage.getItem(key) !== requestId) throw new Error('Submission changed during recovery')
        localStorage.removeItem(key)
        uncertain.delete(key)
        return { state: 'recovered', turn }
      }
      case 'requestReceipt': {
        const requestId = args[1]
        if (typeof requestId !== 'string' || !requestId || requestId.length > 128) throw new Error('Invalid request ID')
        const receipt = record(await request(`${prefix}/requests/${segment(requestId)}`))
        if (receipt.sessionId !== selection.sessionId || receipt.requestId !== requestId || !['accepted', 'running', 'terminal', 'uncertain', 'not_found'].includes(String(receipt.state))) throw new Error('Invalid submission receipt')
        return receipt
      }
      case 'history': case 'progress': case 'config': return request(`${prefix}/${method}`)
      case 'interactions': {
        const result = record(await request(`${prefix}/interactions`))
        for (const [kind, field, idField] of [['approval', 'approvals', 'approvalId'], ['question', 'questions', 'requestId']] as const) {
          if (!Array.isArray(result[field])) continue
          const visible = []
          for (const item of result[field]) {
            const card = record(item)
            if (typeof card[idField] !== 'string' || localStorage.getItem(await interactionKey(kind, card[idField]))) continue
            visible.push(item)
            if (card.sessionId === selection.sessionId && card.state === 'pending' && typeof card[idField] === 'string' && Number.isSafeInteger(card.revision) && typeof card.fingerprint === 'string' && card.fingerprint && card.deliveryState === 'pending' && card.withdrawn === false && (kind !== 'question' || card.answerable === true)) {
              shownCards.set(JSON.stringify([kind, card[idField], card.revision, card.fingerprint]), card)
            }
          }
          result[field] = visible
        }
        return result
      }
      case 'surface': try { return await request(`${prefix}/surface`) } catch (error) { if ((error as { status?: number }).status === 404) return null; throw error }
      case 'tree': return request(`${prefix}/surface/tree?path=${segment(String(args[1] ?? ''))}`)
      case 'content': return request(`${prefix}/surface/content/${segment(String(args[1]))}?as=${segment(String(args[2] ?? 'content'))}`, { bytes: true })
      case 'image': return request(`${prefix}/surface/images/${segment(String(args[1]))}`, { bytes: true })
      case 'commandOutput': { const q = new URLSearchParams(); if (Number.isFinite(args[2])) q.set('offset', String(args[2])); if (Number.isFinite(args[3])) q.set('limit', String(args[3])); return request(`${prefix}/surface/commands/${segment(String(args[1]))}/output?${q}`) }
      case 'resolveApproval': case 'resolveQuestion': {
        const kind = method === 'resolveApproval' ? 'approval' : 'question'
        const id = args[1]
        if (typeof id !== 'string' || !id) throw new Error('Invalid interaction')
        const fence = record(args[3])
        const card = shownCards.get(JSON.stringify([kind, id, fence.revision, fence.fingerprint]))
        if (!card) throw new Error('Interaction card was not presented in this session')
        const operationKey = await interactionKey(kind, id)
        if (localStorage.getItem(operationKey)) throw new Error('Interaction outcome is pending or uncertain; check its node record')
        const operationId = crypto.randomUUID()
        localStorage.setItem(operationKey, operationId)
        const indexKey = `${await submissionKey()}.interactions`
        const entries = JSON.parse(localStorage.getItem(indexKey) ?? '[]')
        if (!Array.isArray(entries)) throw new Error('Invalid interaction recovery state')
        entries.push({ kind, id, operationId })
        localStorage.setItem(indexKey, JSON.stringify(entries))
        const body = kind === 'approval'
          ? { approvalId: id, decision: args[2], revision: fence.revision, fingerprint: fence.fingerprint, operationId }
          : { ...record(args[2]), revision: fence.revision, fingerprint: fence.fingerprint, operationId }
        const path = kind === 'approval' ? `${prefix}/approval` : `${prefix}/questions/${segment(id)}/resolve`
        const result = record(await request(path, { method: 'POST', body }))
        if (result.deliveryState !== 'sentUnconfirmed' && result.deliveryState !== 'acknowledged') throw new Error('Interaction outcome is pending or uncertain; check its node record')
        // A successful local dispatch does not establish provider application.
        if (result.deliveryState === 'sentUnconfirmed') throw new Error('Decision sent; provider confirmation is not available')
        return result
      }
      case 'sendMessage': {
        const key = await submissionKey()
        let pending: string | null
        try { pending = localStorage.getItem(key) } catch { throw new Error('Cannot safely preserve submission state') }
        if (uncertain.has(key) || pending) throw new Error('Previous submission outcome is uncertain; check the session before sending again')
        const options = record(args[2] ?? {}); const requestId = typeof options.requestId === 'string' && options.requestId ? options.requestId : crypto.randomUUID()
        if (options.mode === 'steer') throw new Error('Steer does not support request IDs')
        try { localStorage.setItem(key, requestId) } catch { throw new Error('Cannot safely preserve submission state') }
        uncertain.set(key, requestId)
        const generation = { requestId, stopId: null as string | null, stopStarted: false }
        active = generation
        try {
          const result = record(await request(`${prefix}/messages`, { method: 'POST', body: { text: String(args[1]), requestId } }))
          if (result.sessionId !== selection.sessionId || typeof result.turnId !== 'string' || typeof result.status !== 'string') throw new Error('Invalid turn receipt')
          if (!['completed', 'failed', 'cancelled'].includes(result.status)) throw new Error('Submission outcome is uncertain')
          localStorage.removeItem(key)
          uncertain.delete(key)
          return result
        }
        catch (error) {
          const status = (error as { status?: number }).status
          if (((status !== undefined && status < 500) || (error as {code?: string}).code === 'notDispatched')) { localStorage.removeItem(key); uncertain.delete(key); throw error }
          throw new Error('Submission outcome is uncertain; check the session before sending again', { cause: error })
        } finally { if (active === generation) active = null }
      }
      case 'recoverInterrupt':
      case 'recoverInterrupts': {
        const key = `${await submissionKey()}.interrupt`
        const items = allSavedInterrupts(key)
        const requested = args[1]
        if (requested !== undefined && (typeof requested !== 'string' || !requested)) throw new Error('Invalid interrupt operation')
        const selected = requested === undefined ? items : items.filter(item => item.operationId === requested)
        if (method === 'recoverInterrupt' && requested === undefined) selected.splice(0, Math.max(0, selected.length - 1))
        const results = []
        for (const item of selected) {
          const receipt = interruptReceipt(await request(`${prefix}/interrupt-operations/${segment(item.operationId)}`), item.requestId, item.operationId)
          if (controller.signal.aborted) throw new Error('Interrupt outcome is unknown')
          results.push(receipt)
        }
        return method === 'recoverInterrupts' ? results : results[0] ?? { state: 'none' }
      }
      case 'stopSession': {
        const generation = active
        if (!generation || controller.signal.aborted) throw new Error('No current request can be stopped')
        generation.stopId ??= crypto.randomUUID()
        const operation = generation.stopId
        const savedKey = `${await submissionKey()}.interrupt`
        if (active !== generation || controller.signal.aborted) throw new Error('Session changed during interrupt')
        try {
          const entryKey = `${savedKey}.op.${encodeURIComponent(generation.requestId)}.${operation}`
          const existing = allSavedInterrupts(savedKey).find(item => item.operationId === operation)
          if (existing && existing.requestId !== generation.requestId) throw new Error('Interrupt operation collision')
          if (!existing) localStorage.setItem(entryKey, JSON.stringify({requestId:generation.requestId, operationId:operation}))
        } catch { throw new Error('Cannot safely preserve interrupt state') }
        const endpoint = `${prefix}/interrupt-operations/${segment(operation)}`
        const check = (value: unknown) => {
          const receipt = interruptReceipt(value,generation.requestId,operation)
          if (receipt.state === 'not_found') throw new Error('Interrupt outcome is unknown')
          if (active !== generation || controller.signal.aborted) throw new Error('Session changed during interrupt')
          return receipt
        }
        if (generation.stopStarted) return check(await request(endpoint))
        // Set synchronously before initiating I/O: concurrent clicks and uncertain
        // outcomes may only observe the original operation, never dispatch again.
        generation.stopStarted = true
        try {
          return check(await request(`${prefix}/interrupt-request`, { method:'POST', body: { requestId:generation.requestId, interruptOperationId:operation } }))
        } catch (error) {
          if (active !== generation || controller.signal.aborted) throw error
          const failure = error as { code?: string; status?: number }
          if (failure.code === 'unsupportedOperation' || (failure.status !== undefined && failure.status < 500)) throw error
          return check(await request(endpoint))
        }
      }
      default: throw new Error('Unsupported owner session operation')
    }
  }
  function openStream(kind: 'surface' | 'terminal' | 'session-events', streamId: string | null, revision: number | null, handlers: StreamHandlers): () => void {
    let closed = false
    let socket: WebSocket | undefined
    const close = () => { if (closed) return; closed = true; streams.delete(close); socket?.close() }
    streams.add(close)
    void (async () => {
      checked ??= verify()
      await checked
      if (closed || controller.signal.aborted) return
      if (kind === 'terminal' && (typeof streamId !== 'string' || !streamId.trim())) throw new Error('Invalid terminal stream')
      const ticket = record(await request(`${prefix}/stream-tickets`, { method: 'POST', body: kind === 'terminal' ? { kind, streamId } : { kind } }))
      if (closed || controller.signal.aborted) return
      if (typeof ticket.ticket !== 'string' || !ticket.ticket || typeof ticket.expiresInSeconds !== 'number' || ticket.expiresInSeconds <= 0) throw new Error('Invalid stream ticket')
      const streamPath = kind === 'session-events' ? `${prefix}/events` : kind === 'surface' ? `${prefix}/surface/stream${revision !== null && Number.isSafeInteger(revision) && revision >= 0 ? `?sinceRevision=${revision}` : ''}` : `${prefix}/terminal/${segment(streamId!)}`
      const address = new URL(`${base}${streamPath}`)
      address.protocol = address.protocol === 'https:' ? 'wss:' : 'ws:'
      socket = new WebSocket(address)
      socket.onopen = () => { if (!closed) socket?.send(JSON.stringify({ type: 'authenticate', ticket: ticket.ticket })) }
      socket.onmessage = event => { if (closed) return; try { handlers.onFrame(JSON.parse(String(event.data))) } catch { handlers.onError(new Error('Invalid stream frame')) } }
      socket.onerror = () => { if (!closed) handlers.onError(new Error('Stream connection failed')) }
      socket.onclose = () => { if (!closed) { closed = true; streams.delete(close); handlers.onClose() } }
    })().catch(() => { if (!closed) { close(); handlers.onError(new Error('Stream connection failed')); handlers.onClose() } })
    return close
  }
  return { scopeKey, invoke, openStream, close: () => { controller.abort(); for (const close of [...streams]) close() } }
}
