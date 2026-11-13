/**
 * Phase 3b entry: install the real Pharos Host transport for the Sessions tab.
 *
 * Call before `AppWebEntry.run()`; the dsh client then boots exactly as it does
 * against its own Host, except every byte of session data comes from Pharos.
 * `?pharos-replay=<set>` selects the explicit evidence replay source injected by
 * the screenshot server (`globalThis.__PHAROS_REPLAY__`); otherwise the live
 * `pharos-web` origin is used.
 */
import chrome from './host-chrome.json'
import { createPharosApi } from './pharos-api.js'
import { createHostGateway } from './dsh-gateway.js'
import { attachPharosSessionBridge, watchPharosWorkspaceState } from './pharos-bridge.js'

/**
 * Install the Host transport and return the gateway (also exposed as
 * `globalThis.__pharosHostGateway` for evidence scripts and node gates).
 */
export function installPharosHostTransport() {
  const replay = globalThis.__PHAROS_REPLAY__
  const api = createPharosApi()
  const gateway = createHostGateway({
    api,
    chrome,
    home: replay?.home ?? '/',
    debug: new URLSearchParams(globalThis.location?.search ?? '').has('pharos-debug'),
  })
  gateway.install()
  watchPharosWorkspaceState()
  globalThis.__pharosHostGateway = gateway
  const mountNode = document.getElementById('dsh-panes')
  if (mountNode !== null) {
    mountNode.dataset.pharosTransport = api.mode
    mountNode.dataset.pharosReplay = replay === undefined ? 'none' : String(replay.name ?? 'unnamed')
  }
  console.info(`[pharos] Host transport: ${api.mode}${replay === undefined ? '' : ` (${String(replay.name)})`}`)
  return gateway
}

/**
 * Bridge the Pharos sidebar selection onto the dsh Session controller once the
 * real client is running. Returns an idempotent disposer.
 */
export function attachPharosBridge(app) {
  return attachPharosSessionBridge(app, globalThis.__pharosHostGateway)
}
