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
 * Phase-2 session-surface routes (the right-panel data source, never invented):
 *
 *   GET  /api/v1/sessions/{id}/surface[?sections=]  (SessionSurface, 404 -> null)
 *   GET  /api/v1/sessions/{id}/surface/tree?path=   (FileTreePage)
 *   GET  /api/v1/sessions/{id}/surface/content/{artifactId}?as=content|diff
 *   GET  /api/v1/sessions/{id}/surface/images/{imageId}
 *   GET  /api/v1/sessions/{id}/surface/commands/{commandId}/output?offset=&limit=
 *   WS   /api/v1/sessions/{id}/surface/stream?sinceRevision=  (SurfaceStreamFrame)
 *   WS   /api/v1/sessions/{id}/terminal/{streamId}            (TerminalStreamFrame)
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

/** Decode canonical base64 (browser `atob`, Node's global `atob`). */
export function decodeBase64(source) {
  const text = typeof source === 'string' ? source : ''
  if (text === '') return new Uint8Array(0)
  const binary = globalThis.atob(text)
  const bytes = new Uint8Array(binary.length)
  for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index)
  return bytes
}

/** UTF-8 bytes of one string (browser/Node global `TextEncoder`). */
export function encodeUtf8(text) {
  return new TextEncoder().encode(typeof text === 'string' ? text : '')
}

const socketUrl = (base, path) => {
  const scheme = globalThis.location?.protocol === 'https:' ? 'wss' : 'ws'
  const host = globalThis.location?.host ?? '127.0.0.1'
  return `${scheme}://${host}${base}${path}`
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

  /** GET raw bytes; a 404 is an honest absence (`null`), never empty fake bytes. */
  const requestBytes = async (path) => {
    const response = await doFetch(`${base}${path}`, { headers: { accept: '*/*' } })
    if (response.status === 404) return null
    if (!response.ok) {
      let body = null
      try {
        body = JSON.parse(await response.text())
      } catch {
        body = null
      }
      throw errorFromBody(body, response.status)
    }
    const buffer = await response.arrayBuffer()
    return {
      bytes: new Uint8Array(buffer),
      contentType: response.headers?.get?.('content-type') ?? 'application/octet-stream',
    }
  }

  /** Open one JSON WebSocket stream; returns a disposer. */
  const openJsonStream = (path, handlers) => {
    const socket = new RealWebSocket(socketUrl(base, path))
    socket.onmessage = (message) => {
      try {
        handlers.onFrame(JSON.parse(String(message.data)))
      } catch {
        // A malformed frame is dropped; the stream keeps running.
      }
    }
    socket.onerror = () => handlers.onError?.(new Error(`Pharos stream failed: ${path}`))
    socket.onclose = () => handlers.onClose?.()
    return () => {
      try {
        socket.close()
      } catch {
        // ignore a double close
      }
    }
  }

  return {
    mode: 'live',
    listSessions: () => request('/api/v1/sessions'),
    history: (id) => request(`/api/v1/sessions/${encodeId(id)}/history`),
    progress: (id) => request(`/api/v1/sessions/${encodeId(id)}/progress`),
    config: (id) => request(`/api/v1/sessions/${encodeId(id)}/config`),
    interactions: (id) => request(`/api/v1/sessions/${encodeId(id)}/interactions`),
    /** Phase-2 surface snapshot; `null` when the session has no surface yet. */
    surface: async (id) => {
      try {
        return await request(`/api/v1/sessions/${encodeId(id)}/surface`)
      } catch (error) {
        if (error instanceof PharosApiError && error.code === 'sessionSurfaceNotFound') return null
        if (error instanceof PharosApiError && /^http_404$/.test(error.code)) return null
        throw error
      }
    },
    tree: (id, path) =>
      request(
        `/api/v1/sessions/${encodeId(id)}/surface/tree?path=${encodeURIComponent(String(path ?? ''))}`,
      ),
    content: (id, artifactId, as = 'content') =>
      requestBytes(
        `/api/v1/sessions/${encodeId(id)}/surface/content/${encodeId(artifactId)}?as=${encodeURIComponent(as)}`,
      ),
    image: (id, imageId) => requestBytes(`/api/v1/sessions/${encodeId(id)}/surface/images/${encodeId(imageId)}`),
    commandOutput: (id, commandId, offset, limit) => {
      const query = new URLSearchParams()
      if (Number.isFinite(offset)) query.set('offset', String(offset))
      if (Number.isFinite(limit)) query.set('limit', String(limit))
      const suffix = query.toString() === '' ? '' : `?${query.toString()}`
      return request(`/api/v1/sessions/${encodeId(id)}/surface/commands/${encodeId(commandId)}/output${suffix}`)
    },
    /** Open the surface-change stream; replay frames are SurfaceStreamFrame JSON. */
    openSurfaceStream: (id, sinceRevision, handlers) => {
      const query = Number.isFinite(sinceRevision) ? `?sinceRevision=${encodeURIComponent(String(sinceRevision))}` : ''
      return openJsonStream(`/api/v1/sessions/${encodeId(id)}/surface/stream${query}`, handlers)
    },
    /** Open one retained terminal stream (read-only; Pharos has no PTY control). */
    openTerminalStream: (id, streamId, handlers) =>
      openJsonStream(`/api/v1/sessions/${encodeId(id)}/terminal/${encodeId(streamId)}`, handlers),
    createSession: (body) =>
      request('/api/v1/sessions', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
      }),
    sendMessage: (id, text, options = {}) =>
      request(`/api/v1/sessions/${encodeId(id)}/${options.mode === 'steer' ? 'steer' : 'messages'}`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ text, ...(typeof options.requestId === 'string' ? { requestId: options.requestId } : {}) }),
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
  const table = (name) => (isRecord(data[name]) ? data[name] : {})
  /**
   * One artifact content/diff entry; only the requested variant is served so a
   * diff-only artifact honestly has no `content` bytes.
   */
  const contentEntry = (sessionId, artifactId) => {
    const entry = table('contents')[sessionId]?.[artifactId]
    return isRecord(entry) ? entry : null
  }
  /** Encode one fixture content payload into bytes exactly as captured. */
  const contentBytes = (content) => {
    if (!isRecord(content)) return null
    if (typeof content.text === 'string') {
      return { bytes: encodeUtf8(content.text), contentType: content.contentType ?? 'text/plain; charset=utf-8' }
    }
    if (typeof content.base64 === 'string') {
      return { bytes: decodeBase64(content.base64), contentType: content.contentType ?? 'application/octet-stream' }
    }
    return null
  }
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
    /** `surface[sessionId]` verbatim, else null (honest absence, no empty fake surface). */
    surface: (id) => {
      const surface = table('surface')[id]
      return asyncJson(surface === undefined ? null : surface)
    },
    /** `trees[sessionId][absoluteDir]`; unknown dirs answer null (no invented listing). */
    tree: (id, path) => {
      const pages = table('trees')[id]
      const page = isRecord(pages) ? pages[path] : undefined
      return asyncJson(page === undefined ? null : page)
    },
    content: (id, artifactId, as = 'content') => {
      const entry = contentEntry(id, artifactId)
      if (entry === null) return Promise.resolve(null)
      if (as === 'diff') {
        if (typeof entry.diff !== 'string') return Promise.resolve(null)
        return Promise.resolve({ bytes: encodeUtf8(entry.diff), contentType: 'text/x-diff' })
      }
      // Bytes are returned directly: JSON cloning would flatten a Uint8Array.
      return Promise.resolve(contentBytes(entry.content))
    },
    image: (id, imageId) => {
      const entry = table('images')[id]?.[imageId]
      if (!isRecord(entry)) return Promise.resolve(null)
      return Promise.resolve({
        bytes: decodeBase64(entry.base64 ?? ''),
        contentType: entry.contentType ?? 'application/octet-stream',
      })
    },
    commandOutput: (id, commandId) => asyncJson(table('commandOutputs')[id]?.[commandId] ?? null),
    /** Replay the captured surface frames in order (explicit replay key only). */
    openSurfaceStream: (id, sinceRevision, handlers) => {
      const frames = table('surfaceEvents')[id]
      for (const frame of Array.isArray(frames) ? frames : []) {
        const revision = frame?.revision ?? frame?.surface?.revision
        if (Number.isFinite(sinceRevision) && Number.isFinite(revision) && revision <= sinceRevision) continue
        handlers.onFrame(JSON.parse(JSON.stringify(frame)))
      }
      return () => {}
    },
    /**
     * Replay a retained terminal stream from captured real output text:
     * `terminal.attached` then `terminal.output` chunks. Missing captures answer
     * an honest error, never a fake empty screen.
     */
    openTerminalStream: (id, streamId, handlers) => {
      const output = table('terminalOutput')[id]?.[streamId]
      if (typeof output !== 'string') {
        handlers.onError?.({ code: 'terminal/unavailable', message: `no retained output captured for ${streamId}` })
        return () => {}
      }
      handlers.onFrame({
        eventType: 'terminal.attached',
        sessionId: id,
        streamId,
        windowStart: 0,
        totalBytes: encodeUtf8(output).byteLength,
        truncated: false,
      })
      const chunk = 4096
      let offset = 0
      for (let index = 0; index < output.length; index += chunk) {
        const text = output.slice(index, index + chunk)
        const bytes = encodeUtf8(text)
        handlers.onFrame({
          eventType: 'terminal.output',
          sessionId: id,
          streamId,
          offset,
          chunkBase64: base64Of(bytes),
        })
        offset += bytes.byteLength
      }
      return () => {}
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

/** Canonical base64 of bytes (browser `btoa`, Node's global `btoa`). */
export function base64Of(bytes) {
  let binary = ''
  for (const byte of bytes) binary += String.fromCharCode(byte)
  return globalThis.btoa(binary)
}

/** Choose the data source: explicit replay script first, live Pharos otherwise. */
export function createPharosApi(options = {}) {
  const replay = globalThis.__PHAROS_REPLAY__
  if (isRecord(replay) && options.allowReplay !== false) return replayPharosApi(replay)
  return livePharosApi(options)
}
