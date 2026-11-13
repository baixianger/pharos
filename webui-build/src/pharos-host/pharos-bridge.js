/**
 * Pharos sidebar → dsh Session navigation bridge (data layer only).
 *
 * The left sidebar stays Pharos-native (Phase 3a decision), so the dsh client
 * ships without `dsh-client-ui-sidebar`, the package that normally asks the
 * workspace controller to open a Session on boot/selection. This module is that
 * missing call site: it mirrors the legacy Pharos workspace state (already
 * published by `webui/workspace.js` through `window.pharosWorkspace.update`) and
 * calls the stock dsh `ctx.uiWorkspace.openSession(sessionId)` when the Pharos
 * selection changes. No rendering code and no data conversion lives here.
 */

/** Latest Pharos workspace state published by the legacy sidebar. */
let legacyState = null
let installed = false

function sessionFromLegacyState() {
  if (legacyState === null) return null
  if (legacyState.tab !== 'sessions') return null
  const selection = legacyState.selection
  return typeof selection === 'string' && selection !== '' ? selection : null
}

/** Capture every legacy state publication without changing its behavior. */
export function watchPharosWorkspaceState() {
  if (installed) return
  installed = true
  const workspace = globalThis.pharosWorkspace
  if (workspace === undefined || workspace === null) return
  const original = workspace.update
  if (typeof original !== 'function') return
  globalThis.pharosWorkspace = Object.freeze({
    ...workspace,
    update(state) {
      legacyState = state ?? null
      return original(state)
    },
  })
}

function dshService(ctx, name) {
  if (ctx === undefined || ctx === null) return undefined
  if (typeof ctx.get === 'function') return ctx.get(name)
  return ctx[name]
}

/**
 * Attach the bridge once the dsh client is running.
 * @param app - the booted `AppWebEntry` (its `ctx` is the Cordis root).
 * @param gateway - the installed Pharos Host gateway (real session list).
 * @returns an idempotent disposer.
 */
export function attachPharosSessionBridge(app, gateway) {
  watchPharosWorkspaceState()
  let opening = null
  let lastOpened = null
  let disposed = false

  const open = (sessionId) => {
    if (disposed || sessionId === null || sessionId === lastOpened) return
    const workspace = dshService(app?.ctx, 'uiWorkspace')
    if (workspace === undefined || typeof workspace.openSession !== 'function') return
    try {
      workspace.openSession(sessionId)
      lastOpened = sessionId
      console.info(`[pharos] opened session in dsh center: ${sessionId}`)
    } catch (error) {
      console.warn('[pharos] could not open session in dsh center', error)
    }
  }

  /** The legacy selection wins; otherwise the most recent real session. */
  const chooseSession = () => {
    const selected = sessionFromLegacyState()
    if (selected !== null) return selected
    const sessions = gateway?.state?.sessions ?? []
    if (sessions.length === 0) return null
    const sorted = [...sessions].sort((left, right) => {
      const leftTime = Date.parse(left.updatedAt ?? '') || 0
      const rightTime = Date.parse(right.updatedAt ?? '') || 0
      return rightTime - leftTime
    })
    return sorted[0].sessionId ?? null
  }

  const tick = () => {
    if (disposed || opening !== null) return
    const workspace = dshService(app?.ctx, 'uiWorkspace')
    if (workspace === undefined || gateway?.state?.loaded === null) return
    const sessionId = chooseSession()
    if (sessionId === null || sessionId === lastOpened) return
    opening = sessionId
    // `openSession` is synchronous navigation; the Session binding follows the
    // Host stream asynchronously, so no await is needed here.
    open(sessionId)
    opening = null
  }

  // Retry until the workspace controller and the real session list are ready
  // (both are populated by the stock client after boot).
  let attempts = 0
  const timer = globalThis.setInterval(() => {
    attempts += 1
    tick()
    if (attempts > 200) globalThis.clearInterval(timer)
  }, 50)

  // Selection changes arrive through the wrapped legacy update; polling the
  // tracked state is cheap and keeps this bridge independent of event timing.
  const selectionTimer = globalThis.setInterval(() => {
    const selected = sessionFromLegacyState()
    if (selected !== null) open(selected)
  }, 250)

  return () => {
    disposed = true
    globalThis.clearInterval(timer)
    globalThis.clearInterval(selectionTimer)
  }
}
