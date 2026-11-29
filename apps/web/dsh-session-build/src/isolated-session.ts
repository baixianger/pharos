import './pharos-override.css'
import './isolated-session.css'
import { createHostGateway } from './pharos-host/dsh-gateway.js'
import chrome from './pharos-host/host-chrome.json'
import { installPharosRightPanel } from './pharos-host/pharos-right-panel.js'
import { applyBootTheme, currentThemePreference, installBootGlobals } from './pharos-boot-config'

// DSH persists pane state by naked session ID. Keep its settings and tabs inside
// this frame lifetime so equal IDs in different owner scopes cannot share state.
function ephemeralStorage(): Storage {
  const data = new Map<string, string>()
  return {
    get length() { return data.size },
    clear: () => data.clear(),
    getItem: key => data.get(String(key)) ?? null,
    key: index => [...data.keys()][index] ?? null,
    removeItem: key => { data.delete(String(key)) },
    setItem: (key, value) => { data.set(String(key), String(value)) },
  }
}
Object.defineProperty(window, 'localStorage', { value: ephemeralStorage(), configurable: false })
Object.defineProperty(window, 'sessionStorage', { value: ephemeralStorage(), configurable: false })

// This entry is loaded in a dedicated frame. No owner token or endpoint enters it.
window.addEventListener('message', function initialize(event) {
  const nonce = new URLSearchParams(window.location.hash.slice(1)).get('nonce')
  if (event.source !== window.parent || event.origin !== window.location.origin || event.data?.type !== 'pharos-session-init' || !nonce || event.data.nonce !== nonce || typeof event.data.sessionId !== 'string' || !event.data.sessionId || event.ports.length !== 1) return
  window.removeEventListener('message', initialize)
  event.ports[0].postMessage({ type: 'ready', nonce })
  void boot(event.data.sessionId, event.ports[0]).catch(() => event.ports[0].postMessage({ type: 'boot-error' }))
})

async function boot(sessionId: string, port: MessagePort) {
  const pending = new Map<number, { resolve: (value: unknown) => void; reject: (reason: Error) => void }>()
  const streams = new Map<number, { onFrame: (value: unknown) => void; onError?: (error: Error) => void; onClose?: () => void }>()
  let next = 0
  let openTerminal = () => {}
  port.onmessage = event => {
    const message = event.data
    if (message?.type === 'open-terminal' && message.sessionId === sessionId) { openTerminal(); return }
    if (typeof message?.id === 'number' && message.type?.startsWith('stream-')) {
      const stream = streams.get(message.id)
      if (!stream) return
      if (message.type === 'stream-frame') stream.onFrame(message.value)
      if (message.type === 'stream-error') stream.onError?.(new Error('Stream connection failed'))
      if (message.type === 'stream-end') { streams.delete(message.id); stream.onClose?.() }
      return
    }
    if (message?.type !== 'result' || typeof message.id !== 'number') return
    const request = pending.get(message.id)
    if (!request) return
    pending.delete(message.id)
    if (message.error) request.reject(Object.assign(new Error(message.error.message), { code: message.error.code }))
    else request.resolve(message.value)
  }
  const call = (method: string, ...args: unknown[]) => new Promise((resolve, reject) => { const id = ++next; pending.set(id, { resolve, reject }); port.postMessage({ type: 'call', id, method, args }) })
  const openStream = (kind: 'surface' | 'terminal' | 'session-events', id: unknown, value: unknown, handlers: { onFrame: (value: unknown) => void; onError?: (error: Error) => void; onClose?: () => void }) => {
    if (id !== sessionId) { handlers.onError?.(new Error('Session scope mismatch')); return () => {} }
    const streamId = ++next
    streams.set(streamId, handlers)
    port.postMessage({ type: 'stream-open', id: streamId, kind, sessionId, ...(kind === 'surface' ? { revision: value } : { streamId: value }) })
    return () => { streams.delete(streamId); port.postMessage({ type: 'stream-close', id: streamId }) }
  }
  const api = {
    mode: 'owner-frame',
    ...Object.fromEntries(['listSessions', 'history', 'progress', 'config', 'interactions', 'surface', 'tree', 'content', 'image', 'commandOutput', 'sendMessage', 'requestReceipt', 'stopSession', 'recoverInterrupt', 'resolveApproval', 'resolveQuestion'].map(method => [method, (...args: unknown[]) => call(method, ...args)])),
    openEvents: (handlers: { onEvent: (event: unknown) => void; onError?: (error: Error) => void; onClose?: () => void }) => {
      let stopped = false
      let timer: ReturnType<typeof setTimeout> | undefined
      let close = () => {}
      const connect = () => {
        if (stopped) return
        close = openStream('session-events', sessionId, null, {
          onFrame: (value) => {
            const event = value as { eventType?: string; sessionId?: string; session?: { sessionId?: string }; turn?: { sessionId?: string } }
            const eventSession = event?.sessionId ?? event?.session?.sessionId ?? event?.turn?.sessionId
            if (eventSession === sessionId && ['sessionResyncRequired', 'turnCompleted', 'sessionUpdated'].includes(event.eventType ?? '')) handlers.onEvent(event)
          },
          onError: error => handlers.onError?.(error),
          onClose: () => { handlers.onClose?.(); if (!stopped) timer = setTimeout(connect, 1000) },
        })
      }
      connect()
      return () => { stopped = true; if (timer) clearTimeout(timer); close() }
    },
    openSurfaceStream: (id: unknown, revision: unknown, handlers: Parameters<typeof openStream>[3]) => openStream('surface', id, revision, handlers),
    openTerminalStream: (id: unknown, stream: unknown, handlers: Parameters<typeof openStream>[3]) => openStream('terminal', id, stream, handlers),
  }
  const g = globalThis as Record<string, unknown>
  g.process ??= { env: {}, argv: [], execArgv: [], pid: 0, platform: 'browser', versions: { node: '0.0.0' } }
  installBootGlobals(); applyBootTheme(currentThemePreference())
  let resyncSession: (id: string) => Promise<void> = async () => { throw new Error('Session workspace is not ready') }
  const gateway = createHostGateway({ api, chrome, strictHistory: true, fencedInteractions: true, retainedTerminalOnly: true, refreshTurnOnReceipt: true, sessionScopedEvents: true, hostRemotePrefix: new URL('.', window.location.href).pathname.replace(/\/$/, ''), resyncSession: (id: string) => resyncSession(id), onSessionRecovery: (id: string, ok: boolean) => port.postMessage({ type: 'recovery-status', sessionId: id, ok }) })
  gateway.install(); g.__pharosHostGateway = gateway
  const mount = document.getElementById('dsh-panes')
  if (!mount) throw new Error('Session mount missing')
  const { AppWebEntry } = await import('@deepseek-ai/dsh-client-web')
  const app = new AppWebEntry(mount, { resolveAsset: (reference: string) => reference.startsWith('plugins/') ? `vendor/dsh/${reference}` : reference })
  g.__pharosDshApp = app
  await app.run((error: unknown) => { throw error })
  installPharosRightPanel(app)
  const ctx = app.ctx as unknown as { get?: (name: string) => unknown; uiWorkspace?: { openSession?: (id: string) => void } }
  const sessions = ctx.get?.('sessions') as { refresh?: () => Promise<void>; list?: { getSnapshot: () => { ids: string[] } }; manager?: { sessions?: Map<string, { resync?: () => Promise<void>; getSnapshot?: () => { openState?: string } }> } } | undefined
  if (!sessions?.refresh || !sessions.list) throw new Error('Session catalog unavailable')
  resyncSession = async (id) => {
    if (id !== sessionId) throw new Error('Session scope mismatch')
    const instance = sessions.manager?.sessions?.get(id)
    if (!instance?.resync) throw new Error('Session recovery is unavailable')
    await instance.resync()
    if (instance.getSnapshot?.().openState !== 'open') throw new Error('Session recovery failed')
  }
  await sessions.refresh()
  await new Promise<void>(resolve => queueMicrotask(resolve))
  if (!sessions.list.getSnapshot().ids.includes(sessionId)) throw new Error('Session not present in catalog')
  const workspace = (ctx.get?.('uiWorkspace') ?? ctx.uiWorkspace) as { openSession?: (id: string) => void } | undefined
  if (!workspace?.openSession) throw new Error('Session workspace unavailable')
  workspace.openSession(sessionId)
  openTerminal = () => {
    const sidebar = ctx.get?.('sidebarRight') as { openTab?: (kind: string) => void; tabsIn?: (id: string) => Array<{ kind?: string }> } | undefined
    const existing = sidebar?.tabsIn?.(sessionId).some(tab => tab.kind === 'terminal')
    if (!existing) { sidebar?.openTab?.('terminal'); return }
    // The pinned stock controller owns reconnection and resets the terminal
    // screen before attaching a fresh, read-only stream.
    const terminals = ctx.get?.('webTerminals') as { views?: Map<string, Map<string, { connect?: () => void }>> } | undefined
    const views = terminals?.views?.get(sessionId)
    if (!views?.size) throw new Error('Terminal output is not mounted')
    for (const view of views.values()) view.connect?.()
  }
  mount.dataset.bootReady = ''
}
