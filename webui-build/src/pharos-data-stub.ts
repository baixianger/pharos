/**
 * Phase 3a data stand-in.
 *
 * The Sessions-tab center pane is the REAL dsh React client (byte-vendored
 * dsh-client-ui-* bundles + the published dsh-client-web shell), but Pharos has
 * not wired the dsh Host Remote wire yet (that is Phase 3b). To render the
 * genuinely empty / new-session chrome for the scaffold, this module stands in
 * for the Host transport only:
 *
 *  - `fetch` intercepts `POST /api/<namespace>/<method>` and answers with the
 *    same `{type:"server-response", rpcId, result:{ok,value}}` envelope dsh's
 *    connection carrier expects, using the captured empty-home fixtures in
 *    `pharos-fixtures.json`;
 *  - `WebSocket` replaces `/api/remote.mux` and answers the generation-ready
 *    frame plus the empty baseline for the streams the center pane opens.
 *
 * It ships inside app.js, never makes a network request, and is deleted when
 * Phase 3b replaces it with the real Host RPC implementation. It does not fake
 * provider content: sessions/workspace lists are empty and every unhandled
 * method is logged and answered with `null`, so a surface a provider does not
 * supply stays hidden by the client's own capability handling.
 */
import rawFixtures from './pharos-fixtures.json'

type Json = unknown
type Listener = (event: unknown) => void

const fixtures = rawFixtures as Record<string, Json>
const unhandled = new Set<string>()
/** Marks a Remote result that carries no `value` member (the wire's `undefined`). */
const NO_VALUE = Symbol('pharos-no-value')

function argsSummary(args: unknown): string {
  try {
    const text = JSON.stringify(args)
    return text !== undefined && text.length > 240 ? `${text.slice(0, 240)}…` : (text ?? 'undefined')
  } catch {
    return '[unserializable]'
  }
}

function themePreference(): 'light' | 'dark' | 'system' {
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

/** Clone a fixture so client stores can mutate their copies freely. */
function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T
}

/**
 * `settings/describe` carries the theme preference; point it at the requested
 * palette so light and true-dark screenshots use the same UI code path as dsh.
 */
function settingsDescribe(): Json {
  const value = clone(fixtures['settings/describe']) as {
    namespaces?: { ns?: string; value?: Record<string, unknown> }[]
  }
  const preference = themePreference()
  for (const namespace of value.namespaces ?? []) {
    if (namespace.ns !== 'ui-theme') continue
    namespace.value = { ...(namespace.value ?? {}), preference }
  }
  return value
}

/**
 * Empty-home value for a unary Remote method. Unknown methods answer with the
 * wire's `undefined` (an ok result with no `value` member) rather than `null`:
 * dsh's Typert clients type optional results as `T | undefined`, so `null`
 * would be a shape error (e.g. `workspace/initializeDefault` would show a
 * spurious "Unable to create default workspace" toast).
 */
function unaryValue(method: string, args: unknown): Json | typeof NO_VALUE {
  if (method === 'settings/describe') return settingsDescribe()
  if (Object.prototype.hasOwnProperty.call(fixtures, method)) return clone(fixtures[method])
  if (!unhandled.has(method)) {
    unhandled.add(method)
    console.info(`[pharos:3a-stub] unhandled Remote method ${method} args=${argsSummary(args)} (answered with undefined)`)
  }
  return NO_VALUE
}

function jsonResponse(value: Json): Response {
  return new Response(JSON.stringify(value), {
    status: 200,
    headers: { 'content-type': 'application/json' },
  })
}

/** Empty-home baseline for a stream endpoint; undefined keeps the stream silent. */
function streamBaseline(endpoint: string): Json | undefined {
  switch (endpoint) {
    case '$events':
      // Generation-ready frame: the client does not start baseline reads before it.
      return { type: 'ready', clientId: 'pharos-3a-scaffold', host: { home: '/' } }
    case 'remoteAccess/follow':
      return { type: 'baseline', owner: true }
    case 'workspace/follow':
      return { type: 'baseline', value: { items: [], archivedSessionIds: [], pinnedSessionIds: [] } }
    case 'session/control':
      return { type: 'baseline', value: { projections: {} } }
    case 'session/follow':
      return { type: 'baseline', value: { chunks: [], event: undefined } }
    default:
      return undefined
  }
}

class PharosStreamSocket {
  static readonly CONNECTING = 0
  static readonly OPEN = 1
  static readonly CLOSING = 2
  static readonly CLOSED = 3
  readonly url: string
  readonly protocol = ''
  readonly extensions = ''
  readonly binaryType = 'blob'
  readyState = PharosStreamSocket.CONNECTING
  bufferedAmount = 0
  onopen: Listener | null = null
  onmessage: Listener | null = null
  onclose: Listener | null = null
  onerror: Listener | null = null
  private readonly listeners = new Map<string, Set<Listener>>()

  constructor(url: string | URL) {
    this.url = String(url)
    queueMicrotask(() => {
      if (this.readyState !== PharosStreamSocket.CONNECTING) return
      this.readyState = PharosStreamSocket.OPEN
      this.emit('open', { type: 'open' })
    })
  }

  addEventListener(type: string, listener: Listener): void {
    const set = this.listeners.get(type) ?? new Set<Listener>()
    set.add(listener)
    this.listeners.set(type, set)
  }

  removeEventListener(type: string, listener: Listener): void {
    this.listeners.get(type)?.delete(listener)
  }

  send(data: string): void {
    let frame: { type?: string; streamId?: string; endpoint?: string; payload?: { args?: unknown } }
    try {
      frame = JSON.parse(String(data)) as typeof frame
    } catch {
      return
    }
    if (frame.type !== 'open' || frame.streamId === undefined || frame.endpoint === undefined) return
    const baseline = streamBaseline(frame.endpoint)
    if (baseline === undefined) {
      console.info(`[pharos:3a-stub] silent stream ${frame.endpoint} args=${argsSummary(frame.payload?.args)}`)
      return
    }
    queueMicrotask(() => this.deliver({ type: 'item', streamId: frame.streamId, value: baseline }))
  }

  close(code = 1000, reason = ''): void {
    if (this.readyState >= PharosStreamSocket.CLOSING) return
    this.readyState = PharosStreamSocket.CLOSED
    this.emit('close', { type: 'close', code, reason, wasClean: true })
  }

  private deliver(frame: Json): void {
    if (this.readyState !== PharosStreamSocket.OPEN) return
    this.emit('message', { type: 'message', data: JSON.stringify(frame) })
  }

  private emit(type: string, event: unknown): void {
    const handler = this[`on${type}` as 'onopen' | 'onmessage' | 'onclose' | 'onerror']
    if (handler !== null) handler(event)
    for (const listener of this.listeners.get(type) ?? []) listener(event)
  }
}

/** Install the Phase 3a transport stand-in. Call before AppWebEntry.run(). */
export function installScaffoldDataStub(): void {
  const realFetch = globalThis.fetch?.bind(globalThis)
  globalThis.fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const href = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url
    let url: URL
    try {
      url = new URL(href, globalThis.location?.href ?? 'http://pharos.local/')
    } catch {
      return realFetch ? realFetch(input, init) : jsonResponse(null)
    }
    // Pharos's own legacy HTTP/WS API keeps its real behaviour (it is wired to
    // the Pharos host later); only the dsh Remote namespaces are stood in for.
    if (url.pathname.startsWith('/api/v1/')) {
      if (realFetch) return realFetch(input, init)
      return new Response('', { status: 404 })
    }
    const remote = /\/api\/([^/]+)\/([^/]+)$/.exec(url.pathname)
    if (remote === null) {
      // Non-Remote Host routes (attachments/changes/upload) are Phase 3b+.
      if (!unhandled.has(url.pathname)) {
        unhandled.add(url.pathname)
        console.info(`[pharos:3a-stub] unhandled Host route ${url.pathname}`)
      }
      return new Response('pharos 3a: Host route not wired yet', { status: 404 })
    }
    let envelope: { rpcId?: string; payload?: { args?: unknown } } = {}
    try {
      envelope = JSON.parse(String(init?.body ?? '{}')) as typeof envelope
    } catch {
      // Malformed body: answer with a failed envelope below.
    }
    const rpcId = typeof envelope.rpcId === 'string' ? envelope.rpcId : ''
    const method = `${remote[1]}/${remote[2]}`
    const value = unaryValue(method, envelope.payload?.args)
    return jsonResponse({
      type: 'server-response',
      rpcId,
      result: value === NO_VALUE ? { ok: true } : { ok: true, value },
    })
  }
  ;(globalThis as { WebSocket?: unknown }).WebSocket = PharosStreamSocket as unknown as typeof WebSocket
}
