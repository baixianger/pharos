/**
 * Pharos HTTP/WS data client (REPORT §16.6 data shim, real routes only).
 *
 * The vendored dsh client never talks to these routes directly; `dsh-gateway.js`
 * maps them onto the dsh Host Remote vocabulary. This module is the only place
 * that knows the Pharos API surface:
 *
 *   GET  /api/v1/sessions
 *   GET  /api/v1/sessions/{id}/history          (CanonicalTurn[] incl. `parts`)
 *   GET  /api/v1/sessions/{id}/progress
 *   GET  /api/v1/sessions/{id}/config
 *   GET  /api/v1/sessions/{id}/interactions     (pending approvals + questions)
 *   POST /api/v1/sessions/{id}/approval         (resolve one approval)
 *   POST /api/v1/sessions/{id}/questions/{requestId}/resolve
 *   POST /api/v1/sessions                       (create)
 *   POST /api/v1/sessions/{id}/messages         (send prompt)
 *   POST /api/v1/sessions/{id}/stop             (interrupt)
 *   WS   /api/v1/events                         (ClientEvent stream)
 *
 * Two data sources share one interface: the live Host (`fetch`/`WebSocket`
 * against pharos-web) and an explicit capture-replay object injected by the
 * evidence screenshot server (`globalThis.__PHAROS_REPLAY__`). The replay source
 * exists only so real captured sessions can be rendered on a host that cannot
 * build Rust; it is never chosen implicitly.
 */

/** Error type carrying the Pharos API error code. */
export class PharosApiError extends Error {
  constructor(code, message, details) {
    super(message)
    this.name = 'PharosApiError'
    this.code = code
    this.details = details ?? {}
  }
}

function isRecord(value) {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

/** Read the frozen Pharos error envelope `{error:{code,message}}`. */
function errorFromBody(body, status) {
  if (isRecord(body) && isRecord(body.error)) {
    const code = typeof body.error.code === 'string' ? body.error.code : `http_${status}`
    const message = typeof body.error.message === 'string' ? body.error.message : `HTTP ${status}`
    return new PharosApiError(code, message, body.error.details)
  }
  return new PharosApiError(`http_${status}`, `Pharos request failed with HTTP ${status}`)
}

function encodeId(id) {
  return encodeURIComponent(String(id))
}

/** Live transport over the running `pharos-web` origin. */
export function livePharosApi(options = {}) {
  const doFetch = options.fetch ?? ((input, init) => globalThis.fetch(input, init))
  const RealWebSocket = options.WebSocket ?? globalThis.WebSocket
  const base = options.base ?? ''

  const request = async (path, init) => {
    const response = await doFetch(`${base}${path}`, {
      ...init,
      headers: { accept: 'application/json', ...(init?.headers ?? {}) },
    })
    let body = null
    const text = await response.text()
    if (text !== '') {
      try {
        body = JSON.parse(text)
      } catch {
        body = null
      }
    }
    if (!response.ok) throw errorFromBody(body, response.status)
    return body
  }

  return {
    mode: 'live',
    listSessions: () => request('/api/v1/sessions'),
    history: (id) => request(`/api/v1/sessions/${encodeId(id)}/history`),
    progress: (id) => request(`/api/v1/sessions/${encodeId(id)}/progress`),
    config: (id) => request(`/api/v1/sessions/${encodeId(id)}/config`),
    interactions: (id) => request(`/api/v1/sessions/${encodeId(id)}/interactions`),
    createSession: (body) =>
      request('/api/v1/sessions', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      }),
    sendMessage: (id, text) =>
      request(`/api/v1/sessions/${encodeId(id)}/messages`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ text }),
      }),
    stopSession: (id) =>
      request(`/api/v1/sessions/${encodeId(id)}/stop`, { method: 'POST' }),
    resolveApproval: (id, approvalId, decision, questionnaireAnswers) =>
      request(`/api/v1/sessions/${encodeId(id)}/approval`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          approvalId,
          decision,
          ...(questionnaireAnswers === undefined ? {} : { questionnaireAnswers }),
        }),
      }),
    resolveQuestion: (id, requestId, body) =>
      request(`/api/v1/sessions/${encodeId(id)}/questions/${encodeId(requestId)}/resolve`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      }),
    /** Open the Pharos ClientEvent stream; returns a disposer. */
    openEvents(handlers) {
      const scheme = globalThis.location?.protocol === 'https:' ? 'wss' : 'ws'
      const host = globalThis.location?.host ?? '127.0.0.1'
      const socket = new RealWebSocket(`${scheme}://${host}${base}/api/v1/events`)
      socket.onmessage = (message) => {
        try {
          handlers.onEvent(JSON.parse(String(message.data)))
        } catch {
          // A malformed frame is dropped; the stream keeps running.
        }
      }
      socket.onerror = () => handlers.onError?.(new Error('Pharos event stream failed'))
      socket.onclose = () => handlers.onClose?.()
      return () => {
        try {
          socket.close()
        } catch {
          // ignore a double close
        }
      }
    },
  }
}

/** Replay transport over an explicitly injected real-capture fixture object. */
export function replayPharosApi(fixtures) {
  const data = fixtures ?? {}
  const resolved = []
  const sessions = Array.isArray(data.sessions) ? data.sessions : []
  const byId = new Map(sessions.map((session) => [session.sessionId, session]))
  const list = (table, id) => {
    const entry = table?.[id]
    return entry === undefined ? null : JSON.parse(JSON.stringify(entry))
  }
  const asyncJson = (value) => Promise.resolve(JSON.parse(JSON.stringify(value)))
  return {
    mode: 'replay',
    resolved,
    listSessions: () => asyncJson(sessions),
    history: (id) => asyncJson(list(data.history, id) ?? []),
    progress: (id) => asyncJson(list(data.progress, id) ?? { goal: null, todos: [] }),
    config: (id) => asyncJson(list(data.config, id) ?? { sessionId: id, supported: false }),
    interactions: (id) => {
      const entry = data.interactions?.[id]
      return asyncJson(entry === undefined ? { approvals: [], questions: [] } : entry)
    },
    createSession: async (body) => {
      const summary = {
        sessionId: 'pharos-replay-session',
        machineId: 'pharos',
        agentType: 'dsh',
        workspacePath: body?.workspacePath ?? '/',
        title: 'New session',
        status: 'idle',
        updatedAt: new Date(0).toISOString(),
        avatarSeed: 'pharos-replay',
      }
      resolved.push({ op: 'createSession', body })
      return asyncJson(summary)
    },
    sendMessage: async (id, text) => {
      resolved.push({ op: 'sendMessage', sessionId: id, text })
      return asyncJson({ turnId: 'replay-turn', sessionId: id, status: 'inProgress' })
    },
    stopSession: async (id) => {
      resolved.push({ op: 'stopSession', sessionId: id })
      return asyncJson({ ok: true })
    },
    resolveApproval: async (id, approvalId, decision, questionnaireAnswers) => {
      resolved.push({ op: 'resolveApproval', sessionId: id, approvalId, decision, questionnaireAnswers })
      return asyncJson({ ok: true, approvalId, state: 'resolved', decision, alreadyResolved: false })
    },
    resolveQuestion: async (id, requestId, body) => {
      resolved.push({ op: 'resolveQuestion', sessionId: id, requestId, ...body })
      return asyncJson({ ok: true, requestId, state: 'resolved', ...body, alreadyResolved: false })
    },
    openEvents(handlers) {
      for (const event of data.events ?? []) handlers.onEvent(event)
      return () => {}
    },
    hasSession: (id) => byId.has(id),
  }
}

/** Choose the data source: explicit replay script first, live Pharos otherwise. */
export function createPharosApi(options = {}) {
  const replay = globalThis.__PHAROS_REPLAY__
  if (isRecord(replay) && options.allowReplay !== false) return replayPharosApi(replay)
  return livePharosApi(options)
}
