/**
 * Pharos Sessions-tab center pane — web boot entry.
 *
 * The pane is the real DeepSeek Harness React client (MIT, pinned 0.2.2-rc.1):
 * the published `@deepseek-ai/dsh-client-web` shell library boots the vendored
 * `dsh-client-ui-*` plugin bundles through Cordis, and their own CSS Modules
 * draw the chrome. Pharos owns only this entry, the static boot graph
 * (`vendor/dsh/boot-graph.js`), the page globals below and the mount node in
 * `workspace.html`; the left sidebar stays Pharos-native.
 */
import './pharos-override.css'
import { attachPharosBridge, installPharosHostTransport } from './pharos-host'
import { installPharosRightPanel } from './pharos-host/pharos-right-panel.js'
import {
  applyBootTheme,
  currentThemePreference,
  installBootGlobals,
} from './pharos-boot-config'

/** Document-relative prefix of the vendored dsh plugin bundles. */
const VENDOR_PREFIX = 'vendor/dsh/'

/**
 * Rewrite dsh's document-relative asset references (`plugins/<pkg>/assets/…`)
 * onto the vendored tree. The module system uses this seam for `require.asset`;
 * plugin chunk URLs are derived from the boot-graph row URL and need no rewrite.
 */
function resolveAsset(reference: string): string {
  return reference.startsWith('plugins/') ? `${VENDOR_PREFIX}${reference}` : reference
}

/**
 * Seat the fixed-position React root exactly over the Pharos center column.
 * The root lives outside `#grok-ui-mockup` so Pharos's ID-scoped legacy CSS
 * cannot leak into the dsh client; its geometry is therefore copied from the
 * center column and re-synced whenever the shell layout changes.
 */
function syncMountBounds(): void {
  const mount = document.getElementById('dsh-panes')
  const center = document.querySelector('#grok-ui-mockup .gb-chat')
  if (mount === null || center === null) return
  const rect = center.getBoundingClientRect()
  mount.style.left = `${rect.left}px`
  mount.style.top = `${rect.top}px`
  mount.style.width = `${rect.width}px`
  mount.style.height = `${rect.height}px`
}

/** Keep the React center visible only while the Pharos Sessions tab is active. */
function watchPharosTabs(): void {
  const nav = document.querySelector('.pharos-nav')
  const center = document.querySelector('#grok-ui-mockup .gb-chat')
  const update = (): void => {
    const sessions = nav?.querySelector('[data-tab="sessions"]')?.getAttribute('aria-selected') === 'true'
    document.body.classList.toggle('pharos-dsh-sessions', sessions === true)
    syncMountBounds()
  }
  update()
  if (nav !== null) {
    new MutationObserver(update).observe(nav, {
      subtree: true,
      attributes: true,
      attributeFilter: ['aria-selected'],
    })
  }
  if (center !== null) new ResizeObserver(update).observe(center)
  globalThis.addEventListener('resize', update)
}

/** Minimal `process` object for browser code that reads env in Node-only paths. */
function installProcessShim(): void {
  const g = globalThis as Record<string, unknown>
  g.process ??= {
    env: {},
    argv: [],
    execArgv: [],
    pid: 0,
    platform: 'browser',
    versions: { node: '0.0.0' },
  }
}

async function boot(): Promise<void> {
  const mountNode = document.getElementById('dsh-panes')
  if (mountNode === null) {
    console.warn('[pharos] #dsh-panes mount node is missing from workspace.html')
    return
  }

  installProcessShim()
  installBootGlobals()
  applyBootTheme(currentThemePreference())
  installPharosHostTransport()
  watchPharosTabs()

  // Loaded lazily so the Host transport and page globals are installed
  // before the shell materializes any client bundle.
  const { AppWebEntry } = await import('@deepseek-ai/dsh-client-web')
  const app = new AppWebEntry(mountNode, { resolveAsset })
  ;(globalThis as Record<string, unknown>).__pharosDshApp = app
  let failed = false
  const onFailure = (reason: unknown): void => {
    failed = true
    console.error('[pharos] dsh web boot failed', reason)
    mountNode.setAttribute('data-boot-failed', '')
  }
  try {
    await app.run(onFailure)
  } catch (reason) {
    failed = true
    console.error('[pharos] dsh web boot threw', reason)
    mountNode.setAttribute('data-boot-failed', '')
  }
  if (failed) return
  attachPharosBridge(app)
  // Phase 3c: install the capability-gated right panel (Pharos extension tab
  // types + the R2.5 priority auto-open) on the stock dsh right-sidebar
  // registry/slot services. Data-only glue: the docking chrome stays stock.
  installPharosRightPanel(app)
  reportBootState(mountNode, app)
  mountNode.setAttribute('data-boot-ready', '')
}

/**
 * Record what the Cordis boot audit accepted (used by the node-web gate and
 * the Phase 3a evidence). `ui-sidebar` is deliberately absent: Pharos keeps
 * its own left rail.
 */
function reportBootState(mountNode: HTMLElement, app: unknown): void {
  const entry = app as {
    modules?: { factories?: Map<string, unknown> }
    ctx?: { loader?: { entries?: () => { options: { name: string }; fiber?: { state?: number } }[] } }
  }
  const factories = entry.modules?.factories?.size ?? 0
  const entries = [...(entry.ctx?.loader?.entries?.() ?? [])]
  const inactive: string[] = []
  let active = 0
  for (const item of entries) {
    // Cordis Fiber state 2 is ACTIVE; anything else did not activate.
    if (item.fiber?.state === 2) active += 1
    else inactive.push(item.options.name)
  }
  mountNode.dataset.dshFactories = String(factories)
  mountNode.dataset.dshActive = String(active)
  mountNode.dataset.dshInactive = inactive.join(',')
  console.info(
    `[pharos] dsh client boot ready: ${String(factories)} factories, ` +
      `${String(active)}/${String(entries.length)} entries active, ` +
      `${String(document.querySelectorAll('style[data-plugin]').length)} injected style tags` +
      (inactive.length > 0 ? `, inactive: ${inactive.join(',')}` : ''),
  )
}

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', () => void boot(), { once: true })
} else {
  void boot()
}
