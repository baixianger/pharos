/**
 * Pharos Host Gateway: the dsh Host Remote wire over real Pharos data.
 *
 * The vendored dsh client (connection + api-gateway + generated Typert remotes)
 * talks to a Host through exactly two transports:
 *
 *   - unary  `POST /api/<namespace>/<method>` with a `client-request` envelope,
 *            answered by a `server-response` envelope;
 *   - streams one WebSocket `/api/remote.mux` carrying `open|item|end|cancel`
 *            frames for logical endpoints (`$events`, `workspace/follow`,
 *            `session/control`, `session/follow`, …).
 *
 * This module installs those two transports and answers them from the real
 * Pharos HTTP/WS surface through the pure mappers (`map-session`, `map-hitl`).
 * It replaces Phase 3a's empty-session stand-in: session list, workspace,
 * transcript parts, streaming/in-progress state, approvals and questions are
 * now served from real Host data. Anything Pharos cannot supply answers with
 * the wire's `undefined` (an ok result without `value`) so the stock client's
 * own capability handling hides it — nothing is invented.
 *
 * Converted dsh assets remain 100% stock; this file is data only.
 */
import {
  appendedTurnEntries,
  controlBaseline,
  epochMs,
  followSnapshot,
  sessionListValue,
  workspaceBaseline,
} from './map-session.js'
import {
  approvalRequest,
  pharosApprovalDecision,
  pharosQuestionResolution,
  questionRequest,
} from './map-hitl.js'

const REMOTE_MUX_PATH = '/api/remote.mux'
const EVENTS_RESULT_PATH = '/api/$events/result'

/** Wire's `undefined` result: an ok response with no `value` member. */
const NO_VALUE = Symbol('pharos-host-no-value')

function isRecord(value) {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function clone(value) {
  return value === undefined ? undefined : JSON.parse(JSON.stringify(value))
}

function argsSummary(args) {
  try {
    const text = JSON.stringify(args)
    return text !== undefined && text.length > 200 ? `${text.slice(0, 200)}…` : (text ?? 'undefined')
  } catch {
    return '[unserializable]'
  }
}

function themePreference() {
  const query = new URLSearchParams(globalThis.location?.search ?? '')
  const fromQuery = query.get('theme')
  if (fromQuery === 'light' || fromQuery === 'dark' || fromQuery === 'system') return fromQuery
  try {
    const stored = globalThis.localStorage?.getItem('pharos.theme')
    if (stored === 'light' || stored === 'dark' || stored === 'system') return stored
  } catch {
    // file:// origins may deny storage access; keep the system preference.
  }
  return 'system'
}

/** dsh settings documents are host chrome; this gateway owns the two Pharos drives. */
function settingsView(chrome, overrides) {
  const view = clone(chrome.settings)
  for (const namespace of view.namespaces) {
    if (namespace.ns === 'ui-theme') {
      namespace.value = {
        ...(namespace.value ?? {}),
        preference: overrides.theme ?? themePreference(),
      }
      namespace.base = { ...(namespace.base ?? {}), preference: namespace.value.preference }
    }
    if (namespace.ns === 'permission') {
      namespace.value = { ...(namespace.value ?? {}), defaultPreset: overrides.defaultPreset ?? 'safe' }
      namespace.base = { ...(namespace.base ?? {}), defaultPreset: 'safe' }
    }
  }
  return view
}

/** One generated Host Gateway instance over one Pharos data source. */
export function createHostGateway(options) {
  const api = options.api
  const chrome = options.chrome
  const home = options.home ?? '/'
  const debug = options.debug === true
  const log = (...args) => {
    if (debug) console.info('[pharos:host]', ...args)
  }

  const state = {
    sessions: [],
    turns: new Map(),
    progress: new Map(),
    configs: new Map(),
    loaded: null,
    streams: new Map(),
    sockets: new Set(),
    hitlEventIds: new Map(),
    nextEventId: 1,
    streamedTurns: new Set(),
    settingsOverrides: { theme: themePreference(), defaultPreset: 'safe' },
    unhandled: new Set(),
    disposed: false,
  }

  const ensureLoaded = () => {
    if (state.loaded === null) {
      state.loaded = (async () => {
        state.sessions = (await api.listSessions()) ?? []
        await Promise.all(
          state.sessions.map(async (session) => {
            const id = session.sessionId
            const [progress, config] = await Promise.all([
              api.progress(id).catch(() => null),
              api.config(id).catch(() => null),
            ])
            if (progress !== null) state.progress.set(id, progress)
            if (config !== null) state.configs.set(id, config)
          }),
        )
        log('loaded', state.sessions.length, 'sessions')
      })()
    }
    return state.loaded
  }

  const turnsFor = async (id) => {
    if (!state.turns.has(id)) {
      const turns = (await api.history(id).catch(() => [])) ?? []
      state.turns.set(id, turns)
    }
    return state.turns.get(id)
  }

  /** Mutable status the browser may change (settings mutations). */
  const chromeFor = () => ({
    ...clone(chrome),
    settings: settingsView(chrome, state.settingsOverrides),
  })

  const deliver = (streamId, value) => {
    for (const socket of state.sockets) socket.deliver({ type: 'item', streamId, value })
  }

  const sendEnvelope = (rpcId, result) => ({ type: 'server-response', rpcId, result })

  const json = (value) =>
    new Response(JSON.stringify(value), { status: 200, headers: { 'content-type': 'application/json' } })

  /** Pending HITL: push any approval/question not yet delivered to the browser. */
  const pushPendingHitl = async () => {
    const sessions = state.sessions
    for (const session of sessions) {
      const interactions = await api.interactions(session.sessionId).catch(() => null)
      if (interactions === null) continue
      for (const approval of interactions.approvals ?? []) {
        if (state.hitlEventIds.has(approval.approvalId)) continue
        const eventId = `pharos-approval-${state.nextEventId++}`
        state.hitlEventIds.set(approval.approvalId, eventId)
        for (const socket of state.sockets) {
          socket.deliver({
            type: 'item',
            streamId: socket.eventsStreamId,
            value: {
              type: 'waterfall',
              event: 'approval/request',
              eventId,
              agentId: session.sessionId,
              request: approvalRequest(approval),
            },
          })
        }
        log('pushed approval', approval.approvalId, 'for', session.sessionId)
      }
      for (const question of interactions.questions ?? []) {
        if (state.hitlEventIds.has(question.requestId)) continue
        const eventId = `pharos-question-${state.nextEventId++}`
        state.hitlEventIds.set(question.requestId, eventId)
        for (const socket of state.sockets) {
          socket.deliver({
            type: 'item',
            streamId: socket.eventsStreamId,
            value: {
              type: 'waterfall',
              event: 'user-questions/request',
              eventId,
              agentId: session.sessionId,
              request: questionRequest(question),
            },
          })
        }
        log('pushed question', question.requestId, 'for', session.sessionId)
      }
    }
  }

  /** `POST /api/$events/result` — the browser's answer to one HITL waterfall. */
  const handleEventResult = async (args) => {
    const result = args ?? {}
    log('events/result', argsSummary(result))
    const eventId = result.eventId
    const outcome = result.outcome ?? {}
    if (typeof eventId !== 'string') return sendEnvelope('', { ok: true })
    let resolved = null
    for (const [recordId, mapped] of state.hitlEventIds) {
      if (mapped === eventId) resolved = recordId
    }
    if (resolved === null) return { ok: true }
    if (outcome.kind === 'next') return { ok: true }
    const sessions = state.sessions
    for (const session of sessions) {
      const interactions = await api.interactions(session.sessionId).catch(() => null)
      if (interactions === null) continue
      const approval = (interactions.approvals ?? []).find((entry) => entry.approvalId === resolved)
      if (approval !== undefined) {
        // The dsh card already answers in dsh vocabulary (`allowed-once` |
        // `rejected`); map that to the Pharos durable decision vocabulary.
        const decision = outcome.kind === 'result' && outcome.value === 'allowed-once' ? 'allowed-once' : 'rejected'
        await api.resolveApproval(session.sessionId, resolved, pharosApprovalDecision(decision))
        state.hitlEventIds.delete(resolved)
        log('resolved approval', resolved, decision)
        return { ok: true }
      }
      const question = (interactions.questions ?? []).find((entry) => entry.requestId === resolved)
      if (question !== undefined) {
        const answer = outcome.kind === 'result' ? outcome.value : undefined
        const body =
          answer === undefined
            ? { outcome: 'cancelled', answers: [] }
            : pharosQuestionResolution(answer, 'answered')
        await api.resolveQuestion(session.sessionId, resolved, body)
        state.hitlEventIds.delete(resolved)
        log('resolved question', resolved, body.outcome)
        return { ok: true }
      }
    }
    state.hitlEventIds.delete(resolved)
    return { ok: true }
  }

  /** Open one logical Host Remote stream for a browser stream id. */
  const openStream = async (socket, streamId, endpoint, args) => {
    state.streams.set(streamId, { endpoint, args })
    switch (endpoint) {
      case '$events': {
        socket.eventsStreamId = streamId
        deliver(streamId, { type: 'ready', clientId: 'pharos-host', host: { home } })
        await pushPendingHitl()
        return
      }
      case 'remoteAccess/follow':
        deliver(streamId, { type: 'baseline', owner: true })
        return
      case 'workspace/follow': {
        await ensureLoaded()
        deliver(streamId, workspaceBaseline(state.sessions))
        return
      }
      case 'session/control': {
        await ensureLoaded()
        const entries = []
        for (const session of state.sessions) {
          entries.push({
            session,
            turns: await turnsFor(session.sessionId),
            progress: state.progress.get(session.sessionId) ?? { goal: null, todos: [] },
            config: state.configs.get(session.sessionId) ?? { mode: 'safe' },
          })
        }
        deliver(streamId, controlBaseline(entries))
        return
      }
      case 'session/follow': {
        const address = args?.request?.address
        const sessionId = address?.kind === 'session' ? address.sessionId : undefined
        const session = state.sessions.find((entry) => entry.sessionId === sessionId)
        if (session === undefined) {
          for (const target of state.sockets) {
            target.deliver({
              type: 'error',
              streamId,
              error: { code: 'session/not-found', message: `unknown session ${String(sessionId)}`, details: {} },
            })
          }
          return
        }
        const turns = await turnsFor(sessionId)
        deliver(
          streamId,
          followSnapshot({
            session,
            turns,
            progress: state.progress.get(sessionId) ?? { goal: null, todos: [] },
            config: state.configs.get(sessionId) ?? { mode: 'safe' },
          }),
        )
        state.streams.set(streamId, { endpoint, args, sessionId, cursor: snapshotCursor(turns) })
        return
      }
      case 'job/list':
        // Real dsh answers the job stream with a rows frame; Pharos surfaces no
        // provider job list, so the stock UI shows no jobs (never invented).
        deliver(streamId, { type: 'rows', jobs: [] })
        return
      case 'account/watch':
        // No account surface is exposed by Pharos; the client tolerates silence.
        return
      default:
        if (!state.unhandled.has(endpoint)) {
          state.unhandled.add(endpoint)
          log('unhandled stream', endpoint, argsSummary(args))
        }
    }
  }

  /**
   * Host model catalog from models Pharos actually observed in real usage parts.
   * A provider/model never seen in a transcript is not advertised (no invented
   * catalogue); an empty catalog leaves the stock model chip capability-hidden.
   */
  const modelCatalogFromKnownModels = async () => {
    const seen = new Map()
    for (const session of state.sessions) {
      const turns = await turnsFor(session.sessionId)
      for (const turn of turns) {
        for (const part of Array.isArray(turn.parts) ? turn.parts : []) {
          if (part?.type !== 'usage') continue
          if (typeof part.provider !== 'string' || typeof part.model !== 'string') continue
          seen.set(`${part.provider}\u0000${part.model}`, { provider: part.provider, model: part.model })
        }
      }
    }
    const groups = new Map()
    for (const { provider, model } of seen.values()) {
      const group = groups.get(provider) ?? { id: provider, name: provider, models: [] }
      group.models.push({ id: model, name: model })
      groups.set(provider, group)
    }
    const first = [...seen.values()][0]
    return {
      default: first === undefined ? { provider: '', model: '' } : { provider: first.provider, model: first.model },
      routableProviders: [...groups.keys()],
      groups: [...groups.values()],
      failures: [],
    }
  }

  const snapshotCursor = (turns) => {
    let seq = 3
    for (const turn of turns) {
      const parts = Array.isArray(turn.parts) ? turn.parts.length : 0
      seq += parts * 2 + 5
    }
    return seq
  }

  const cancelStream = (streamId) => {
    state.streams.delete(streamId)
  }

  /** Unary Host RPC dispatch. Returns the `result` object or NO_VALUE. */
  const handleUnary = async (method, args) => {
    switch (method) {
      case 'settings/describe':
        return chromeFor().settings
      case 'settings/mutate': {
        const ns = args?.ns
        const ops = Array.isArray(args?.ops) ? args.ops : []
        for (const op of ops) {
          const path = Array.isArray(op?.path) ? op.path : []
          if (ns === 'ui-theme' && path[0] === 'preference' && typeof op.value === 'string') {
            state.settingsOverrides.theme = op.value
          }
          if (ns === 'permission' && path[0] === 'defaultPreset' && typeof op.value === 'string') {
            state.settingsOverrides.defaultPreset = op.value
          }
        }
        const view = chromeFor().settings.namespaces.find((entry) => entry.ns === ns)
        return view === undefined
          ? { code: 'gateway/unknown-namespace', message: `unknown settings namespace ${String(ns)}` }
          : { ...view, revision: (view.revision ?? 0) + 1 }
      }
      case 'agentPresets/list':
        return clone(chrome.agentPresets)
      case 'permissionPresets/catalog':
        return clone(chrome.permissionPresets)
      case 'llm/listProviders':
        return clone(chrome.providers)
      case 'llm/listConfigurableProviders':
        return []
      case 'session/list':
        await ensureLoaded()
        return sessionListValue(state.sessions)
      case 'session/modelCatalog':
        return modelCatalogFromKnownModels()
      case 'session/create': {
        const summary = await api.createSession({
          workspacePath: typeof args?.cwd === 'string' ? args.cwd : undefined,
        })
        if (summary !== null && typeof summary?.sessionId === 'string') {
          state.sessions = [...state.sessions.filter((entry) => entry.sessionId !== summary.sessionId), summary]
        }
        return { sessionId: summary?.sessionId ?? '' }
      }
      case 'session/prompt': {
        const sessionId = args?.sessionId
        const content = Array.isArray(args?.content) ? args.content : []
        const text = content
          .filter((part) => isRecord(part) && part.type === 'text' && typeof part.text === 'string')
          .map((part) => part.text)
          .join('\n')
        await api.sendMessage(sessionId, text)
        return { accepted: true }
      }
      case 'session/cancel':
        await api.stopSession(args?.sessionId)
        return { accepted: true }
      default:
        if (!state.unhandled.has(method)) {
          state.unhandled.add(method)
          log('unhandled unary', method, argsSummary(args))
        }
        return NO_VALUE
    }
  }

  /**
   * Handle a live Pharos ClientEvent: append the newly committed turn to an
   * already-open `session/follow` stream so the transcript keeps growing
   * without a reload. Real events only — no optimistic rows are invented.
   */
  const handleClientEvent = async (event) => {
    const type = event?.eventType
    if (type !== 'turnCompleted' && type !== 'sessionUpdated') return
    const sessionId = event?.turn?.sessionId ?? event?.session?.sessionId
    if (typeof sessionId !== 'string') return
    if (type === 'sessionUpdated') {
      const summary = event.session
      if (summary !== undefined) {
        state.sessions = state.sessions.map((entry) =>
          entry.sessionId === summary.sessionId ? { ...entry, ...summary } : entry,
        )
      }
      return
    }
    const follow = [...state.streams.entries()].filter(
      ([, stream]) => stream.endpoint === 'session/follow' && stream.sessionId === sessionId,
    )
    state.turns.delete(sessionId)
    const turns = await turnsFor(sessionId)
    for (const [streamId, stream] of follow) {
      const known = state.streamedTurns.has(`${streamId}:${event.turn?.turnId}`)
      const turn = turns.find((entry) => entry.turnId === event.turn?.turnId)
      if (turn === undefined) continue
      const suffix = appendedTurnEntries(stream.cursor + 1, turn)
      // A echoed turn is only appended once; the guard also avoids duplicate
      // records when the snapshot already carried this turn's prefix.
      if (known) continue
      state.streamedTurns.add(`${streamId}:${event.turn?.turnId}`)
      for (const entry of suffix.entries) deliver(streamId, entry)
      stream.cursor = suffix.cursor
    }
  }

  const install = () => {
    const RealFetch = globalThis.fetch?.bind(globalThis)
    const RealWebSocket = globalThis.WebSocket
    globalThis.fetch = async (input, init) => {
      const href = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url
      let url
      try {
        url = new URL(href, globalThis.location?.href ?? 'http://pharos.local/')
      } catch {
        return RealFetch ? RealFetch(input, init) : json({})
      }
      if (url.pathname === EVENTS_RESULT_PATH) {
        let envelope = {}
        try {
          envelope = JSON.parse(String(init?.body ?? '{}'))
        } catch {
          envelope = {}
        }
        const rpcId = typeof envelope.rpcId === 'string' ? envelope.rpcId : ''
        try {
          const value = await handleEventResult(envelope.payload?.args)
          return json(sendEnvelope(rpcId, { ok: true, value }))
        } catch (error) {
          return json(
            sendEnvelope(rpcId, {
              ok: false,
              error: {
                code: 'gateway/internal',
                message: error instanceof Error ? error.message : String(error),
                details: {},
              },
            }),
          )
        }
      }
      const remote = /\/api\/([^/]+)\/([^/]+)$/.exec(url.pathname)
      if (remote === null) {
        if (url.pathname.startsWith('/api/')) {
          if (!state.unhandled.has(url.pathname)) {
            state.unhandled.add(url.pathname)
            log('unhandled route', url.pathname)
          }
          return new Response('pharos host: route not wired', { status: 404 })
        }
        return RealFetch ? RealFetch(input, init) : new Response('', { status: 404 })
      }
      let envelope = {}
      try {
        envelope = JSON.parse(String(init?.body ?? '{}'))
      } catch {
        envelope = {}
      }
      const rpcId = typeof envelope.rpcId === 'string' ? envelope.rpcId : ''
      const method = `${remote[1]}/${remote[2]}`
      try {
        const value = await handleUnary(method, envelope.payload?.args ?? {})
        return json(
          sendEnvelope(rpcId, value === NO_VALUE ? { ok: true } : { ok: true, value: value === undefined ? null : value }),
        )
      } catch (error) {
        const code = error?.code ?? 'gateway/internal'
        return json(
          sendEnvelope(rpcId, {
            ok: false,
            error: {
              code: typeof code === 'string' ? code : 'gateway/internal',
              message: error instanceof Error ? error.message : String(error),
              details: isRecord(error?.details) ? error.details : {},
            },
          }),
        )
      }
    }
    globalThis.WebSocket = createMuxSocket(RealWebSocket)
    const unwatch = api.openEvents({
      onEvent: (event) => {
        void handleClientEvent(event)
      },
      onError: (error) => log('event stream error', error?.message ?? error),
      onClose: () => log('event stream closed'),
    })
    state.disposers = [unwatch]
  }

  /** Mux WebSocket shim: same surface the stock gateway client uses. */
  const createMuxSocket = (RealWebSocket) => {
    return class PharosMuxSocket {
      static CONNECTING = 0
      static OPEN = 1
      static CLOSING = 2
      static CLOSED = 3
      constructor(url) {
        this.url = String(url)
        this.readyState = PharosMuxSocket.CONNECTING
        this.bufferedAmount = 0
        this.protocol = ''
        this.extensions = ''
        this.binaryType = 'arraybuffer'
        this.eventsStreamId = null
        this.listeners = new Map()
        this.onopen = null
        this.onmessage = null
        this.onclose = null
        this.onerror = null
        this.fallback = null
        const href = this.url
        let pathname = ''
        try {
          pathname = new URL(href, globalThis.location?.href ?? 'http://pharos.local/').pathname
        } catch {
          pathname = ''
        }
        if (pathname !== REMOTE_MUX_PATH) {
          // Not a Host Remote stream: keep the real browser socket (Pharos's own
          // `/api/v1/events` is opened through the captured native constructor).
          this.fallback = new RealWebSocket(href)
          return
        }
        queueMicrotask(() => {
          if (this.readyState !== PharosMuxSocket.CONNECTING) return
          this.readyState = PharosMuxSocket.OPEN
          state.sockets.add(this)
          this.emit('open', { type: 'open' })
          if (this.eventsStreamId !== null) void pushPendingHitl()
        })
      }

      addEventListener(type, listener) {
        const set = this.listeners.get(type) ?? new Set()
        set.add(listener)
        this.listeners.set(type, set)
      }

      removeEventListener(type, listener) {
        this.listeners.get(type)?.delete(listener)
      }

      send(data) {
        if (this.fallback !== null) {
          this.fallback.send(data)
          return
        }
        let frame
        try {
          frame = JSON.parse(String(data))
        } catch {
          return
        }
        if (frame.type === 'open' && typeof frame.streamId === 'string' && typeof frame.endpoint === 'string') {
          void openStream(this, frame.streamId, frame.endpoint, frame.payload?.args ?? {})
          return
        }
        if (frame.type === 'cancel' && typeof frame.streamId === 'string') {
          cancelStream(frame.streamId)
        }
      }

      deliver(frame) {
        if (this.readyState !== PharosMuxSocket.OPEN) return
        this.emit('message', { type: 'message', data: JSON.stringify(frame) })
      }

      close(code = 1000, reason = '') {
        if (this.fallback !== null) {
          this.fallback.close(code, reason)
          return
        }
        if (this.readyState >= PharosMuxSocket.CLOSING) return
        this.readyState = PharosMuxSocket.CLOSED
        state.sockets.delete(this)
        this.emit('close', { type: 'close', code, reason, wasClean: true })
      }

      emit(type, event) {
        const handler = this[`on${type}`]
        if (typeof handler === 'function') handler(event)
        for (const listener of this.listeners.get(type) ?? []) listener(event)
      }
    }
  }

  return {
    state,
    api,
    chromeFor,
    install,
    /** Refresh loaded state (used by replay screenshots after fixtures change). */
    async reload() {
      state.loaded = null
      state.turns.clear()
      await ensureLoaded()
    },
    handleUnaryForTest: handleUnary,
    handleEventResultForTest: handleEventResult,
    dispose() {
      state.disposed = true
      for (const disposer of state.disposers ?? []) {
        try {
          disposer()
        } catch {
          // ignore shutdown races
        }
      }
      for (const socket of [...state.sockets]) socket.close()
    },
  }
}
