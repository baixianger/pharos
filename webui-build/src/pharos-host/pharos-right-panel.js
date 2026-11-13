/**
 * Phase 3c — capability-gated right panel for the Pharos Sessions tab.
 *
 * The vendored dsh right Sidebar (`dsh-client-ui-sidebar-right`) already owns the
 * docking chrome, the tab strip, the guide and the stock `files` / `terminal`
 * tabs. Pharos contributes the *data*: this module registers extension tab types
 * and bodies for the Phase-2 session-surface sections the stock product does not
 * ship tabs for (git, artifacts, plan, todos, goal, context usage, cost, model,
 * MCP, subagents, status, images, preview), and drives the R2.5 priority
 * auto-open policy from the surface capability matrix.
 *
 * Rules this file keeps:
 *
 *  - Only the stock panel chrome draws the panel. Nothing here restyles the tab
 *    strip, the split/fullscreen chrome or the guide.
 *  - Every body renders only fields that exist in the real surface payload
 *    (`pharos_protocol::session_surface`, camelCase). A section that is not
 *    `supported`/`derived` + present + carrying data never gets a tab, never
 *    gets opened and never appears in the DOM evidence.
 *  - No fabrication: no USD from tokens, no fake terminal bytes, no placeholder
 *    diff, no preview that the backend did not report.
 *  - `?pharos-right-panel=closed` disables auto-open (screenshot/gate switch);
 *    the collapsed stock state is left alone when a session has no panel data.
 *
 * The module is browser-facing, but its plan/gating helpers are pure and
 * exported so `Tests/WebCanvas/right-panel.test.mjs` can exercise them in node
 * against the real Phase-2 surface fixtures without a DOM or React.
 */

import { createElement, useEffect, useState, useSyncExternalStore } from 'react'
import { hasData, rightPanelTabs, sectionOf } from './map-surface.js'

/* ------------------------------------------------------------------------------------------- *
 * Surface contract vocabulary (DESIGN-3C §1/§3.1)
 * ------------------------------------------------------------------------------------------- */

/** Sections in the Phase-2 surface order (`SURFACE_SECTION_ORDER`). `chrome` is shell state. */
export const SURFACE_SECTION_ORDER = [
  'terminal',
  'projectTree',
  'git',
  'artifacts',
  'images',
  'documents',
  'plan',
  'todos',
  'goal',
  'contextUsage',
  'cost',
  'model',
  'mcpServers',
  'subagents',
  'preview',
  'sessionStatus',
  'chrome',
]

/** Capability values that may be shown (`SurfaceCapability::is_visible`). */
const VISIBLE_CAPABILITIES = new Set(['supported', 'derived'])

/** One row per Pharos extension tab: section payload it renders and its R2.5 priority. */
export const TAB_DEFINITIONS = [
  { kind: 'pharos:git', section: 'git', label: 'Git', priority: 2 },
  { kind: 'pharos:artifacts', section: 'artifacts', label: 'Artifacts', priority: 3 },
  { kind: 'pharos:plan', section: 'plan', label: 'Plan', priority: 10 },
  { kind: 'pharos:todos', section: 'todos', label: 'Todos', priority: 11 },
  { kind: 'pharos:goal', section: 'goal', label: 'Goal', priority: 12 },
  { kind: 'pharos:usage', section: 'contextUsage', label: 'Usage', priority: 13 },
  { kind: 'pharos:cost', section: 'cost', label: 'Cost', priority: 14 },
  { kind: 'pharos:model', section: 'model', label: 'Model', priority: 15 },
  { kind: 'pharos:mcp', section: 'mcpServers', label: 'MCP', priority: 16 },
  { kind: 'pharos:subagents', section: 'subagents', label: 'Subagents', priority: 17 },
  { kind: 'pharos:status', section: 'sessionStatus', label: 'Status', priority: 18 },
  { kind: 'pharos:images', section: 'images', label: 'Images', priority: 19 },
  { kind: 'pharos:preview', section: 'preview', label: 'Preview', priority: 20 },
]

/** Tab kinds whose data is the stock `terminal`/`files` tabs, mapped to their surface sections. */
export const STOCK_TAB_SECTIONS = {
  terminal: 'terminal',
  files: 'projectTree',
}

/** kind → surface section name (stock and extension kinds). */
export const TAB_SECTION = {
  ...STOCK_TAB_SECTIONS,
  ...Object.fromEntries(TAB_DEFINITIONS.map((definition) => [definition.kind, definition.section])),
}

/** section → kind. */
export const SECTION_TAB = Object.fromEntries(
  Object.entries(TAB_SECTION).map(([kind, section]) => [section, kind]),
)

/** R2.5 first four: terminal, files tree, git, artifacts — in that order. */
export const AUTO_OPEN_PRIMARY = ['terminal', 'files', 'pharos:git', 'pharos:artifacts']

/** Then "everything else" that supports the capability and has real data. */
export const AUTO_OPEN_EXTRAS = TAB_DEFINITIONS.map((definition) => definition.kind)
  .filter((kind) => !AUTO_OPEN_PRIMARY.includes(kind))

/** At most this many "everything else" tabs auto-open; the rest stay available by hand. */
export const MAX_AUTO_EXTRAS = 2

/* ------------------------------------------------------------------------------------------- *
 * Pure helpers — unit-tested in node, no DOM/react dependency
 * ------------------------------------------------------------------------------------------- */

function isRecord(value) {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function listLength(value) {
  return Array.isArray(value) ? value.length : 0
}

function hasText(value) {
  return typeof value === 'string' && value.trim() !== ''
}

function hasNumber(value) {
  return typeof value === 'number' && Number.isFinite(value)
}

/** The `sections` record of a surface (tolerates a flat payload shape for old captures). */
export function surfaceSections(surface) {
  if (!isRecord(surface)) return {}
  if (isRecord(surface.sections)) return surface.sections
  return surface
}

/** The declared capability for one section, or `undefined` when none was published. */
export function sectionCapability(surface, section) {
  if (!isRecord(surface) || !Array.isArray(surface.capabilities)) return undefined
  const entry = surface.capabilities.find((candidate) => isRecord(candidate) && candidate.section === section)
  return entry?.capability
}

/** Payload of one visible section, or `null`. */
export function sectionPayload(surface, section) {
  if (!hasText(section)) return null
  const payload = surfaceSections(surface)[section]
  return isRecord(payload) ? payload : null
}

/**
 * Whether a section carries real data. Mirrors the Rust `is_visible` rule's
 * "payload exists and is not an empty shell" half; the capability half is
 * checked by the plan builders.
 */
export function sectionHasData(payload, section) {
  if (!isRecord(payload)) return false
  switch (section) {
    case 'terminal':
      return listLength(payload.recentCommands) > 0 || listLength(payload.sessions) > 0
    case 'projectTree':
      return listLength(payload.roots) > 0 || hasText(payload.cwd) || hasText(payload.worktree)
    case 'git':
      return (
        payload.isRepo === true ||
        hasText(payload.worktree) ||
        hasText(payload.branch) ||
        hasText(payload.upstream) ||
        hasText(payload.statusPorcelain) ||
        (hasNumber(payload.changed) && payload.changed > 0) ||
        (hasNumber(payload.staged) && payload.staged > 0) ||
        (hasNumber(payload.untracked) && payload.untracked > 0)
      )
    case 'artifacts':
      return (
        listLength(payload.items) > 0 ||
        (hasNumber(payload.totalAdditions) && payload.totalAdditions > 0) ||
        (hasNumber(payload.totalDeletions) && payload.totalDeletions > 0)
      )
    case 'images':
    case 'documents':
      return listLength(payload.items) > 0
    case 'plan':
      return (
        payload.active === true ||
        payload.pending === true ||
        listLength(payload.entries) > 0 ||
        isRecord(payload.document)
      )
    case 'todos':
      return listLength(payload.items) > 0
    case 'goal':
      return isRecord(payload.goal) || hasText(payload.phase)
    case 'contextUsage':
      return (
        hasNumber(payload.contextWindow) ||
        hasNumber(payload.usedTokens) ||
        hasNumber(payload.inputTokens) ||
        hasNumber(payload.outputTokens) ||
        hasNumber(payload.cachedInputTokens) ||
        hasNumber(payload.cacheReadTokens) ||
        hasNumber(payload.cacheWriteTokens) ||
        hasNumber(payload.reasoningTokens) ||
        listLength(payload.breakdown) > 0
      )
    case 'cost':
      // A vendor-reported zero is real data; tokens alone are never cost.
      return (
        hasNumber(payload.totalUsd) ||
        hasText(payload.creditsBalance) ||
        listLength(payload.quota) > 0 ||
        listLength(payload.turnCosts) > 0
      )
    case 'model':
      return (
        hasText(payload.model) ||
        hasText(payload.provider) ||
        hasText(payload.mode) ||
        hasText(payload.reasoningEffort) ||
        listLength(payload.availableModels) > 0 ||
        listLength(payload.availableModes) > 0
      )
    case 'mcpServers':
      return listLength(payload.servers) > 0
    case 'subagents':
      return listLength(payload.tasks) > 0
    case 'preview':
      return hasText(payload.kind) && hasText(payload.status)
    case 'sessionStatus':
      return (
        hasText(payload.activity) ||
        hasText(payload.title) ||
        hasText(payload.displayTitle) ||
        hasText(payload.attention) ||
        hasText(payload.lastError) ||
        payload.running === true ||
        isRecord(payload.turn)
      )
    default:
      return false
  }
}

/** Whether the capability matrix allows showing `section` (missing entry → hidden). */
export function capabilityVisible(surface, section) {
  const capability = sectionCapability(surface, section)
  return capability !== undefined && VISIBLE_CAPABILITIES.has(capability)
}

/**
 * Plan built directly from a raw surface (defensive fallback when the Host
 * gateway does not expose `rightPanelPlan`). Same output shape as
 * `map-surface.js#rightPanelTabs`.
 */
export function fallbackTabs(surface) {
  if (!isRecord(surface)) return []
  const definitions = [...TAB_DEFINITIONS].sort((left, right) => left.priority - right.priority)
  const tabs = [{ kind: 'terminal', section: 'terminal', label: 'Terminal', priority: 0 }].concat(
    [{ kind: 'files', section: 'projectTree', label: 'Files', priority: 1 }],
    definitions,
  )
  const result = []
  for (const definition of tabs) {
    if (!capabilityVisible(surface, definition.section)) continue
    if (!sectionHasData(sectionPayload(surface, definition.section), definition.section)) continue
    result.push({
      kind: definition.kind,
      label: definition.label,
      priority: definition.priority,
      source: surface?.adapterKind ?? 'pharos',
    })
  }
  return result
}

/** True when `?pharos-right-panel=closed` (auto-open disabled). */
export function rightPanelDisabled(search) {
  if (typeof search !== 'string' || search === '') return false
  const query = new URLSearchParams(search.startsWith('?') ? search.slice(1) : search)
  return query.get('pharos-right-panel') === 'closed'
}

function kindOf(tab) {
  if (typeof tab === 'string') return tab
  if (isRecord(tab) && typeof tab.kind === 'string') return tab.kind
  return null
}

function kindRank(kind) {
  const primary = AUTO_OPEN_PRIMARY.indexOf(kind)
  if (primary !== -1) return primary
  const extra = AUTO_OPEN_EXTRAS.indexOf(kind)
  if (extra !== -1) return AUTO_OPEN_PRIMARY.length + extra
  return Number.MAX_SAFE_INTEGER
}

/**
 * R2.5 auto-open list: terminal -> files -> git -> artifacts first (only those
 * present in the plan), then at most `maxExtras` of the supported "everything
 * else" kinds, in priority order. Hidden/unsupported sections are already
 * absent from `tabs`, so they can never be opened here.
 *
 * @param {Array} tabs - tab descriptors (or kind strings) from the plan.
 * @param {{disabled?: boolean, maxExtras?: number}} [options] - gate switch/cap.
 * @returns {string[]} kinds to open, in order.
 */
export function autoOpenPlan(tabs, options = {}) {
  if (options.disabled === true) return []
  const kinds = []
  for (const tab of Array.isArray(tabs) ? tabs : []) {
    const kind = kindOf(tab)
    if (kind !== null && !kinds.includes(kind)) kinds.push(kind)
  }
  if (kinds.length === 0) return []
  const primary = kinds.filter((kind) => AUTO_OPEN_PRIMARY.includes(kind)).sort(
    (left, right) => kindRank(left) - kindRank(right),
  )
  const extras = kinds
    .filter((kind) => !AUTO_OPEN_PRIMARY.includes(kind))
    .sort((left, right) => kindRank(left) - kindRank(right))
  const maxExtras = Number.isInteger(options.maxExtras) ? Math.max(0, options.maxExtras) : MAX_AUTO_EXTRAS
  return primary.concat(extras.slice(0, maxExtras))
}

/** Surface sections the plan shows, in plan order. */
export function shownSections(tabs) {
  const shown = []
  for (const tab of Array.isArray(tabs) ? tabs : []) {
    const section = TAB_SECTION[kindOf(tab)]
    if (section !== undefined && !shown.includes(section)) shown.push(section)
  }
  return shown
}

/** Sections that exist in the contract vocabulary but are not shown (honest absence). */
export function hiddenSections(tabs) {
  const shown = shownSections(tabs)
  return SURFACE_SECTION_ORDER.filter((section) => section !== 'chrome' && !shown.includes(section))
}

/** Short tab name for DOM evidence: `pharos:git` -> `git`, stock kinds unchanged. */
function shortTabName(kind) {
  return kind.startsWith('pharos:') ? kind.slice('pharos:'.length) : kind
}

/** Tab names the plan shows, in plan order (matches DESIGN-3C's evidence vocabulary). */
export function shownTabNames(tabs) {
  return shownSections(tabs).map((section) => shortTabName(SECTION_TAB[section] ?? section))
}

/**
 * The `data-pharos-sections` DOM-evidence string:
 * `shown:terminal,files,git,artifacts,…;hidden:documents,preview`.
 * `shown` names the openable tabs; `hidden` names the contract sections that
 * stayed absent (never a tab, never auto-opened).
 */
export function sectionsContract(tabs) {
  const shown = shownTabNames(tabs)
  const shownSectionNames = shownSections(tabs)
  const hidden = SURFACE_SECTION_ORDER.filter(
    (section) => section !== 'chrome' && !shownSectionNames.includes(section),
  )
  return `shown:${shown.join(',')};hidden:${hidden.join(',')}`
}

/** `data-pharos-right-panel` value for the current expansion state. */
export function rightPanelStateAttribute(expanded) {
  return expanded === true ? 'open' : 'closed'
}

/* ------------------------------------------------------------------------------------------- *
 * Browser runtime
 * ------------------------------------------------------------------------------------------- */

const h = createElement

/** Process-wide runtime state for the installed panel (one dsh app per page). */
const runtime = {
  installed: false,
  ctx: null,
  gateway: null,
  activeSessionId: null,
  disabled: false,
  plans: new Map(),
  surfaces: new Map(),
  snapshots: new Map(),
  autoOpened: new Set(),
  autoPending: new Map(),
  listeners: new Set(),
  disposers: [],
  timer: null,
  warnings: new Set(),
}

function warnOnce(key, ...args) {
  if (runtime.warnings.has(key)) return
  runtime.warnings.add(key)
  console.warn('[pharos] right panel:', ...args)
}

function mountNode() {
  return globalThis.document?.getElementById('dsh-panes') ?? null
}

function sidebarRight() {
  const sidebar = runtime.ctx?.sidebarRight
  return isRecord(sidebar) || typeof sidebar === 'object' ? sidebar : null
}

function notify() {
  for (const listener of [...runtime.listeners]) {
    try {
      listener()
    } catch {
      // a body throwing must not break the panel store
    }
  }
}

function subscribe(listener) {
  runtime.listeners.add(listener)
  return () => runtime.listeners.delete(listener)
}

function snapshotFor(sessionId) {
  const key = typeof sessionId === 'string' && sessionId !== '' ? sessionId : '@none'
  let snapshot = runtime.snapshots.get(key)
  if (snapshot === undefined) {
    snapshot = { version: 0, surface: key === '@none' ? null : (runtime.surfaces.get(key) ?? null) }
    runtime.snapshots.set(key, snapshot)
  }
  return snapshot
}

function publishSurface(sessionId) {
  const surface = runtime.surfaces.get(sessionId) ?? null
  const previous = runtime.snapshots.get(sessionId)
  runtime.snapshots.set(sessionId, { version: (previous?.version ?? 0) + 1, surface })
  notify()
}

/** Synchronous surface lookup: gateway cache first, explicit replay fixture second. */
function cachedSurface(sessionId) {
  const surfaces = runtime.gateway?.state?.surfaces
  if (isRecord(surfaces) && sessionId in surfaces) return surfaces[sessionId]
  if (surfaces && typeof surfaces.get === 'function') {
    const value = surfaces.get(sessionId)
    if (value !== undefined) return value
  }
  const replaySurface = globalThis.__PHAROS_REPLAY__?.surface
  if (isRecord(replaySurface) && replaySurface[sessionId] !== undefined) return replaySurface[sessionId]
  return undefined
}

/**
 * Plan for one session from the canonical Phase-2 mapper. `map-surface.js`'
 * `rightPanelTabs` is the single source of the visibility/gating rules; the
 * pure `fallbackTabs` mirrors it defensively if that module ever fails.
 */
export function planForSurface(sessionId, surface) {
  if (surface === null || surface === undefined) return []
  try {
    const plan = rightPanelTabs(surface)
    if (Array.isArray(plan)) return plan
  } catch (error) {
    warnOnce('plan', 'map-surface rightPanelTabs failed, using the pure fallback plan', error)
  }
  return fallbackTabs(surface)
}

async function ensureSurface(sessionId, options = {}) {
  if (typeof sessionId !== 'string' || sessionId === '') return null
  if (!options.force && runtime.surfaces.has(sessionId)) return runtime.surfaces.get(sessionId)
  let surface = cachedSurface(sessionId)
  if (surface === undefined && options.force && typeof runtime.gateway?.refreshSurface === 'function') {
    try {
      surface = await runtime.gateway.refreshSurface(sessionId)
    } catch (error) {
      warnOnce(`surface:${sessionId}`, `gateway.refreshSurface(${sessionId}) failed`, error)
      surface = null
    }
  }
  if (surface === undefined && typeof runtime.gateway?.surfaceFor === 'function') {
    try {
      surface = await runtime.gateway.surfaceFor(sessionId)
    } catch (error) {
      warnOnce(`surface:${sessionId}`, `gateway.surfaceFor(${sessionId}) failed`, error)
      surface = null
    }
  }
  if (surface === undefined) surface = null
  runtime.surfaces.set(sessionId, surface)
  const plan = planForSurface(sessionId, surface)
  runtime.plans.set(sessionId, plan)
  publishSurface(sessionId)
  if (sessionId === runtime.activeSessionId) {
    syncEvidence()
    maybeAutoOpen(sessionId)
  }
  return surface
}

function readMountedSession() {
  const mounted = runtime.ctx?.sidebarRight?.mounted
  if (mounted !== undefined && mounted !== null && typeof mounted.getSnapshot === 'function') {
    try {
      const value = mounted.getSnapshot()
      if (typeof value === 'string' && value !== '') return value
      if (value === undefined) return null
    } catch {
      // fall through to DOM evidence
    }
  }
  const panel = globalThis.document?.querySelector?.('#dsh-panes [data-sidebar-right-session]')
  return panel?.getAttribute('data-sidebar-right-session') ?? null
}

function setActiveSession(sessionId) {
  const next = typeof sessionId === 'string' && sessionId !== '' ? sessionId : null
  if (next === runtime.activeSessionId) return
  runtime.activeSessionId = next
  const none = runtime.snapshots.get('@none')
  runtime.snapshots.set('@none', { version: (none?.version ?? 0) + 1, surface: null })
  notify()
  syncEvidence()
  if (next !== null) void ensureSurface(next)
}

function panelExpanded() {
  const sidebar = sidebarRight()
  if (sidebar !== null) {
    try {
      if (typeof sidebar.isExpanded === 'function') return sidebar.isExpanded() === true
    } catch {
      // fall through to DOM evidence
    }
  }
  return (
    globalThis.document?.querySelector?.(
      '#dsh-panes [data-sidebar-right-panel][data-sidebar-right-open="true"]',
    ) !== null
  )
}

/** Publish the panel's real runtime width as a CSS variable (the stock grid track uses it). */
function syncPanelWidth() {
  const mount = mountNode()
  const panel = globalThis.document?.querySelector?.('#dsh-panes [data-sidebar-right-panel]')
  if (mount === null || panel === null || panel === undefined) return
  const inlineWidth = panel.style?.width
  let width = Number.parseFloat(inlineWidth)
  if (!Number.isFinite(width)) {
    width = Number.parseFloat(globalThis.getComputedStyle?.(panel)?.width ?? '')
  }
  if (Number.isFinite(width) && width > 0) {
    mount.style.setProperty('--pharos-rightbar-width', `${Math.round(width)}px`)
  }
}

/** Refresh the `#dsh-panes` evidence attributes. */
function syncEvidence() {
  const mount = mountNode()
  if (mount === null) return
  const active = runtime.activeSessionId
  const tabs = active === null ? [] : (runtime.plans.get(active) ?? [])
  mount.dataset.pharosSections = sectionsContract(tabs)
  mount.dataset.pharosRightPanel = rightPanelStateAttribute(panelExpanded())
  mount.dataset.pharosActiveSession = active ?? ''
  syncPanelWidth()
}

function tabsInSession(sessionId) {
  const sidebar = sidebarRight()
  if (sidebar === null || typeof sidebar.tabsIn !== 'function') return []
  try {
    const tabs = sidebar.tabsIn(sessionId)
    return Array.isArray(tabs) ? tabs : []
  } catch {
    return []
  }
}

/** Walk the pending auto-open list, retrying until the Session's store is mounted. */
function maybeAutoOpen(sessionId) {
  if (runtime.disabled || sessionId === null || sessionId === undefined) {
    syncEvidence()
    return
  }
  const pending = runtime.autoPending.get(sessionId)
  if (pending === undefined) return
  if (runtime.activeSessionId !== sessionId) {
    runtime.autoPending.delete(sessionId)
    return
  }
  pending.attempts += 1
  if (pending.attempts > 120) {
    runtime.autoPending.delete(sessionId)
    warnOnce(`open:${sessionId}`, 'auto-open gave up waiting for the Session panel to mount')
    return
  }
  const sidebar = sidebarRight()
  if (sidebar === null || typeof sidebar.openTab !== 'function') return
  if (pending.opened.length === 0 && tabsInSession(sessionId).length > 0) {
    // A restored user layout already holds tabs: respect it, do not add ours.
    runtime.autoPending.delete(sessionId)
    syncEvidence()
    return
  }
  while (pending.index < pending.kinds.length) {
    const kind = pending.kinds[pending.index]
    try {
      sidebar.openTab(kind)
    } catch (error) {
      // The stock client throws while the Session view has not mounted its store
      // yet; the next tick retries the same kind.
      pending.lastError = String(error?.message ?? error)
      syncEvidence()
      return
    }
    pending.index += 1
    pending.opened.push(kind)
  }
  runtime.autoPending.delete(sessionId)
  syncEvidence()
}

function queueAutoOpen(sessionId) {
  if (runtime.disabled || sessionId === null || sessionId === undefined) return
  if (runtime.autoOpened.has(sessionId)) return
  if (!runtime.surfaces.has(sessionId)) return
  // A `null` surface means "no right-panel data": the stock panel stays collapsed.
  // It is also what an in-flight fetch caches, so a later onSurface publish still
  // gets its chance through `onSurfaceChanged` -> `queueAutoOpen`.
  const surface = runtime.surfaces.get(sessionId)
  if (surface === null || surface === undefined) return
  const tabs = runtime.plans.get(sessionId) ?? planForSurface(sessionId, surface)
  const kinds = autoOpenPlan(tabs)
  runtime.autoOpened.add(sessionId)
  if (kinds.length === 0) {
    // No right-panel data for this Session: leave the stock collapsed state.
    syncEvidence()
    return
  }
  runtime.autoPending.set(sessionId, { kinds, index: 0, attempts: 0, opened: [] })
  maybeAutoOpen(sessionId)
}

function onSurfaceChanged(...args) {
  const sessionHint = args.find((value) => typeof value === 'string')
  const surfaceArg = args.find(
    (value) =>
      isRecord(value) &&
      (value.sections !== undefined || value.capabilities !== undefined || value.sessionId !== undefined),
  )
  const sessionId = sessionHint ?? (typeof surfaceArg?.sessionId === 'string' ? surfaceArg.sessionId : null)
  if (sessionId === null) return
  if (surfaceArg !== undefined) runtime.surfaces.set(sessionId, surfaceArg)
  else {
    const cached = cachedSurface(sessionId)
    if (cached !== undefined) runtime.surfaces.set(sessionId, cached)
  }
  runtime.plans.set(sessionId, planForSurface(sessionId, runtime.surfaces.get(sessionId) ?? null))
  publishSurface(sessionId)
  if (sessionId === runtime.activeSessionId) {
    syncEvidence()
    maybeAutoOpen(sessionId)
    queueAutoOpen(sessionId)
  }
}

/* ------------------------------------------------------------------------------------------- *
 * Bodies — real payload fields only, dsw CSS tokens only
 * ------------------------------------------------------------------------------------------- */

const STATUS_CLASS = {
  completed: 'is-success',
  success: 'is-success',
  connected: 'is-success',
  ready: 'is-success',
  done: 'is-success',
  idle: 'is-muted',
  unknown: 'is-muted',
  pending: 'is-warn',
  inProgress: 'is-warn',
  running: 'is-warn',
  working: 'is-warn',
  needsHuman: 'is-warn',
  needsAuth: 'is-warn',
  waitingForApproval: 'is-warn',
  waitingForInput: 'is-warn',
  failed: 'is-error',
  error: 'is-error',
  cancelled: 'is-error',
  killed: 'is-error',
  stopped: 'is-error',
  disabled: 'is-muted',
}

function text(value) {
  if (value === undefined || value === null || value === '') return null
  return String(value)
}

function badge(label, variant) {
  if (label === null || label === undefined || label === '') return null
  return h('span', { className: `pharos-rp-badge${variant ? ` ${variant}` : ''}` }, String(label))
}

function statusBadge(value) {
  if (value === undefined || value === null || value === '') return null
  return badge(value, STATUS_CLASS[value] ?? 'is-muted')
}

function row(label, value, extra) {
  const rendered = Array.isArray(value) ? value : [value]
  const hasValue = rendered.some((part) => part !== null && part !== undefined && part !== '')
  if (!hasValue && (extra === undefined || extra === null)) return null
  return h(
    'div',
    { className: 'pharos-rp-row' },
    h('span', { className: 'pharos-rp-label' }, label),
    h(
      'span',
      { className: 'pharos-rp-value' },
      ...rendered.filter((part) => part !== null && part !== undefined && part !== ''),
      extra ?? null,
    ),
  )
}

function preBlock(content, className) {
  if (content === null || content === undefined || content === '') return null
  return h('pre', { className: `pharos-rp-pre${className ? ` ${className}` : ''}` }, String(content))
}

function list(items, renderItem) {
  if (!Array.isArray(items) || items.length === 0) return null
  return h(
    'div',
    { className: 'pharos-rp-list' },
    ...items.map((item, index) =>
      h(
        'div',
        { className: 'pharos-rp-item', key: `${String(item?.id ?? item?.text ?? index)}` },
        ...(renderItem(item, index) ?? []).filter(Boolean),
      ),
    ),
  )
}

function bar(fraction) {
  const value = Math.max(0, Math.min(1, Number(fraction)))
  const percent = Math.round(value * 1000) / 10
  return h(
    'div',
    { className: 'pharos-rp-bar', role: 'progressbar', 'aria-valuenow': String(percent), 'aria-valuemin': '0', 'aria-valuemax': '100' },
    h('div', { className: 'pharos-rp-bar-fill', style: { width: `${percent}%` } }),
  )
}

function panelBody(kind, ...children) {
  return h('div', { className: 'pharos-rp-body', 'data-pharos-tab': kind }, ...children.filter(Boolean))
}

function panelHead(title, extra) {
  return h(
    'div',
    { className: 'pharos-rp-head' },
    h('span', { className: 'pharos-rp-heading' }, title),
    ...(Array.isArray(extra) ? extra : [extra]).filter(Boolean),
  )
}

function renderGit(payload) {
  const ahead = hasNumber(payload.ahead) ? payload.ahead : null
  const behind = hasNumber(payload.behind) ? payload.behind : null
  const sync =
    ahead !== null || behind !== null
      ? `${ahead ?? 0} ahead · ${behind ?? 0} behind`
      : hasText(payload.upstream)
        ? payload.upstream
        : null
  const clean = payload.changed === 0 && payload.staged === 0 && payload.untracked === 0
  return panelBody(
    'pharos:git',
    panelHead(
      'Git',
      payload.derivedFrom !== undefined && payload.derivedFrom !== null
        ? badge(`derived from ${String(payload.derivedFrom)}`, 'is-derived')
        : null,
    ),
    row('Worktree', text(payload.worktree)),
    row('Branch', text(payload.branch)),
    row('Upstream', sync),
    row(
      'Changes',
      [
        hasNumber(payload.changed) ? `${payload.changed} changed` : null,
        hasNumber(payload.staged) ? `${payload.staged} staged` : null,
        hasNumber(payload.untracked) ? `${payload.untracked} untracked` : null,
      ],
    ),
    hasText(payload.statusPorcelain) ? preBlock(payload.statusPorcelain) : null,
    clean && !hasText(payload.statusPorcelain) ? h('div', { className: 'pharos-rp-note' }, 'Working tree clean') : null,
  )
}

/** Decode a `{bytes, contentType}` gateway answer into text. */
function bytesToText(answer) {
  if (answer === null || answer === undefined) return null
  const bytes = answer.bytes
  if (bytes === undefined || bytes === null) {
    if (typeof answer.text === 'string') return answer.text
    return null
  }
  try {
    return new TextDecoder('utf-8', { fatal: false }).decode(bytes)
  } catch {
    return null
  }
}

function ArtifactDiff({ sessionId, artifact }) {
  const api = runtime.gateway?.api
  const [state, setState] = useState({ status: 'idle', text: null })
  useEffect(() => {
    let cancelled = false
    if (typeof api?.content !== 'function') {
      setState({ status: 'unavailable', text: null })
      return undefined
    }
    setState({ status: 'loading', text: null })
    Promise.resolve()
      .then(() => api.content(sessionId, artifact.id, 'diff'))
      .then((answer) => {
        if (cancelled) return
        const diffText = bytesToText(answer)
        setState(diffText === null ? { status: 'unavailable', text: null } : { status: 'ready', text: diffText })
      })
      .catch(() => {
        if (!cancelled) setState({ status: 'unavailable', text: null })
      })
    return () => {
      cancelled = true
    }
  }, [sessionId, artifact.id, api])
  if (state.status === 'ready') {
    const lines = String(state.text ?? '').split('\n')
    return h(
      'div',
      { className: 'pharos-rp-diff' },
      ...lines.map((line, index) => {
        const variant =
          line.startsWith('+') && !line.startsWith('+++')
            ? ' is-added'
            : line.startsWith('-') && !line.startsWith('---')
              ? ' is-deleted'
              : line.startsWith('@@')
                ? ' is-hunk'
                : ''
        return h('div', { className: `pharos-rp-diff-line${variant}`, key: String(index) }, line === '' ? ' ' : line)
      }),
    )
  }
  if (state.status === 'unavailable') return h('div', { className: 'pharos-rp-note' }, 'Diff is not available')
  return h('div', { className: 'pharos-rp-note' }, 'Loading diff…')
}

function renderArtifacts(payload, surface, sessionId) {
  const items = Array.isArray(payload.items) ? payload.items : []
  const totals = [
    hasNumber(payload.totalAdditions) ? `+${payload.totalAdditions}` : null,
    hasNumber(payload.totalDeletions) ? `−${payload.totalDeletions}` : null,
  ].filter(Boolean)
  return panelBody(
    'pharos:artifacts',
    panelHead('Artifacts', [
      totals.length > 0 ? badge(totals.join(' / '), 'is-muted') : null,
      payload.truncated === true ? badge('truncated', 'is-warn') : null,
    ]),
    list(items, (item) => {
      const change = text(item.change)
      const path = text(item.displayPath) ?? text(item.path) ?? text(item.id)
      const counts = [
        hasNumber(item.additions) && item.additions > 0 ? `+${item.additions}` : null,
        hasNumber(item.deletions) && item.deletions > 0 ? `−${item.deletions}` : null,
      ].filter(Boolean)
      return [
        h(
          'div',
          { className: 'pharos-rp-item-head' },
          h('span', { className: 'pharos-rp-path' }, path),
          statusBadge(change),
          item.binary === true ? badge('binary', 'is-muted') : null,
          item.oversized === true ? badge('oversized', 'is-warn') : null,
          counts.length > 0 ? h('span', { className: 'pharos-rp-counts' }, counts.join(' ')) : null,
        ),
        text(item.contentUrl) !== null
          ? h('div', { className: 'pharos-rp-note pharos-rp-path' }, text(item.contentUrl))
          : null,
        // Real diff body only for artifacts that report one (`?as=diff`).
        item.hasDiff === true
          ? h(ArtifactDiff, { key: `diff:${String(item.id ?? '')}`, sessionId, artifact: item })
          : null,
      ]
    }),
    payload.truncated === true
      ? h('div', { className: 'pharos-rp-note' }, 'Artifact list truncated by the backend')
      : null,
  )
}

function renderPlan(payload) {
  const entries = Array.isArray(payload.entries) ? payload.entries : []
  return panelBody(
    'pharos:plan',
    panelHead('Plan', [
      payload.active === true ? badge('active', 'is-success') : null,
      payload.pending === true ? badge('pending', 'is-warn') : null,
    ]),
    list(entries, (entry) => [
      h(
        'div',
        { className: 'pharos-rp-item-head' },
        statusBadge(entry.status),
        h('span', { className: 'pharos-rp-step' }, text(entry.step)),
      ),
      text(entry.explanation) !== null ? h('div', { className: 'pharos-rp-note' }, text(entry.explanation)) : null,
    ]),
    hasText(payload.document) ? preBlock(payload.document, 'is-document') : null,
  )
}

function renderTodos(payload) {
  const items = Array.isArray(payload.items) ? payload.items : []
  const done = items.filter((item) => item?.status === 'completed').length
  return panelBody(
    'pharos:todos',
    panelHead('Todos', [badge(`${done}/${items.length}`, 'is-muted')]),
    list(items, (item) => [
      h(
        'div',
        { className: 'pharos-rp-item-head' },
        statusBadge(item.status),
        h('span', { className: 'pharos-rp-step' }, text(item.text)),
        text(item.priority) !== null ? badge(item.priority, 'is-muted') : null,
      ),
    ]),
  )
}

function renderGoal(payload) {
  const goal = isRecord(payload.goal) ? payload.goal : null
  const rounds =
    hasNumber(payload.roundsStarted) || hasNumber(payload.maxRounds)
      ? `${payload.roundsStarted ?? 0}${hasNumber(payload.maxRounds) ? ` / ${payload.maxRounds}` : ''} rounds`
      : null
  return panelBody(
    'pharos:goal',
    panelHead('Goal', [statusBadge(goal?.status ?? payload.phase)]),
    row('Objective', text(goal?.objective)),
    row('Phase', text(payload.phase)),
    row('Rounds', rounds),
    hasText(payload.blockedReason) ? row('Blocked', text(payload.blockedReason)) : null,
  )
}

function renderUsage(payload) {
  const window = hasNumber(payload.contextWindow) ? payload.contextWindow : null
  const used = hasNumber(payload.usedTokens) ? payload.usedTokens : null
  const breakdown = Array.isArray(payload.breakdown) ? payload.breakdown : []
  return panelBody(
    'pharos:usage',
    panelHead('Context usage', [
      payload.usageSource !== undefined ? badge(String(payload.usageSource), 'is-muted') : null,
    ]),
    used !== null && window !== null
      ? h(
          'div',
          { className: 'pharos-rp-usage' },
          h('div', { className: 'pharos-rp-counts' }, `${used.toLocaleString('en-US')} / ${window.toLocaleString('en-US')} tokens`),
          bar(window > 0 ? used / window : 0),
        )
      : row('Context window', window !== null ? window.toLocaleString('en-US') : null),
    row('Used', used !== null ? used.toLocaleString('en-US') : null),
    row('Input', hasNumber(payload.inputTokens) ? payload.inputTokens.toLocaleString('en-US') : null),
    row('Output', hasNumber(payload.outputTokens) ? payload.outputTokens.toLocaleString('en-US') : null),
    row('Cached', hasNumber(payload.cachedInputTokens) ? payload.cachedInputTokens.toLocaleString('en-US') : null),
    row('Reasoning', hasNumber(payload.reasoningTokens) ? payload.reasoningTokens.toLocaleString('en-US') : null),
    breakdown.length > 0
      ? h(
          'div',
          { className: 'pharos-rp-breakdown' },
          ...breakdown.map((part, index) =>
            h(
              'div',
              { className: 'pharos-rp-row', key: `${String(part?.label ?? index)}` },
              h('span', { className: 'pharos-rp-label' }, text(part?.label)),
              h(
                'span',
                { className: 'pharos-rp-value' },
                hasNumber(part?.tokens) ? part.tokens.toLocaleString('en-US') : '',
              ),
            ),
          ),
        )
      : null,
  )
}

function renderCost(payload) {
  const currency = hasText(payload.currency) ? payload.currency : 'USD'
  const quota = Array.isArray(payload.quota) ? payload.quota : []
  const turnCosts = Array.isArray(payload.turnCosts) ? payload.turnCosts : []
  return panelBody(
    'pharos:cost',
    panelHead('Cost', [
      payload.costSource !== undefined ? badge(String(payload.costSource), 'is-muted') : null,
      payload.estimated === true ? badge('estimated', 'is-warn') : null,
    ]),
    // USD only when the vendor reported it; tokens are never converted.
    hasNumber(payload.totalUsd) ? row('Total', `${payload.totalUsd} ${currency}`) : null,
    hasText(payload.creditsBalance) ? row('Credits', text(payload.creditsBalance)) : null,
    list(quota, (window) => [
      h(
        'div',
        { className: 'pharos-rp-item-head' },
        h('span', { className: 'pharos-rp-label' }, text(window?.label) ?? 'quota'),
        hasNumber(window?.usedPercent) ? h('span', { className: 'pharos-rp-counts' }, `${window.usedPercent}%`) : null,
      ),
      hasNumber(window?.usedPercent) ? bar(window.usedPercent / 100) : null,
      window?.resetsAt !== undefined && window?.resetsAt !== null
        ? h('div', { className: 'pharos-rp-note' }, `resets ${String(window.resetsAt)}`)
        : null,
      hasNumber(window?.windowMinutes)
        ? h('div', { className: 'pharos-rp-note' }, `${window.windowMinutes} min window`)
        : null,
    ]),
    turnCosts.length > 0
      ? h(
          'div',
          { className: 'pharos-rp-breakdown' },
          ...turnCosts.map((turn, index) =>
            h(
              'div',
              { className: 'pharos-rp-row', key: `${String(turn?.turnId ?? index)}` },
              h('span', { className: 'pharos-rp-label' }, `Turn ${String(turn?.turnId ?? index + 1)}`),
              h(
                'span',
                { className: 'pharos-rp-value' },
                [
                  hasNumber(turn?.usd) ? `${turn.usd} ${currency}` : null,
                  hasNumber(turn?.tokens) ? `${turn.tokens.toLocaleString('en-US')} tokens` : null,
                ]
                  .filter(Boolean)
                  .join(' · '),
              ),
            ),
          ),
        )
      : null,
  )
}

function renderModel(payload) {
  const models = Array.isArray(payload.availableModels) ? payload.availableModels : []
  const modes = Array.isArray(payload.availableModes) ? payload.availableModes : []
  return panelBody(
    'pharos:model',
    panelHead('Model'),
    row('Provider', text(payload.provider)),
    row('Model', text(payload.model)),
    row('Mode', text(payload.mode)),
    row('Reasoning', text(payload.reasoningEffort)),
    models.length > 0 ? row('Available models', models.map(String).join(', ')) : null,
    modes.length > 0 ? row('Available modes', modes.map(String).join(', ')) : null,
  )
}

function renderMcp(payload) {
  const servers = Array.isArray(payload.servers) ? payload.servers : []
  return panelBody(
    'pharos:mcp',
    panelHead('MCP servers', [badge(String(servers.length), 'is-muted')]),
    list(servers, (server) => {
      const tools = Array.isArray(server?.tools) ? server.tools : []
      const resources = Array.isArray(server?.resources) ? server.resources : []
      return [
        h(
          'div',
          { className: 'pharos-rp-item-head' },
          h('span', { className: 'pharos-rp-path' }, text(server?.name)),
          statusBadge(server?.status),
          text(server?.transport) !== null ? badge(server.transport, 'is-muted') : null,
        ),
        text(server?.serverName) !== null || text(server?.serverVersion) !== null
          ? h(
              'div',
              { className: 'pharos-rp-note' },
              [text(server?.serverName), text(server?.serverVersion)].filter(Boolean).join(' '),
            )
          : null,
        tools.length > 0 ? h('div', { className: 'pharos-rp-note' }, `tools: ${tools.map(String).join(', ')}`) : null,
        resources.length > 0
          ? h('div', { className: 'pharos-rp-note' }, `resources: ${resources.map(String).join(', ')}`)
          : null,
        text(server?.error) !== null ? h('div', { className: 'pharos-rp-note is-error' }, text(server.error)) : null,
      ]
    }),
  )
}

function renderSubagents(payload) {
  const tasks = Array.isArray(payload.tasks) ? payload.tasks : []
  return panelBody(
    'pharos:subagents',
    panelHead('Subagents', [badge(String(tasks.length), 'is-muted')]),
    list(tasks, (task) => [
      h(
        'div',
        { className: 'pharos-rp-item-head' },
        h('span', { className: 'pharos-rp-path' }, text(task?.name) ?? text(task?.id)),
        statusBadge(task?.status),
        text(task?.role) !== null ? badge(task.role, 'is-muted') : null,
      ),
      text(task?.summary) !== null ? h('div', { className: 'pharos-rp-note' }, text(task.summary)) : null,
      text(task?.startedAt) !== null || text(task?.completedAt) !== null
        ? h(
            'div',
            { className: 'pharos-rp-note' },
            [text(task?.startedAt), text(task?.completedAt)].filter(Boolean).join(' → '),
          )
        : null,
    ]),
  )
}

function renderStatus(payload) {
  const turn = isRecord(payload.turn) ? payload.turn : null
  return panelBody(
    'pharos:status',
    panelHead('Session status', [
      statusBadge(payload.activity),
      payload.running === true ? badge('running', 'is-warn') : null,
    ]),
    row('Agent', text(payload.agent)),
    row('Title', text(payload.displayTitle) ?? text(payload.title)),
    row('Working directory', text(payload.cwd)),
    row('Host', text(payload.host)),
    turn !== null
      ? row(
          'Turn',
          [
            hasNumber(turn.turnNumber) ? `#${turn.turnNumber}` : null,
            hasNumber(turn.step) ? `step ${turn.step}` : null,
            text(turn.status),
          ],
        )
      : null,
    hasText(payload.attention) ? row('Attention', text(payload.attention)) : null,
    hasText(payload.lastError) ? row('Last error', text(payload.lastError)) : null,
  )
}

function useGatewayObjectUrl(sessionId, imageId) {
  const [source, setSource] = useState(null)
  useEffect(() => {
    if (typeof imageId !== 'string' || imageId === '') {
      setSource(null)
      return undefined
    }
    const api = runtime.gateway?.api
    if (typeof api?.image !== 'function') {
      setSource(null)
      return undefined
    }
    let cancelled = false
    let url = null
    Promise.resolve()
      .then(() => api.image(sessionId, imageId))
      .then((answer) => {
        if (cancelled || answer === null || answer === undefined || answer.bytes === undefined) return
        const blob = new Blob([answer.bytes], { type: answer.contentType ?? 'application/octet-stream' })
        url = URL.createObjectURL(blob)
        setSource(url)
      })
      .catch(() => {
        if (!cancelled) setSource(null)
      })
    return () => {
      cancelled = true
      if (url !== null) URL.revokeObjectURL(url)
    }
  }, [sessionId, imageId])
  return source
}

function ImageItem({ sessionId, item }) {
  const imageId = text(item?.id)
  const url = useGatewayObjectUrl(sessionId, imageId)
  const hasFetcher = typeof runtime.gateway?.api?.image === 'function'
  return h(
    'div',
    { className: 'pharos-rp-image-wrap' },
    url !== null
      ? h('img', {
          className: 'pharos-rp-image',
          src: url,
          alt: text(item?.name) ?? text(item?.id) ?? 'image',
          loading: 'lazy',
        })
      : h(
          'div',
          { className: 'pharos-rp-note' },
          hasFetcher ? 'Loading image…' : 'Image bytes are not available',
        ),
    h(
      'div',
      { className: 'pharos-rp-note' },
      [
        text(item?.name),
        text(item?.mime),
        hasNumber(item?.width) && hasNumber(item?.height) ? `${item.width}×${item.height}` : null,
        text(item?.source) !== null ? `source: ${text(item.source)}` : null,
      ]
        .filter(Boolean)
        .join(' · '),
    ),
  )
}

function renderImages(payload, surface, sessionId) {
  const items = Array.isArray(payload.items) ? payload.items : []
  return panelBody(
    'pharos:images',
    panelHead('Images', [badge(String(items.length), 'is-muted')]),
    list(items, (item) => [h(ImageItem, { key: String(item?.id ?? ''), sessionId, item })]),
  )
}

function renderPreview(payload) {
  return panelBody(
    'pharos:preview',
    panelHead('Preview', [statusBadge(payload.status)]),
    row('Kind', text(payload.kind)),
    row('Title', text(payload.title)),
    row('Path', text(payload.path)),
    row('URL', text(payload.url)),
  )
}

function renderSection(kind, payload, surface, sessionId) {
  switch (kind) {
    case 'pharos:git':
      return renderGit(payload)
    case 'pharos:artifacts':
      return renderArtifacts(payload, surface, sessionId)
    case 'pharos:plan':
      return renderPlan(payload)
    case 'pharos:todos':
      return renderTodos(payload)
    case 'pharos:goal':
      return renderGoal(payload)
    case 'pharos:usage':
      return renderUsage(payload)
    case 'pharos:cost':
      return renderCost(payload)
    case 'pharos:model':
      return renderModel(payload)
    case 'pharos:mcp':
      return renderMcp(payload)
    case 'pharos:subagents':
      return renderSubagents(payload)
    case 'pharos:status':
      return renderStatus(payload)
    case 'pharos:images':
      return renderImages(payload, surface, sessionId)
    case 'pharos:preview':
      return renderPreview(payload)
    default:
      return null
  }
}

function PharosTabBody(props) {
  const sessionId = typeof props?.sessionId === 'string' ? props.sessionId : null
  const kind = props?.pharosKind
  const snapshot = useSyncExternalStore(
    subscribe,
    () => snapshotFor(sessionId),
    () => snapshotFor(sessionId),
  )
  useEffect(() => {
    if (sessionId !== null) void ensureSurface(sessionId)
  }, [sessionId])
  if (kind === undefined || sessionId === null) return null
  const surface = snapshot.surface
  if (surface === null) return null
  const section = TAB_SECTION[kind]
  if (section === undefined) return null
  const payload = sectionOf(surface, section)
  if (payload === null || !hasData(surface, section)) return null
  return renderSection(kind, payload, surface, sessionId)
}

function makeBody(kind) {
  const Body = (props) => h(PharosTabBody, { ...props, pharosKind: kind })
  Body.displayName = `PharosRightPanel(${kind})`
  return Body
}

/** Tab-chip text, from real data where the kind has a natural short identity. */
function tabTitle(kind) {
  const active = runtime.activeSessionId
  const surface = active === null ? null : (runtime.surfaces.get(active) ?? null)
  const payload = surface === null ? null : sectionOf(surface, TAB_SECTION[kind] ?? '')
  if (kind === 'pharos:git' && isRecord(payload) && hasText(payload.branch)) return `Git: ${payload.branch}`
  if (kind === 'pharos:artifacts' && isRecord(payload) && Array.isArray(payload.items) && payload.items.length > 0) {
    return `Artifacts (${payload.items.length})`
  }
  if (kind === 'pharos:todos' && isRecord(payload) && Array.isArray(payload.items) && payload.items.length > 0) {
    const done = payload.items.filter((item) => item?.status === 'completed').length
    return `Todos (${done}/${payload.items.length})`
  }
  const definition = TAB_DEFINITIONS.find((candidate) => candidate.kind === kind)
  return definition?.label ?? kind
}

/* ------------------------------------------------------------------------------------------- *
 * Registration + install
 * ------------------------------------------------------------------------------------------- */

function safeDispose(disposer) {
  if (disposer === null || disposer === undefined) return
  try {
    if (typeof disposer === 'function') disposer()
    else if (typeof disposer.dispose === 'function') disposer.dispose()
  } catch {
    // teardown races are not actionable
  }
}

/** Run `setup` inside the client's effect scope when available. */
function ownEffect(ctx, setup) {
  if (ctx !== null && ctx !== undefined && typeof ctx.effect === 'function') {
    try {
      return ctx.effect(setup)
    } catch (error) {
      warnOnce('effect', 'ctx.effect rejected a registration, registering directly', error)
    }
  }
  try {
    const result = setup()
    return typeof result === 'function' || (result !== null && typeof result?.dispose === 'function') ? result : null
  } catch (error) {
    warnOnce('register', 'right-panel registration failed', error)
    return null
  }
}

function registerTabType(def) {
  const registry = runtime.ctx?.sidebarRightTabs
  if (registry === null || registry === undefined || typeof registry.register !== 'function') {
    warnOnce('registry', 'ctx.sidebarRightTabs is unavailable; extension tabs not registered')
    return null
  }
  return ownEffect(runtime.ctx, () =>
    registry.register({
      id: `pharos/${def.kind}`,
      kind: def.kind,
      title: () => tabTitle(def.kind),
    }),
  )
}

function registerTabBody(def) {
  const slots = runtime.ctx?.slots
  if (slots === null || slots === undefined) {
    warnOnce('slots', 'ctx.slots is unavailable; extension tab bodies not registered')
    return null
  }
  const id = `pharos/${def.kind}`
  const body = makeBody(def.kind)
  const register = () => {
    if (typeof slots.register !== 'function') throw new Error('ctx.slots.register is unavailable')
    return slots.register({ name: 'sidebar.right.pane.tab', key: id }, body)
  }
  return ownEffect(runtime.ctx, () => {
    if (typeof slots.inject === 'function') {
      return slots.inject('sidebar.right.pane.tab', register)
    }
    return register()
  })
}

function installContextListeners() {
  const mounted = runtime.ctx?.sidebarRight?.mounted
  if (mounted !== undefined && mounted !== null && typeof mounted.subscribe === 'function') {
    const update = () => setActiveSession(readMountedSession())
    try {
      const dispose = mounted.subscribe(update)
      runtime.disposers.push(() => safeDispose(dispose))
    } catch (error) {
      warnOnce('mounted', 'ctx.sidebarRight.mounted is not observable', error)
    }
    update()
  }
  if (typeof runtime.gateway?.onSurface === 'function') {
    try {
      const dispose = runtime.gateway.onSurface(onSurfaceChanged)
      runtime.disposers.push(() => safeDispose(dispose))
    } catch (error) {
      warnOnce('onSurface', 'gateway.onSurface failed', error)
    }
  }
  setActiveSession(readMountedSession())
  // Cheap ticker: keeps the evidence attributes, the panel width variable and
  // the auto-open retry in sync with the stock client's own (unobservable)
  // frame/animation state. 250ms is invisible to the user.
  runtime.timer = globalThis.setInterval(() => {
    const active = readMountedSession()
    if (active !== runtime.activeSessionId) setActiveSession(active)
    else syncEvidence()
    if (runtime.activeSessionId !== null) {
      maybeAutoOpen(runtime.activeSessionId)
      queueAutoOpen(runtime.activeSessionId)
    }
  }, 250)
  runtime.disposers.push(() => globalThis.clearInterval(runtime.timer))
}

function buildApi() {
  return {
    get activeSessionId() {
      return runtime.activeSessionId
    },
    plan(sessionId) {
      const id = typeof sessionId === 'string' ? sessionId : runtime.activeSessionId
      if (id === null || id === undefined) return []
      return [...(runtime.plans.get(id) ?? [])]
    },
    async openAll(sessionId) {
      const id = typeof sessionId === 'string' ? sessionId : runtime.activeSessionId
      if (id === null || id === undefined) return []
      await ensureSurface(id)
      const kinds = (runtime.plans.get(id) ?? []).map((tab) => kindOf(tab)).filter(Boolean)
      const sidebar = sidebarRight()
      // `multiple: true` kinds (the stock terminal) mint a new instance per open,
      // so `openAll` is idempotent: a kind already open in the Session is skipped.
      const existing = new Set(tabsInSession(id).map((tab) => tab?.kind))
      const opened = []
      for (const kind of kinds) {
        if (existing.has(kind)) continue
        try {
          sidebar?.openTab?.(kind)
          opened.push(kind)
          existing.add(kind)
        } catch (error) {
          warnOnce(`openAll:${id}`, `openTab(${kind}) failed`, error)
        }
      }
      syncEvidence()
      return opened
    },
    closeAll() {
      const id = runtime.activeSessionId
      const sidebar = sidebarRight()
      if (id === null || sidebar === null) return []
      const closed = []
      for (const tab of tabsInSession(id)) {
        if (tab?.kind === 'guide') continue
        try {
          sidebar?.close?.(tab.id)
          closed.push(tab.kind)
        } catch {
          // already gone
        }
      }
      // The stock sole-docked-tab rule collapses the column with its last tab;
      // no explicit toggle here (that would re-expand an already collapsed rail).
      syncEvidence()
      return closed
    },
    state() {
      const active = runtime.activeSessionId
      const tabs = active === null ? [] : (runtime.plans.get(active) ?? [])
      return {
        installed: runtime.installed,
        activeSessionId: active,
        mounted: readMountedSession(),
        disabled: runtime.disabled,
        expanded: panelExpanded(),
        rightPanel: rightPanelStateAttribute(panelExpanded()),
        tabs: tabs.map((tab) => kindOf(tab)).filter(Boolean),
        autoOpen: active !== null && runtime.autoOpened.has(active) ? autoOpenPlan(tabs) : [],
        shown: shownSections(tabs),
        hidden: hiddenSections(tabs),
        sections: sectionsContract(tabs),
        surfaces: [...runtime.surfaces.keys()],
      }
    },
    sections() {
      const active = runtime.activeSessionId
      return sectionsContract(active === null ? [] : (runtime.plans.get(active) ?? []))
    },
    async refresh(sessionId) {
      const id = typeof sessionId === 'string' ? sessionId : runtime.activeSessionId
      if (id === null || id === undefined) return null
      runtime.surfaces.delete(id)
      runtime.plans.delete(id)
      return ensureSurface(id, { force: true })
    },
    /** Test/evidence hook: inject a raw surface as if the Host had published it. */
    __setSurface(sessionId, surface) {
      if (typeof sessionId !== 'string') return
      runtime.surfaces.set(sessionId, surface ?? null)
      runtime.plans.set(sessionId, planForSurface(sessionId, surface ?? null))
      publishSurface(sessionId)
      if (sessionId === runtime.activeSessionId) {
        syncEvidence()
        maybeAutoOpen(sessionId)
        queueAutoOpen(sessionId)
      }
    },
    install() {
      return installPharosRightPanel()
    },
  }
}

/**
 * Install the Pharos right panel on a booted dsh web app.
 *
 * Call once, after `app.run()` resolves (the client's services are active then).
 * Idempotent; returns the controller/evidence API (also assigned to
 * `globalThis.__pharosRightPanel`).
 *
 * @param app - the booted `AppWebEntry`; `app.ctx` is the Cordis root context.
 * @returns the `globalThis.__pharosRightPanel` surface.
 */
export function installPharosRightPanel(app) {
  if (runtime.installed) return globalThis.__pharosRightPanel
  runtime.installed = true
  runtime.ctx = app?.ctx ?? globalThis.__pharosDshApp?.ctx ?? null
  runtime.gateway = globalThis.__pharosHostGateway ?? null
  runtime.disabled = rightPanelDisabled(globalThis.location?.search ?? '')
  const api = buildApi()
  globalThis.__pharosRightPanel = api
  if (runtime.ctx === null) {
    warnOnce('ctx', 'installPharosRightPanel ran without an app context')
    return api
  }
  for (const definition of TAB_DEFINITIONS) {
    const typeDisposer = registerTabType(definition)
    if (typeDisposer !== null) runtime.disposers.push(() => safeDispose(typeDisposer))
    const bodyDisposer = registerTabBody(definition)
    if (bodyDisposer !== null) runtime.disposers.push(() => safeDispose(bodyDisposer))
  }
  installContextListeners()
  syncEvidence()
  console.info(
    `[pharos] right panel installed: ${TAB_DEFINITIONS.length} extension tab kinds, auto-open ${runtime.disabled ? 'disabled' : 'enabled'}`,
  )
  return api
}

/** Dispose the panel (tests / hot reload); leaves the stock chrome alone. */
export function disposePharosRightPanel() {
  for (const dispose of runtime.disposers.splice(0)) safeDispose(dispose)
  if (runtime.timer !== null) globalThis.clearInterval?.(runtime.timer)
  runtime.timer = null
  runtime.listeners.clear()
  runtime.installed = false
  runtime.ctx = null
  runtime.gateway = null
  runtime.activeSessionId = null
  runtime.surfaces.clear()
  runtime.plans.clear()
  runtime.snapshots.clear()
  runtime.autoOpened.clear()
  runtime.autoPending.clear()
}
