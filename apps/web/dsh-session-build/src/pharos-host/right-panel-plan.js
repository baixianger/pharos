/**
 * Pure right-panel plan, capability-gating, and section-data predicates.
 *
 * Extracted from `pharos-right-panel.js` so `Tests/WebCanvas/right-panel.test.mjs`
 * and other Node checks can import and exercise these helpers without pulling in
 * `react` or DOM APIs. Keep this module dependency-free (zero imports).
 */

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

export function isRecord(value) {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

export function listLength(value) {
  return Array.isArray(value) ? value.length : 0
}

export function hasText(value) {
  return typeof value === 'string' && value.trim() !== ''
}

export function hasNumber(value) {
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

export function kindOf(tab) {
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
