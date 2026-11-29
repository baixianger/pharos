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
  artifactForPath,
  fileListing,
  fileStat,
  fileText,
  hasData,
  mergeProjectionValues,
  projectRoot,
  resolveWorkspacePath,
  rightPanelTabs,
  sectionOf,
  surfaceProjections,
  terminalEnvironment,
  terminalInfos,
  terminalDisplayText,
  terminalRetainedStreams,
  terminalSnapshotFrames,
  visibleSections,
  WORKSPACE_READ_MAX_BYTES,
} from './map-surface.js'
import {
  approvalRequest,
  pharosApprovalDecision,
  pharosQuestionResolution,
  questionRequest,
} from './map-hitl.js'
import { decodeBase64 } from './pharos-api.js'

const REMOTE_MUX_PATH = '/api/remote.mux'
const EVENTS_RESULT_PATH = '/api/$events/result'

/**
 * Whether a path is one dsh Host Remote unary call (`/api/<namespace>/<method>`).
 *
 * This is the *only* URL shape the gateway owns. The real Pharos API lives under
 * `/api/v1/...` (three or more segments) and must reach the real network stack,
 * because the Pharos data client itself runs through the same patched `fetch`
 * in live mode; treating it as Host wire would 404 every live Pharos request.
 */
export function isHostRemotePath(pathname) {
  if (typeof pathname !== 'string' || !/^\/api\/[^/]+\/[^/]+$/.test(pathname)) return false
  // The real Pharos API is versioned (`/api/v1/...`); its 'v1' is not a Host
  // Remote namespace, so those paths always belong to the real network stack.
  return !pathname.startsWith('/api/v1/')
}

/** Wire's `undefined` result: an ok response with no `value` member. */
const NO_VALUE = Symbol('pharos-host-no-value')

function isRecord(value) {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function clone(value) {
  return value === undefined ? undefined : JSON.parse(JSON.stringify(value))
}

/**
 * One unary result together with an optional out-of-band byte attachment.
 * dsh carries `Uint8Array` result fields in a `multipart/form-data` response:
 * the JSON envelope keeps `null` at `path` and the bytes travel beside it.
 */
class BinaryResult {
  constructor(value, bytes, path) {
    this.value = value
    this.bytes = bytes
    this.path = path
  }
}

/** Honest Host Remote failure; the browser client rebuilds a typed RemoteError. */
function hostError(code, message, details = {}) {
  const error = new Error(message)
  error.code = code
  error.details = details
  return error
}

function normalizePath(value) {
  return typeof value === 'string' ? value.replace(/\\/g, '/') : ''
}

const strictDecoder = new TextDecoder('utf-8', { fatal: true })

/** Strict UTF-8 decode; null when the real bytes are not text (honest refusal). */
function decodeUtf8(bytes) {
  try {
    return strictDecoder.decode(bytes)
  } catch {
    return null
  }
}

/** Browser `setTimeout`, bounded surface fetch for latency-sensitive streams. */
function withTimeout(promise, ms, fallback = null) {
  let timer = null
  const timeout = new Promise((resolve) => {
    timer = globalThis.setTimeout(() => resolve(fallback), ms)
  })
  return Promise.race([promise.catch(() => fallback), timeout]).finally(() => {
    if (timer !== null) globalThis.clearTimeout(timer)
  })
}

/**
 * Map dsh's Host bundle URL forms onto the byte-vendored per-package tree.
 *
 * The stock dsh web Host serves one-resource combo URLs
 * (`vendor/dsh/plugins/??@scope/pkg/client.js&rev=<rev>`) and the module system
 * derives lazily-loaded chunks from them as
 * `vendor/dsh/plugins/@scope/pkg/client.<chunk>.js?rev=<rev>`. Pharos vendors one
 * directory per package named after the unscoped package (`…/pkg/client.js`), so
 * both forms are rewritten onto that tree; URLs already in the vendored form are
 * returned untouched.
 *
 * @param raw - a boot-graph row URL or a chunk URL derived from one.
 * @returns the byte-vendored asset URL.
 */
export function rewriteVendoredBundleUrl(raw) {
  const url = String(raw)
  // The combo form embeds its own `??` marker, so only look for the query
  // separator after that marker (chunk URLs use the plain `?rev=` form).
  const comboAt = url.indexOf('/??')
  const queryAt = url.indexOf('?', comboAt === -1 ? 0 : comboAt + 3)
  const path = queryAt === -1 ? url : url.slice(0, queryAt)
  const query = queryAt === -1 ? '' : url.slice(queryAt)
  let head
  let resource
  const combo = path.indexOf('/??')
  if (combo !== -1) {
    head = path.slice(0, combo)
    resource = path.slice(combo + 3)
  } else {
    const scoped = path.indexOf('/@')
    if (scoped === -1) return url
    head = path.slice(0, scoped)
    resource = path.slice(scoped + 1)
  }
  const firstSlash = resource.indexOf('/')
  if (firstSlash === -1) return url
  let packageId
  let file
  if (resource.startsWith('@')) {
    // Scoped package ids carry one slash themselves (`@scope/name`).
    const nameSlash = resource.indexOf('/', firstSlash + 1)
    if (nameSlash === -1) return url
    packageId = resource.slice(0, nameSlash)
    file = resource.slice(nameSlash + 1)
  } else {
    packageId = resource.slice(0, firstSlash)
    file = resource.slice(firstSlash + 1)
  }
  // The byte-vendored tree names each package directory after the unscoped name.
  const short = packageId.includes('/') ? packageId.slice(packageId.indexOf('/') + 1) : packageId
  // A combo resource joins its query members with `&` (`client.js&rev=r`); the
  // fallback is a single real file, so re-spell that member as a normal query.
  let fileName = file
  let effectiveQuery = query
  const amp = file.indexOf('&')
  if (amp !== -1) {
    fileName = file.slice(0, amp)
    effectiveQuery = `?${file.slice(amp + 1)}`
  }
  return `${head}/${short}/${fileName}${effectiveQuery}`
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
  const strictHistory = options.strictHistory === true
  const prefix = typeof options.hostRemotePrefix === 'string' ? options.hostRemotePrefix.replace(/\/$/, '') : ''
  const hostPath = (pathname) => prefix && pathname.startsWith(`${prefix}/api/`) ? pathname.slice(prefix.length) : pathname
  let scopedEventChain = Promise.resolve()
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
    fencedHitlCards: new Map(),
    nextEventId: 1,
    streamedTurns: new Set(),
    promptPending: new Map(),
    promptTurns: new Map(),
    sessionResyncs: new Map(),
    invalidHistory: new Set(),
    historyEpochs: new Map(),
    settingsOverrides: { theme: themePreference(), defaultPreset: 'safe' },
    unhandled: new Set(),
    disposed: false,
    /** Phase-2 session surface cache: sessionId → SessionSurface | null. */
    surfaces: new Map(),
    surfacePending: new Map(),
    surfaceStreams: new Map(),
    surfaceListeners: new Set(),
    /** One live `workspaceFiles/changes` watcher per logical mux stream. */
    workspaceWatches: new Map(),
    /** One `session/observeProjections` observer per logical mux stream. */
    projectionObservers: new Map(),
    /** Real retained surface stream claimed by each `terminal/create` request. */
    terminalClaims: new Map(),
    terminalTitles: new Map(),
    terminalClosed: new Set(),
  }

  const rememberPromptTurn = (sessionId, turnId, requestId) => {
    state.promptTurns.set(JSON.stringify([sessionId, turnId]), requestId)
    if (state.promptTurns.size > 512) state.promptTurns.delete(state.promptTurns.keys().next().value)
  }
  const observePromptReceipt = async (sessionId, pending) => {
    if (typeof api.requestReceipt !== 'function') throw hostError('gateway/submission-unknown', 'Prompt receipt unavailable')
    const receipt = await Promise.race([withTimeout(api.requestReceipt(sessionId, pending.requestId), options.promptObservationTimeoutMs ?? 2000), pending.cancelled])
    if (state.disposed) throw hostError('gateway/disposed', 'Session frame closed')
    if (state.promptPending.get(sessionId) !== pending) {
      if (pending.turnId && state.promptTurns.get(JSON.stringify([sessionId, pending.turnId])) === pending.requestId) return
      throw hostError('gateway/submission-unknown', 'Prompt receipt unavailable')
    }
    const turn = receipt?.turn
    if (receipt?.sessionId !== sessionId || receipt?.requestId !== pending.requestId || !['running', 'terminal'].includes(receipt?.state) || turn?.sessionId !== sessionId || typeof turn?.turnId !== 'string' || turn.turnId === '') throw hostError('gateway/submission-unknown', 'Prompt receipt unavailable')
    rememberPromptTurn(sessionId, turn.turnId, pending.requestId)
  }

  // Same-generation observations may add detail but cannot retract existing
  // text, identifiers or structured values. Ambiguous corrections fail closed.
  const staleHistoryRead = Symbol('stale-history-read')
  const canonicalHistory = value => JSON.stringify(value, (key, item) => key === 'outlineSeq' ? undefined : item && typeof item === 'object' && !Array.isArray(item) ? Object.fromEntries(Object.entries(item).sort(([a], [b]) => a.localeCompare(b))) : item)
  const finalTurn = status => ['completed', 'failed', 'cancelled'].includes(status)
  const activeTurn = status => ['in_progress', 'needs_human', 'unknown'].includes(status)
  const growingText = new Set(['text', 'output', 'input', 'summary', 'diff', 'error'])
  const counters = new Set(['inputTokens', 'outputTokens', 'cachedInputTokens', 'reasoningTokens', 'usedTokens'])
  const grows = (old, next, key = '') => {
    if (old === null || old === undefined) return true
    if (Array.isArray(old)) return Array.isArray(next) && next.length >= old.length && old.every((v, i) => grows(v, next[i], key))
    if (typeof old === 'object') return next !== null && typeof next === 'object' && !Array.isArray(next) && Object.keys(old).every(k => k === 'outlineSeq' || grows(old[k], next[k], k))
    if (key === 'status') {
      if (['preparing','running'].includes(old)) return ['preparing','running','completed','failed','interrupted'].includes(next) && !(old === 'running' && next === 'preparing')
      return old === next
    }
    if (typeof old === 'string' && typeof next === 'string' && (growingText.has(key) || key === 'assistantText')) return next.startsWith(old)
    if (typeof old === 'number' && typeof next === 'number' && counters.has(key)) return next >= old
    return Object.is(old, next)
  }
  const turnExtends = (old, next) => {
    if (!next || old.turnId !== next.turnId || old.sessionId !== next.sessionId || old.turnNumber !== next.turnNumber || old.createdAt !== next.createdAt) return false
    if (finalTurn(old.status) ? old.status !== next.status : !(activeTurn(old.status) && (activeTurn(next.status) || finalTurn(next.status)))) return false
    const { status: _oldStatus, outlineSeq: _oldOutline, ...oldBody } = old
    const { status: _nextStatus, outlineSeq: _nextOutline, ...nextBody } = next
    // User prompts and step/tool identities remain exact; evolving assistant
    // text, metadata additions and usage counters may only grow.
    const oldPrompts = (old.parts ?? []).filter(part => part?.type === 'userText')
    const newPrompts = (next.parts ?? []).filter(part => part?.type === 'userText')
    if (JSON.stringify(oldPrompts) !== JSON.stringify(newPrompts)) return false
    return grows(oldBody, nextBody)
  }
  const historyExtends = (previous, current) => Array.isArray(current) && current.length >= previous.length && previous.every((turn, index) => turnExtends(turn, current[index]))
  const refreshHistoryChecked = async sessionId => {
    if (state.invalidHistory.has(sessionId)) throw hostError('gateway/history-changed', 'Session history changed; reload the session')
    const old = state.turns.get(sessionId)
    const epoch = (state.historyEpochs.get(sessionId) ?? 0) + 1
    state.historyEpochs.set(sessionId, epoch)
    const current = await api.history(sessionId)
    if (state.disposed || state.historyEpochs.get(sessionId) !== epoch) return staleHistoryRead
    if (state.invalidHistory.has(sessionId)) throw hostError('gateway/history-changed', 'Session history changed; reload the session')
    if (!Array.isArray(current) || (old && !historyExtends(old, current))) {
      state.invalidHistory.add(sessionId)
      throw hostError('gateway/history-changed', 'Session history changed; reload the session')
    }
    if (old && canonicalHistory(old) !== canonicalHistory(current)) {
      const session = sessionFor(sessionId)
      if (!session) throw hostError('gateway/history-changed', 'Session history unavailable')
      const cursorFor = turns => followSnapshot({ session, turns, progress: progressFor(sessionId), config: configFor(sessionId) }).cursor
      if (cursorFor(current) <= cursorFor(old)) {
        state.invalidHistory.add(sessionId)
        throw hostError('gateway/history-changed', 'Session history changed; reload the session')
      }
    }
    state.turns.set(sessionId, current)
    return current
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
      const turns = (await (strictHistory ? api.history(id) : api.history(id).catch(() => []))) ?? []
      state.turns.set(id, turns)
    }
    return state.turns.get(id)
  }

  const sessionFor = (sessionId) => state.sessions.find((entry) => entry.sessionId === sessionId)

  const progressFor = (sessionId) => state.progress.get(sessionId) ?? { goal: null, todos: [] }

  const configFor = (sessionId) => state.configs.get(sessionId) ?? { mode: 'safe' }

  // -------------------------------------------------------------------------
  // Phase-2 session surface cache (right-panel data source)
  // -------------------------------------------------------------------------

  /**
   * Publish one surface (or honest `null`) for a session: refresh the cache and
   * notify every consumer — `gateway.onSurface` listeners, real
   * `workspaceFiles/changes` watchers (artifact paths only) and
   * `session.observeProjections` observers.
   */
  const publishSurface = (sessionId, surface) => {
    state.surfaces.set(sessionId, surface ?? null)
    for (const listener of state.surfaceListeners) {
      try {
        listener(sessionId, surface ?? null)
      } catch (error) {
        log('surface listener failed', error instanceof Error ? error.message : error)
      }
    }
    notifyWorkspaceWatches(sessionId, surface ?? null)
    notifyProjectionObservers(sessionId, surface ?? null)
  }

  /** True for the honest "this session has no surface snapshot" HTTP error. */
  const isSurfaceAbsent = (error) =>
    error?.code === 'sessionSurfaceNotFound' ||
    error?.code === 'sessionNotFound' ||
    error?.code === 'http_404' ||
    error?.status === 404

  /**
   * Open (once) the Phase-2 surface change stream for one session. The stream is
   * the authoritative live source: a `snapshot` frame replaces the cache, an
   * `updated` frame refetches it.
   */
  const ensureSurfaceStream = (sessionId) => {
    if (state.surfaceStreams.has(sessionId)) return
    if (typeof api.openSurfaceStream !== 'function') return
    let dispose = null
    try {
      dispose = api.openSurfaceStream(sessionId, null, {
        onFrame: (frame) => {
          const type = frame?.eventType ?? frame?.type
          if (type === 'session.surface.snapshot') {
            if (isRecord(frame.surface)) publishSurface(sessionId, frame.surface)
            return
          }
          if (type === 'session.surface.updated') {
            void refreshSurface(sessionId).catch((error) => {
              log('surface refresh after update failed', error instanceof Error ? error.message : error)
            })
            return
          }
          if (type === 'session.surface.error') {
            log('surface stream error frame', frame.code, frame.message)
          }
        },
        onError: (error) => log('surface stream failed', error instanceof Error ? error.message : error),
        onClose: () => log('surface stream closed', sessionId),
      })
    } catch (error) {
      log('surface stream could not open', error instanceof Error ? error.message : error)
      return
    }
    state.surfaceStreams.set(sessionId, dispose ?? (() => {}))
  }

  /**
   * The cached surface for one session; fetched once on demand from the real
   * Phase-2 route. `null` is cached too (a session without a surface never gets
   * an invented one).
   */
  const surfaceFor = async (sessionId) => {
    if (typeof sessionId !== 'string' || sessionId === '') return null
    if (state.surfaces.has(sessionId)) return state.surfaces.get(sessionId)
    const pending = state.surfacePending.get(sessionId)
    if (pending !== undefined) return pending
    if (typeof api.surface !== 'function') return null
    ensureSurfaceStream(sessionId)
    // A replay/injected stream snapshot may already have landed synchronously.
    if (state.surfaces.has(sessionId)) return state.surfaces.get(sessionId)
    const task = (async () => {
      let surface = null
      try {
        surface = await api.surface(sessionId)
      } catch (error) {
        if (!isSurfaceAbsent(error)) {
          log('surface fetch failed', sessionId, error instanceof Error ? error.message : error)
        }
      }
      // The change stream wins a race with the one-shot snapshot read.
      if (state.surfaces.has(sessionId)) return state.surfaces.get(sessionId)
      publishSurface(sessionId, surface ?? null)
      return surface ?? null
    })()
    state.surfacePending.set(sessionId, task)
    try {
      return await task
    } finally {
      state.surfacePending.delete(sessionId)
    }
  }

  /** Force a refetch of one session's surface (surface `updated` frames). */
  const refreshSurface = async (sessionId) => {
    state.surfaces.delete(sessionId)
    return surfaceFor(sessionId)
  }

  /** Register a surface listener; called with `(sessionId, surface|null)`. */
  const onSurface = (listener) => {
    if (typeof listener !== 'function') return () => {}
    state.surfaceListeners.add(listener)
    return () => state.surfaceListeners.delete(listener)
  }

  /** R2.5 ordered tab plan for one session (async: ensures the surface is loaded). */
  const rightPanelPlan = async (sessionId) => rightPanelTabs(await surfaceFor(sessionId))

  /** `session/projections`-shaped values: 3b usage-derived values + real surface wins. */
  const projectionsFor = async (sessionId) => {
    const session = sessionFor(sessionId)
    if (session === undefined) return null
    const turns = await turnsFor(sessionId)
    const progress = progressFor(sessionId)
    const config = configFor(sessionId)
    // followSnapshot stamps turn.outlineSeq for the journal watermark. Build
    // projection values from that snapshot so outline seqs are stable across
    // refreshes (never compute outline before the stamp).
    const snapshot = followSnapshot({ session, turns, progress, config })
    const surface = state.surfaces.get(sessionId) ?? null
    const values = mergeProjectionValues(
      snapshot.projections.values,
      surface === null ? {} : surfaceProjections(surface, session),
    )
    return { asOfSeq: snapshot.cursor, values, surfaceRevision: surface?.revision ?? null }
  }

  /**
   * `workspaceFiles/changes` frames for a surface update. Pharos exposes no
   * generic filesystem watcher (the Phase-2 surface is the only source), so only
   * real artifact paths under the watched target are reported; everything else
   * stays honestly silent.
   */
  const notifyWorkspaceWatches = (sessionId, surface) => {
    for (const [streamId, watch] of state.workspaceWatches) {
      if (watch.sessionId !== sessionId) continue
      const revision = typeof surface?.revision === 'number' ? surface.revision : null
      if (revision !== null && watch.revision !== null && revision === watch.revision) continue
      watch.revision = revision
      if (surface === null) continue
      const artifacts = sectionOf(surface, 'artifacts')
      const items = Array.isArray(artifacts?.items) ? artifacts.items : []
      const target = normalizePath(watch.path).replace(/\/+$/, '')
      const changes = []
      for (const item of items) {
        if (!isRecord(item) || typeof item.path !== 'string') continue
        const artifactPath = normalizePath(item.path)
        if (artifactPath === target || artifactPath.startsWith(`${target}/`)) {
          changes.push({
            absolutePath: item.path,
            version: `pharos-surface-${typeof surface.revision === 'number' ? surface.revision : 0}-${String(item.id ?? '')}`,
          })
        }
      }
      for (const change of changes) deliver(streamId, { kind: 'change', change })
    }
  }

  /** Deliver one projection delta per surface update to `observeProjections` clients. */
  const notifyProjectionObservers = (sessionId, surface) => {
    for (const [streamId, observer] of state.projectionObservers) {
      if (observer.sessionId !== sessionId) continue
      void (async () => {
        const projection = await projectionsFor(sessionId)
        if (projection === null) return
        const changes = []
        for (const [key, value] of Object.entries(projection.values)) {
          if (JSON.stringify(observer.values[key]) === JSON.stringify(value)) continue
          changes.push({ key, val: value })
        }
        observer.values = projection.values
        if (changes.length === 0) return
        deliver(streamId, {
          type: 'projection',
          seq: typeof surface?.revision === 'number' ? surface.revision : projection.asOfSeq,
          changes,
        })
      })().catch((error) => log('projection observer failed', error instanceof Error ? error.message : error))
    }
  }

  /** Terminal title remembered in this Host lifetime (dsh rename is UI state). */
  const titledInfo = (info) => {
    const override = state.terminalTitles.get(info.id)
    return typeof override === 'string' && override !== '' ? { ...info, title: override } : info
  }

  /** `session.observeProjections` frame delivery bookkeeping. */
  const observeProjections = async (streamId, sessionId) => {
    await withTimeout(surfaceFor(sessionId), 1500)
    const projection = await projectionsFor(sessionId)
    if (projection === null) {
      for (const target of state.sockets) {
        target.deliver({
          type: 'error',
          streamId,
          error: { code: 'session/not-found', message: `unknown session ${String(sessionId)}`, details: {} },
        })
      }
      return
    }
    state.projectionObservers.set(streamId, { sessionId, values: projection.values })
    deliver(streamId, { type: 'ready' })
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

  /**
   * dsh's binary unary response: a `multipart/form-data` body carrying the JSON
   * envelope plus the real `Uint8Array` result fields. The envelope keeps `null`
   * at each attachment path and the client splices the bytes back in.
   */
  const binaryEnvelopeResponse = (rpcId, result) => {
    const metadata = {
      type: 'server-response',
      rpcId,
      result: { ok: true, value: result.value },
      attachments: [{ codec: 'bytes', part: 'bytes-0', path: result.path }],
    }
    const form = new FormData()
    form.append('metadata', JSON.stringify(metadata))
    form.append('bytes-0', new Blob([result.bytes]))
    return new Response(form, { status: 200 })
  }

  /** Pending HITL: push any approval/question not yet delivered to the browser. */
  const pushPendingHitl = async () => {
    const sessions = state.sessions
    for (const session of sessions) {
      const interactions = await api.interactions(session.sessionId).catch(() => null)
      if (interactions === null) continue
      for (const approval of interactions.approvals ?? []) {
        if (options.fencedInteractions && (approval.state !== 'pending' || !Number.isSafeInteger(approval.revision) || typeof approval.fingerprint !== 'string' || !approval.fingerprint || approval.deliveryState !== 'pending' || approval.withdrawn !== false)) continue
        if (state.hitlEventIds.has(approval.approvalId)) continue
        const eventId = `pharos-approval-${state.nextEventId++}`
        state.hitlEventIds.set(approval.approvalId, eventId)
        if (options.fencedInteractions) state.fencedHitlCards.set(eventId, { type: 'approval', sessionId: session.sessionId, card: structuredClone(approval) })
        for (const socket of state.sockets) {
          socket.deliver({
            type: 'item',
            streamId: socket.eventsStreamId,
            value: {
              type: 'waterfall',
              event: 'approval/request',
              eventId,
              agentId: session.sessionId,
              request: approvalRequest(approval, { includeParams: options.fencedInteractions === true }),
            },
          })
        }
        log('pushed approval', approval.approvalId, 'for', session.sessionId)
      }
      for (const question of interactions.questions ?? []) {
        if (options.fencedInteractions && (question.state !== 'pending' || !Number.isSafeInteger(question.revision) || typeof question.fingerprint !== 'string' || !question.fingerprint || question.deliveryState !== 'pending' || question.withdrawn !== false || question.answerable !== true)) continue
        if (state.hitlEventIds.has(question.requestId)) continue
        const eventId = `pharos-question-${state.nextEventId++}`
        state.hitlEventIds.set(question.requestId, eventId)
        if (options.fencedInteractions) state.fencedHitlCards.set(eventId, { type: 'question', sessionId: session.sessionId, card: structuredClone(question) })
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
    if (options.fencedInteractions) {
      const shown = state.fencedHitlCards.get(eventId)
      if (!shown) throw new Error('Interaction card is no longer available')
      const fence = { revision: shown.card.revision, fingerprint: shown.card.fingerprint }
      if (shown.type === 'approval') {
        const decision = outcome.kind === 'result' && outcome.value === 'allowed-once' ? 'allowedOnce' : 'rejected'
        await api.resolveApproval(shown.sessionId, resolved, decision, fence)
      } else {
        const answer = outcome.kind === 'result' ? outcome.value : undefined
        const body = answer === undefined ? { outcome: 'cancelled', answers: [] } : pharosQuestionResolution(answer, 'answered')
        await api.resolveQuestion(shown.sessionId, resolved, body, fence)
      }
      state.fencedHitlCards.delete(eventId)
      state.hitlEventIds.delete(resolved)
      return { ok: true }
    }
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
        const baseline = controlBaseline(entries)
        // Real surface projection values win over the usage-derived baseline
        // (plan/todos/goal/model/usage/subagents...) whenever one is cached.
        for (const entry of entries) {
          const surface = state.surfaces.get(entry.session.sessionId)
          const projection = baseline.value.projections[entry.session.sessionId]
          if (projection === undefined || !isRecord(surface)) continue
          projection.values = mergeProjectionValues(projection.values, surfaceProjections(surface, entry.session))
        }
        deliver(streamId, baseline)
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
        const pendingPrompt = state.promptPending.get(sessionId)
        if (pendingPrompt) await observePromptReceipt(sessionId, pendingPrompt)
        if (pendingPrompt) state.turns.delete(sessionId)
        const turns = await turnsFor(sessionId)
        const surface = await withTimeout(surfaceFor(sessionId), 1000)
        const snapshot = followSnapshot({
          session,
          turns,
          progress: state.progress.get(sessionId) ?? { goal: null, todos: [] },
          config: state.configs.get(sessionId) ?? { mode: 'safe' },
          rpcIdForTurn: turn => state.promptTurns.get(JSON.stringify([sessionId, turn.turnId])) ?? null,
        })
        // Surface-derived projections ride the same dsh projection wire views;
        // values the surface cannot prove keep the 3b usage-derived result.
        if (surface !== null) {
          snapshot.projections.values = mergeProjectionValues(
            snapshot.projections.values,
            surfaceProjections(surface, session),
          )
        }
        deliver(streamId, snapshot)
        for (const turn of turns) if (typeof turn.turnId === 'string') state.streamedTurns.add(`${streamId}:${turn.turnId}`)
        state.streams.set(streamId, { endpoint, args, sessionId, cursor: options.sessionScopedEvents === true ? snapshot.cursor : snapshotCursor(turns), openTurns: new Set(turns.filter(turn => !['completed', 'failed', 'cancelled'].includes(turn.status)).map(turn => turn.turnId)) })
        return
      }
      case 'workspaceFiles/changes': {
        const sessionId = args?.workspaceFileScopeId
        const path = normalizePath(args?.path)
        const surface = await withTimeout(surfaceFor(sessionId), 1500)
        if (surface === null || !hasData(surface, 'projectTree')) {
          // Pharos only observes the Phase-2 surface; a generic filesystem watch
          // is an honest unsupported capability (the stock tree keeps its
          // initial listing and refreshes manually).
          for (const target of state.sockets) {
            target.deliver({
              type: 'error',
              streamId,
              error: {
                code: 'workspace-file/watch-unsupported',
                message: 'Pharos can only watch session-surface artifact paths, not arbitrary workspace targets',
                details: { path },
              },
            })
          }
          return
        }
        state.workspaceWatches.set(streamId, {
          sessionId,
          path: resolveWorkspacePath(surface, path),
          revision: typeof surface.revision === 'number' ? surface.revision : null,
        })
        deliver(streamId, { kind: 'ready' })
        return
      }
      case 'terminal/attach': {
        const sessionId = args?.agentId
        const terminalId = args?.id
        const surface = await withTimeout(surfaceFor(sessionId), 1500)
        const frames = terminalSnapshotFrames(surface, terminalId, '')
        if (frames.length === 0) {
          for (const target of state.sockets) {
            target.deliver({
              type: 'error',
              streamId,
              error: {
                code: 'terminal/unavailable',
                message: 'Pharos has no retained terminal output for this identity (no PTY control)',
                details: {},
              },
            })
          }
          return
        }
        const info = titledInfo(frames[0].info)
        deliver(streamId, { ...frames[0], info })
        let sequence = 1
        let exitCode = info.exitCode
        const onFrame = (frame) => {
          const type = frame?.eventType ?? frame?.type
          if (type === 'terminal.output') {
            const bytes = decodeBase64(frame.chunkBase64 ?? frame.chunk_base64 ?? '')
            const text = decodeUtf8(bytes)
            if (text === null) {
              for (const target of state.sockets) {
                target.deliver({
                  type: 'error',
                  streamId,
                  error: { code: 'terminal/unavailable', message: 'retained output is not UTF-8 text', details: {} },
                })
              }
              return
            }
            sequence += 1
            // Presentation normalization only: a captured LF becomes the CRLF a
            // real PTY emits; no other byte of the retained output changes.
            deliver(streamId, { type: 'output', sequence, data: terminalDisplayText(text) })
            return
          }
          if (type === 'terminal.closed') {
            exitCode = typeof frame.exitCode === 'number' ? frame.exitCode : exitCode
            deliver(streamId, {
              type: 'state',
              info: { ...info, state: 'exited', exitCode: exitCode ?? null },
              writable: false,
            })
          }
        }
        let dispose = null
        try {
          dispose = api.openTerminalStream(sessionId, terminalId, {
            onFrame,
            onError: (error) => {
              for (const target of state.sockets) {
                target.deliver({
                  type: 'error',
                  streamId,
                  error: {
                    code: error?.code ?? 'terminal/unavailable',
                    message: error instanceof Error ? error.message : String(error?.message ?? 'terminal stream failed'),
                    details: {},
                  },
                })
              }
            },
            onClose: () => {
              for (const target of state.sockets) {
                target.deliver({ type: 'error', streamId, error: { code: 'terminal/disconnected', message: 'Terminal output disconnected', details: {} } })
              }
            },
          })
        } catch (error) {
          for (const target of state.sockets) {
            target.deliver({
              type: 'error',
              streamId,
              error: {
                code: 'terminal/unavailable',
                message: error instanceof Error ? error.message : String(error),
                details: {},
              },
            })
          }
          return
        }
        state.streams.set(streamId, { endpoint, args, sessionId, terminalId, dispose })
        return
      }
      case 'terminal/retain': {
        // A window hold: the browser keeps the tab open. Pharos holds no process,
        // so the acknowledgement is real client bookkeeping, not a PTY.
        deliver(streamId, { type: 'retained' })
        return
      }
      case 'session/observeProjections': {
        const sessionId = args?.request?.sessionId
        await observeProjections(streamId, sessionId)
        state.streams.set(streamId, { endpoint, args, sessionId })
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
    const stream = state.streams.get(streamId)
    state.streams.delete(streamId)
    state.workspaceWatches.delete(streamId)
    state.projectionObservers.delete(streamId)
    if (isRecord(stream) && typeof stream.dispose === 'function') {
      try {
        stream.dispose()
      } catch {
        // ignore shutdown races
      }
    }
  }

  // -------------------------------------------------------------------------
  // workspaceFiles/* handlers: real artifact paths only (no generic FS route)
  // -------------------------------------------------------------------------

  const FILE_ABSENT_CODES = new Set(['artifactNotFound', 'sectionUnsupported', 'sessionSurfaceNotFound', 'http_404'])

  const fileAbsent = (error) => FILE_ABSENT_CODES.has(error?.code)

  /** Session surface or an honest `sectionUnsupported` failure. */
  const requireSurface = async (sessionId) => {
    const surface = await surfaceFor(sessionId)
    if (surface === null) {
      throw hostError('sectionUnsupported', `session ${String(sessionId)} exposes no session-surface snapshot`, {
        sessionId,
      })
    }
    return surface
  }

  /** Resolve dsh's file path against the tree root and load artifact content. */
  const artifactContentFor = async (sessionId, surface, path) => {
    const absolute = resolveWorkspacePath(surface, path)
    const artifact = artifactForPath(surface, absolute)
    if (artifact === null) {
      throw hostError('workspace-file/not-found', `not a session artifact path: ${absolute}`, { path: absolute })
    }
    let content = null
    try {
      content = await api.content(sessionId, artifact.id, 'content')
    } catch (error) {
      if (!fileAbsent(error)) throw error
    }
    return { absolute, artifact, content }
  }

  /** `workspaceFiles/list` → dsh `WorkspaceDirectoryListing` from a real tree page. */
  const listWorkspaceFiles = async (args) => {
    const sessionId = args?.workspaceFileScopeId
    const surface = await requireSurface(sessionId)
    if (!hasData(surface, 'projectTree')) {
      throw hostError('sectionUnsupported', 'session surface has no projectTree data', { section: 'projectTree' })
    }
    const absolute = resolveWorkspacePath(surface, args?.path) || projectRoot(surface)
    let page = null
    try {
      page = await api.tree(sessionId, absolute)
    } catch (error) {
      if (error?.code === 'invalidRequest') {
        throw hostError('workspace-file/outside-workspace', error.message, { path: absolute })
      }
      if (error?.code === 'sectionUnsupported' || fileAbsent(error)) {
        throw hostError('workspace-file/not-found', `no directory listing for ${absolute}`, { path: absolute })
      }
      throw error
    }
    if (page === null) {
      throw hostError('workspace-file/not-found', `no directory listing for ${absolute}`, { path: absolute })
    }
    return fileListing(surface, absolute, page)
  }

  /** `workspaceFiles/stat` → real artifact stat (size only when bytes are served). */
  const statWorkspaceFile = async (args) => {
    const sessionId = args?.workspaceFileScopeId
    const surface = await requireSurface(sessionId)
    const { absolute, artifact, content } = await artifactContentFor(sessionId, surface, args?.path)
    const stat = fileStat(surface, absolute, artifact, content?.bytes?.byteLength)
    if (stat === null) throw hostError('workspace-file/not-found', `no artifact metadata for ${absolute}`, { path: absolute })
    return stat
  }

  /** `workspaceFiles/read` → real UTF-8 artifact page (no fake bytes for diff-only). */
  const readWorkspaceFile = async (args) => {
    const sessionId = args?.workspaceFileScopeId
    const surface = await requireSurface(sessionId)
    const { absolute, artifact, content } = await artifactContentFor(sessionId, surface, args?.path)
    const bytes = content?.bytes
    if (!(bytes instanceof Uint8Array)) {
      throw hostError('workspace-file/not-found', `artifact ${artifact.path} has no content bytes`, { path: absolute })
    }
    const text = decodeUtf8(bytes)
    if (text === null) {
      throw hostError('workspace-file/not-text', `artifact ${artifact.path} is not UTF-8 text`, { path: absolute })
    }
    const range = isRecord(args?.range) ? args.range : {}
    return fileText(surface, absolute, text, range.offset, range.limit)
  }

  /** `workspaceFiles/readBytes` → real artifact byte window (binary attachment). */
  const readWorkspaceFileBytes = async (args) => {
    const sessionId = args?.workspaceFileScopeId
    const surface = await requireSurface(sessionId)
    const { absolute, artifact, content } = await artifactContentFor(sessionId, surface, args?.path)
    const bytes = content?.bytes
    if (!(bytes instanceof Uint8Array)) {
      throw hostError('workspace-file/not-found', `artifact ${artifact.path} has no content bytes`, { path: absolute })
    }
    const options = isRecord(args?.options) ? args.options : {}
    const range = isRecord(options.range) ? options.range : {}
    const requestedOffset = Number.isFinite(range.offset) ? Math.max(0, Math.trunc(range.offset)) : 0
    const offset = Math.min(requestedOffset, bytes.byteLength)
    const requestedLength = Number.isFinite(range.length)
      ? Math.max(0, Math.trunc(range.length))
      : WORKSPACE_READ_MAX_BYTES
    const window = bytes.subarray(offset, offset + Math.min(requestedLength, WORKSPACE_READ_MAX_BYTES))
    const stat = fileStat(surface, absolute, artifact, bytes.byteLength)
    if (stat === null) throw hostError('workspace-file/not-found', `no artifact metadata for ${absolute}`, { path: absolute })
    return new BinaryResult(
      {
        ...stat,
        offset,
        // dsh's binary transport replaces this placeholder with the real bytes.
        data: null,
        eof: offset + window.byteLength >= bytes.byteLength,
      },
      window,
      ['data'],
    )
  }

  /** `terminal/shells`: only real shells the surface carries; `[]` otherwise. */
  const terminalShells = (surface) => {
    const terminal = sectionOf(surface, 'terminal')
    const shells = []
    const seen = new Set()
    for (const session of Array.isArray(terminal?.sessions) ? terminal.sessions : []) {
      const shellPath = typeof session?.shell === 'string' ? session.shell : ''
      if (shellPath === '' || seen.has(shellPath)) continue
      seen.add(shellPath)
      const name = shellPath.slice(shellPath.lastIndexOf('/') + 1)
      shells.push({ path: shellPath, args: [], name })
    }
    return shells
  }

  /** `terminal/create`: read-only attachment to the newest unclaimed retained stream. */
  const createTerminal = async (sessionId, request) => {
    const requestId = typeof request?.id === 'string' ? request.id : ''
    let claims = state.terminalClaims.get(sessionId)
    if (claims === undefined) {
      claims = { byRequest: new Map(), claimed: new Set() }
      state.terminalClaims.set(sessionId, claims)
    }
    if (requestId !== '' && claims.byRequest.has(requestId)) return claims.byRequest.get(requestId)
    const surface = await surfaceFor(sessionId)
    const candidates = terminalRetainedStreams(surface)
      .filter((stream) => !claims.claimed.has(stream.info.id) && !state.terminalClosed.has(stream.info.id))
      .sort((left, right) => right.freshness - left.freshness)
    const chosen = candidates[0]
    if (chosen === undefined) {
      // Pharos has no PTY control channel; a session without retained surface
      // terminal/command output has no honest terminal to offer.
      throw hostError('terminal/unavailable', 'Pharos has no retained terminal/command stream for this session', {
        sessionId,
      })
    }
    const info = titledInfo(chosen.info)
    claims.claimed.add(info.id)
    if (requestId !== '') claims.byRequest.set(requestId, info)
    log('terminal/create attached read-only', info.id, 'for', sessionId)
    return info
  }

  /** Unary Host RPC dispatch. Returns the `result` object, a `BinaryResult`, or NO_VALUE. */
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
        if (typeof api.createSession !== 'function') {
          throw hostError('gateway/unsupported', 'Session creation is not supported by this host')
        }
        const summary = await api.createSession({
          workspacePath: typeof args?.cwd === 'string' ? args.cwd : undefined,
        })
        if (summary !== null && typeof summary?.sessionId === 'string') {
          state.sessions = [...state.sessions.filter((entry) => entry.sessionId !== summary.sessionId), summary]
        }
        return { sessionId: summary?.sessionId ?? '' }
      }
      case 'session/prompt': {
        const request = args?.request
        const sessionId = request?.sessionId
        if (state.invalidHistory.has(sessionId)) throw hostError('gateway/history-changed', 'Session history changed; reload the session')
        if (typeof sessionId !== 'string' || sessionId === '') {
          throw hostError('gateway/invalid-prompt', 'Prompt requires a session identity')
        }
        const content = request?.content
        if (!Array.isArray(content) || content.some((part) => !isRecord(part) || part.type !== 'text' || typeof part.text !== 'string')) {
          throw hostError('gateway/unsupported-content', 'This prompt content is not supported')
        }
        if (!['queue', 'steer'].includes(request.mode)) {
          throw hostError('gateway/invalid-prompt', 'Prompt requires Queue or Steer mode')
        }
        const text = content
          .map((part) => part.text)
          .join('\n')
        const correlate = options.sessionScopedEvents === true && typeof request.requestId === 'string' && request.requestId !== ''
        if (correlate && state.promptPending.has(sessionId)) throw hostError('gateway/prompt-pending', 'A session prompt is already pending')
        let cancelObservation
        const pending = correlate ? { requestId: request.requestId, cancelled: new Promise(resolve => { cancelObservation = resolve }), cancel: () => cancelObservation(null) } : null
        if (pending) state.promptPending.set(sessionId, pending)
        let turn
        try {
          // Do not put a deadline on the provider turn. Only receipt observations are bounded.
          turn = await api.sendMessage(sessionId, text, { requestId: request.requestId, mode: request.mode })
          if (pending && !state.disposed && state.promptPending.get(sessionId) === pending && turn?.sessionId === sessionId && typeof turn?.turnId === 'string' && turn.turnId !== '' && ['completed', 'failed', 'cancelled'].includes(turn?.status)) {
            pending.turnId = turn.turnId
            rememberPromptTurn(sessionId, turn.turnId, request.requestId)
          }
        } finally {
          if (pending && state.promptPending.get(sessionId) === pending) state.promptPending.delete(sessionId)
        }
        if (state.disposed) throw hostError('gateway/disposed', 'Session frame closed')
        if (options.refreshTurnOnReceipt === true && turn?.sessionId === sessionId && typeof turn?.turnId === 'string' && !['unknown', 'in_progress'].includes(turn?.status)) {
          await handleClientEvent({ eventType: 'turnCompleted', turn })
        }
        return { accepted: true }
      }
      case 'session/cancel':
        return await api.stopSession(args?.sessionId)
      case 'workspaceFiles/list':
        return listWorkspaceFiles(args)
      case 'workspaceFiles/stat':
        return statWorkspaceFile(args)
      case 'workspaceFiles/read':
        return readWorkspaceFile(args)
      case 'workspaceFiles/readBytes':
        return readWorkspaceFileBytes(args)
      case 'terminal/environment': {
        const sessionId = args?.agentId
        const surface = await surfaceFor(sessionId)
        const environment = terminalEnvironment(surface)
        if (environment.cwd === '') environment.cwd = sessionFor(sessionId)?.workspacePath ?? ''
        return environment
      }
      case 'terminal/shells':
        return terminalShells(await surfaceFor(args?.agentId))
      case 'terminal/list': {
        const infos = terminalInfos(await surfaceFor(args?.sessionId)).map(titledInfo)
        return infos
      }
      case 'terminal/create':
        return createTerminal(args?.agentId, isRecord(args?.request) ? args.request : {})
      case 'terminal/rename': {
        const id = args?.id
        const title = typeof args?.title === 'string' ? args.title.trim() : ''
        if (typeof id === 'string' && id !== '' && title !== '') state.terminalTitles.set(id, title)
        // No PTY to rename: the Host acknowledges the UI-local title only; the
        // real retained stream keeps its captured title on the next refetch.
        return NO_VALUE
      }
      case 'terminal/close': {
        const sessionId = args?.agentId
        const id = args?.id
        if (options.retainedTerminalOnly === true && typeof id === 'string') {
          const claims = state.terminalClaims.get(sessionId)
          claims?.claimed.delete(id)
          if (claims) for (const [requestId, info] of claims.byRequest) if (info.id === id) claims.byRequest.delete(requestId)
          return NO_VALUE
        }
        if (typeof id === 'string') {
          state.terminalClosed.add(id)
          const claims = state.terminalClaims.get(sessionId)
          if (claims !== undefined) {
            const info = claims.byRequest.get(id)
            if (info !== undefined) {
              claims.byRequest.delete(id)
              claims.claimed.delete(info.id)
            }
          }
        }
        return NO_VALUE
      }
      case 'session/projections': {
        const sessionId = args?.request?.sessionId
        const session = sessionFor(sessionId)
        if (session === undefined) {
          throw hostError('session/not-found', `unknown session ${String(sessionId)}`, { sessionId })
        }
        await withTimeout(surfaceFor(sessionId), 1500)
        const projection = await projectionsFor(sessionId)
        if (projection === null) return null
        return { kind: 'sequenced', asOfSeq: projection.asOfSeq, values: projection.values }
      }
      default:
        if (!state.unhandled.has(method)) {
          state.unhandled.add(method)
          log('unhandled unary', method, argsSummary(args))
        }
        // Capability honesty: unknown unary methods answer the wire's undefined
        // (ok without `value`), not a fabricated unsupported error.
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
    if (type === 'sessionResyncRequired' && options.sessionScopedEvents === true) {
      const sessionId = event?.sessionId
      if (typeof sessionId !== 'string') return
      await ensureLoaded()
      const session = sessionFor(sessionId)
      if (!session) throw new Error('Session unavailable during recovery')
      if (await refreshHistoryChecked(sessionId) === staleHistoryRead) return staleHistoryRead
      const active = [...state.streams.values()].some(stream => stream.endpoint === 'session/follow' && stream.sessionId === sessionId)
      if (active) {
        if (typeof options.resyncSession !== 'function') throw new Error('Session recovery is unsupported')
        await options.resyncSession(sessionId)
      }
      return
    }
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
    if (state.invalidHistory.has(sessionId)) throw hostError('gateway/history-changed', 'Session history changed; reload the session')
    const pending = state.promptPending.get(sessionId)
    if (pending) await observePromptReceipt(sessionId, pending)
    const follow = [...state.streams.entries()].filter(
      ([, stream]) => stream.endpoint === 'session/follow' && stream.sessionId === sessionId,
    )
    const turns = await refreshHistoryChecked(sessionId)
    if (turns === staleHistoryRead) return staleHistoryRead
    // The stock footer reads the Session control projection, not journal rows.
    // Send whole-log values at the same journal watermark used by follow.
    const session = sessionFor(sessionId)
    if (session) {
      const snapshot = followSnapshot({ session, turns, progress: progressFor(sessionId), config: configFor(sessionId) })
      const changes = ['sessionStats', 'turnOutline', 'tokenUsage', 'contextPressure'].map(key => ({ key, val: snapshot.projections.values[key] }))
      for (const [controlId, control] of state.streams) if (control.endpoint === 'session/control') {
        deliver(controlId, { type: 'projection', sessionId, seq: snapshot.cursor, changes })
      }
    }
    // A snapshot can contain an in-progress prefix. Appending the whole final
    // turn repeats its user event; replace the stock controller's journal.
    const completedTurn = turns.find(turn => turn.turnId === event.turn?.turnId)
    if (completedTurn && ['completed', 'failed', 'cancelled'].includes(completedTurn.status) && follow.some(([, stream]) => stream.openTurns?.has(completedTurn.turnId))) {
      if (typeof options.resyncSession !== 'function') throw new Error('Session recovery is unsupported')
      let resync = state.sessionResyncs.get(sessionId)
      if (!resync) {
        resync = Promise.resolve().then(() => options.resyncSession(sessionId))
        state.sessionResyncs.set(sessionId, resync)
      }
      try { await resync } finally { if (state.sessionResyncs.get(sessionId) === resync) state.sessionResyncs.delete(sessionId) }
      return
    }
    for (const [streamId, stream] of follow) {
      const known = state.streamedTurns.has(`${streamId}:${event.turn?.turnId}`)
      const turn = turns.find((entry) => entry.turnId === event.turn?.turnId)
      if (turn === undefined) continue
      const rpcId = state.promptTurns.get(JSON.stringify([sessionId, turn.turnId])) ?? null
      const suffix = appendedTurnEntries(stream.cursor + 1, turn, rpcId)
      // A echoed turn is only appended once; the guard also avoids duplicate
      // records when the snapshot already carried this turn's prefix.
      if (known) continue
      state.streamedTurns.add(`${streamId}:${event.turn?.turnId}`)
      for (const entry of suffix.entries) deliver(streamId, entry)
      stream.cursor = suffix.cursor
    }
  }

  /**
   * Give the vendored dsh module system a usable one-resource boot URL.
   *
   * dsh's bundle loader derives lazily-loaded package chunks (`require.async`)
   * from `__DSH_BOOT__` entry URLs and requires that URL to be the Host's
   * one-resource combo form (`…/??<id>/client.js&rev=<rev>`). Pharos's vendor
   * script emits plain per-package URLs, which the non-lazy boot path accepts but
   * `chunkUrl` rejects ("bundle URL … has no revision"). The stock terminal and
   * document-preview bodies are lazy chunks, so Phase 3c must fix the row URL —
   * and supply the transport seam that maps the combo form (and the per-package
   * chunk URL it derives) back onto this checkout's byte-vendored files.
   *
   * This only rewrites boot metadata in memory; no vendored asset is touched.
   */
  const patchDshBundleTransport = () => {
    const g = globalThis
    const graph = g.__DSH_BOOT__
    if (isRecord(graph) && Array.isArray(graph.entries)) {
      for (const row of graph.entries) {
        if (!isRecord(row) || typeof row.id !== 'string' || typeof row.url !== 'string') continue
        if (row.url.includes('/??')) continue
        row.url = `vendor/dsh/plugins/??${row.id}/client.js&rev=${encodeURIComponent(String(row.rev ?? ''))}`
      }
    }
    const transport = isRecord(g.__DSH_TRANSPORT__) ? g.__DSH_TRANSPORT__ : {}
    if (typeof transport.loadBundle === 'function') return
    transport.loadBundle = (url) =>
      new Promise((resolve, reject) => {
        const element = document.createElement('script')
        element.async = true
        element.src = rewriteVendoredBundleUrl(url)
        element.addEventListener(
          'load',
          () => {
            element.remove()
            resolve()
          },
          { once: true },
        )
        element.addEventListener(
          'error',
          () => {
            element.remove()
            reject(new Error(`client-modules: bundle script ${element.src} failed to load`))
          },
          { once: true },
        )
        document.head.append(element)
      })
    g.__DSH_TRANSPORT__ = transport
    log('dsh bundle transport patched (lazy chunks resolve to the vendored tree)')
  }

  const install = () => {
    patchDshBundleTransport()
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
      const pathname = hostPath(url.pathname)
      if (pathname === EVENTS_RESULT_PATH) {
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
      // Only the dsh Host Remote wire is ours: unary calls are exactly two
      // path segments (`/api/<namespace>/<method>`). Everything else is the
      // real Pharos API (`/api/v1/...`) or a static asset and must reach the
      // real network stack untouched — the Pharos data client itself runs
      // through this same patched fetch.
      const remote = isHostRemotePath(pathname)
        ? /\/api\/([^/]+)\/([^/]+)$/.exec(pathname)
        : null
      if (remote === null) return RealFetch ? RealFetch(input, init) : new Response('', { status: 404 })
      let envelope = {}
      try {
        envelope = JSON.parse(String(init?.body ?? '{}'))
      } catch {
        envelope = {}
      }
      const rpcId = typeof envelope.rpcId === 'string' ? envelope.rpcId : ''
      const method = `${remote[1]}/${remote[2]}`
      try {
        const result = await handleUnary(method, envelope.payload?.args ?? {})
        if (result instanceof BinaryResult) return binaryEnvelopeResponse(rpcId, result)
        const value = result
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
        if (options.sessionScopedEvents === true) {
          scopedEventChain = scopedEventChain.then(async () => {
            const result = await handleClientEvent(event)
            if (result === staleHistoryRead) return
            if (event?.eventType === 'sessionResyncRequired' || event?.eventType === 'turnCompleted') options.onSessionRecovery?.(event.sessionId ?? event.turn?.sessionId, true)
          }).catch((error) => {
            if (event?.eventType === 'sessionResyncRequired' || event?.eventType === 'turnCompleted') options.onSessionRecovery?.(event.sessionId ?? event.turn?.sessionId, false)
            log('session event recovery failed', error instanceof Error ? error.message : error)
          })
        } else {
          void handleClientEvent(event)
        }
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
          pathname = hostPath(new URL(href, globalThis.location?.href ?? 'http://pharos.local/').pathname)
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
          return
        }
        if (frame.type === 'item' && typeof frame.streamId === 'string') {
          const stream = state.streams.get(frame.streamId)
          if (isRecord(stream) && stream.endpoint === 'terminal/attach') {
            // Pharos has no PTY control: every write/resize command is refused
            // explicitly (the read-only attachment stays intact).
            const command = isRecord(frame.value) ? frame.value : {}
            const sequence = Number.isFinite(command.sequence) ? command.sequence : 0
            this.deliver({
              type: 'item',
              streamId: frame.streamId,
              value: { type: 'ack', sequence, refusal: 'read-only' },
            })
          }
          return
        }
        // `end` closes only the caller's uplink; the downlink stays open.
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
    /** Real Phase-2 session surface (cached lazily; `null` = honest absence). */
    surfaceFor,
    /** Force a refetch of one session's surface. */
    refreshSurface,
    /** Subscribe to surface updates: `(sessionId, surface|null)`. */
    onSurface,
    /** R2.5 ordered right-panel tab plan for one session (loads its surface). */
    rightPanelPlan,
    /** Visible section names for one session's surface (pure, for DOM evidence). */
    visibleSectionsFor: async (sessionId) => visibleSections(await surfaceFor(sessionId)),
    /** Refresh loaded state (used by replay screenshots after fixtures change). */
    async reload() {
      state.loaded = null
      state.turns.clear()
      await ensureLoaded()
    },
    /**
     * Open one logical mux stream against this gateway without a browser socket
     * (node tests and evidence scripts). Returns the frames delivered so far; a
     * `{keep:true}` socket stays registered so later surface updates append.
     */
    openStreamForTest: async (streamId, endpoint, args, options = {}) => {
      const frames = []
      const fakeSocket = {
        readyState: 1,
        eventsStreamId: null,
        deliver(frame) {
          frames.push(frame)
        },
      }
      state.sockets.add(fakeSocket)
      try {
        await openStream(fakeSocket, streamId, endpoint, args ?? {})
      } finally {
        if (options.keep !== true) state.sockets.delete(fakeSocket)
      }
      return frames
    },
    /** Remove the sockets kept by `openStreamForTest({keep:true})`. */
    disposeTestSockets: () => {
      state.sockets.clear()
    },
    /** Deliver one mux uplink item (terminal write/resize) and return its answer frames. */
    sendUplinkForTest: (streamId, value) => {
      const frames = []
      const stream = state.streams.get(streamId)
      if (isRecord(stream) && stream.endpoint === 'terminal/attach') {
        const sequence = Number.isFinite(value?.sequence) ? value.sequence : 0
        frames.push({ type: 'ack', sequence, refusal: 'read-only' })
      }
      return frames
    },
    /** Unary result value, unwrapping dsh's binary attachment for node tests. */
    handleUnaryForTest: async (method, args) => {
      const result = await handleUnary(method, args)
      return result instanceof BinaryResult ? result.value : result
    },
    /** Full unary result: `{value, bytes?, path?}` for `workspaceFiles/readBytes`. */
    handleUnaryBinaryForTest: async (method, args) => {
      const result = await handleUnary(method, args)
      if (result instanceof BinaryResult) return { value: result.value, bytes: result.bytes, path: result.path }
      return { value: result }
    },
    handleEventResultForTest: handleEventResult,
    dispose() {
      state.disposed = true
      for (const pending of state.promptPending.values()) pending.cancel()
      state.promptPending.clear()
      state.promptTurns.clear()
      for (const disposer of state.disposers ?? []) {
        try {
          disposer()
        } catch {
          // ignore shutdown races
        }
      }
      for (const disposer of state.surfaceStreams.values()) {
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
