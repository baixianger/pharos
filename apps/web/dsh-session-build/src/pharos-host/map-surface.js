/**
 * Pharos Phase-2 session surface → dsh right-panel wire shapes (data only).
 *
 * The vendored dsh right panel (sidebar files / terminal / document preview and
 * the projection-driven docks) is fed by typed Host Remote methods
 * (`workspaceFiles/*`, `terminal/*`, `session/projections`, …). This module is
 * the pure mapping layer between the Phase-2 `SessionSurface` payloads
 * (`pharos_protocol::session_surface`) and those wire shapes. It performs no
 * fetch, touches no DOM and invents nothing:
 *
 *  - a section is visible only when its capability is `supported`/`derived`
 *    **and** the payload carries real data (the Phase-2 honesty rule);
 *  - file content/stat/readBytes resolve *only* artifact paths (the surface has
 *    no generic filesystem read route) — everything else is answered by the
 *    gateway with an honest `workspace-file/not-found`;
 *  - terminal info/attach map the real retained surface streams
 *    (`terminal.sessions` / `terminal.recentCommands`); Pharos has no PTY
 *    control, so frames are read-only output bytes and nothing is faked;
 *  - cost appears only from `cost.totalUsd`/vendor fields, never tokens→USD;
 *  - every projection value maps a real vendor field; a key is omitted when the
 *    surface carries no data for it so the 3b usage-derived value stays.
 *
 * Reference contracts: `@deepseek-ai/dsh-api-workspace-files/lib/types`,
 * `@deepseek-ai/dsh-api-terminal-controller/lib/types`,
 * `@deepseek-ai/dsh-api-session-controller/lib/types` (projection wire views),
 * `pharos_protocol::session_surface` + `pharos_api` (`FileTreePage`).
 */

/** Canonical surface section order (contract §5.3 / `SurfaceSectionKind`). */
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

/** dsh Host terminal limits are host-owned config, not session data. */
const TERMINAL_LIMITS = {
  maxInputBytes: 65536,
  maxBufferedBytes: 2097152,
  maxCols: 500,
  maxRows: 200,
  scrollback: 1000,
}

/** dsh workspace read page defaults (`workspace-files` config defaults). */
const DEFAULT_MAX_LINES = 2000
const DEFAULT_MAX_BYTES = 8 * 1024 * 1024

/** dsh TodoItem lifecycle vocabulary. */
const TODO_STATUS = {
  pending: 'pending',
  inProgress: 'in_progress',
  completed: 'completed',
}

/** dsh GoalPhase vocabulary. */
const GOAL_PHASES = new Set(['active', 'paused', 'blocked', 'complete'])

function isRecord(value) {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function stringOf(value) {
  return typeof value === 'string' ? value : ''
}

function finiteNumber(value) {
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined
}

function normalizePath(path) {
  return stringOf(path).replace(/\\/g, '/')
}

function trimTrailingSlash(path) {
  return path.replace(/\/+$/, '')
}

function basename(path) {
  const normalized = trimTrailingSlash(normalizePath(path))
  const index = normalized.lastIndexOf('/')
  return index === -1 ? normalized : normalized.slice(index + 1)
}

function surfaceSections(surface) {
  return isRecord(surface?.sections) ? surface.sections : {}
}

/** Capability entry for one section, or null. */
function capabilityOf(surface, name) {
  const capabilities = Array.isArray(surface?.capabilities) ? surface.capabilities : []
  for (const entry of capabilities) {
    if (isRecord(entry) && entry.section === name) return entry
  }
  return null
}

/** Phase-2 visibility: capability `supported`|`derived` only. */
function capabilityVisible(surface, name) {
  const capability = capabilityOf(surface, name)
  return capability !== null && (capability.capability === 'supported' || capability.capability === 'derived')
}

/** Real workspace root the tree is rooted at (projectTree cwd, else first root). */
export function projectRoot(surface) {
  const tree = surfaceSections(surface).projectTree
  if (!isRecord(tree)) return ''
  const cwd = stringOf(tree.cwd)
  if (cwd !== '') return trimTrailingSlash(normalizePath(cwd))
  const roots = Array.isArray(tree.roots) ? tree.roots : []
  for (const root of roots) {
    const value = trimTrailingSlash(normalizePath(root))
    if (value !== '') return value
  }
  return ''
}

/** Resolve a dsh workspace file path (absolute or root-relative) to absolute. */
export function resolveWorkspacePath(surface, path) {
  const value = normalizePath(path)
  if (value === '') return ''
  if (value.startsWith('/') || /^[A-Za-z]:\//.test(value) || value.startsWith('//')) return value
  const root = projectRoot(surface)
  if (root === '') return value
  return `${root}/${value.replace(/^\.\//, '')}`
}

/** True when a section payload carries real, non-empty data. */
export function hasData(surface, name) {
  if (!isRecord(surface) || !capabilityVisible(surface, name)) return false
  const payload = surfaceSections(surface)[name]
  if (!isRecord(payload)) return false
  switch (name) {
    case 'terminal': {
      const sessions = Array.isArray(payload.sessions) ? payload.sessions : []
      const commands = Array.isArray(payload.recentCommands) ? payload.recentCommands : []
      return sessions.length > 0 || commands.length > 0
    }
    case 'projectTree': {
      const roots = Array.isArray(payload.roots) ? payload.roots : []
      return stringOf(payload.cwd) !== '' || roots.length > 0 || stringOf(payload.worktree) !== ''
    }
    case 'git':
      return (
        payload.isRepo === true ||
        stringOf(payload.worktree) !== '' ||
        stringOf(payload.branch) !== '' ||
        stringOf(payload.upstream) !== '' ||
        stringOf(payload.statusPorcelain) !== '' ||
        (finiteNumber(payload.changed) ?? 0) > 0 ||
        (finiteNumber(payload.staged) ?? 0) > 0 ||
        (finiteNumber(payload.untracked) ?? 0) > 0
      )
    case 'artifacts': {
      const items = Array.isArray(payload.items) ? payload.items : []
      return items.length > 0 || (finiteNumber(payload.totalAdditions) ?? 0) > 0 || (finiteNumber(payload.totalDeletions) ?? 0) > 0
    }
    case 'images':
    case 'documents':
      return Array.isArray(payload.items) && payload.items.length > 0
    case 'plan': {
      const entries = Array.isArray(payload.entries) ? payload.entries : []
      return payload.active === true || payload.pending === true || entries.length > 0 || isRecord(payload.document)
    }
    case 'todos':
      return Array.isArray(payload.items) && payload.items.length > 0
    case 'goal':
      // Only a real current-goal object is data; a phase string alone means the
      // section has no current goal (dsh's projection would be null).
      return isRecord(payload.goal)
    case 'contextUsage':
      return (
        finiteNumber(payload.contextWindow) !== undefined ||
        finiteNumber(payload.usedTokens) !== undefined ||
        finiteNumber(payload.inputTokens) !== undefined ||
        finiteNumber(payload.outputTokens) !== undefined ||
        finiteNumber(payload.cachedInputTokens) !== undefined ||
        finiteNumber(payload.cacheReadTokens) !== undefined ||
        finiteNumber(payload.cacheWriteTokens) !== undefined ||
        finiteNumber(payload.reasoningTokens) !== undefined ||
        (Array.isArray(payload.breakdown) && payload.breakdown.length > 0)
      )
    case 'cost':
      // A vendor-reported zero is real data; tokens alone are never cost.
      return (
        finiteNumber(payload.totalUsd) !== undefined ||
        stringOf(payload.creditsBalance) !== '' ||
        (Array.isArray(payload.quota) && payload.quota.length > 0) ||
        (Array.isArray(payload.turnCosts) &&
          payload.turnCosts.some((turn) => finiteNumber(turn?.usd) !== undefined))
      )
    case 'model':
      return (
        stringOf(payload.model) !== '' ||
        stringOf(payload.provider) !== '' ||
        stringOf(payload.mode) !== '' ||
        stringOf(payload.reasoningEffort) !== '' ||
        (Array.isArray(payload.availableModels) && payload.availableModels.length > 0) ||
        (Array.isArray(payload.availableModes) && payload.availableModes.length > 0)
      )
    case 'mcpServers':
      return Array.isArray(payload.servers) && payload.servers.length > 0
    case 'subagents':
      return Array.isArray(payload.tasks) && payload.tasks.length > 0
    case 'preview':
      return stringOf(payload.kind) !== '' && stringOf(payload.status) !== ''
    case 'sessionStatus':
      return (
        stringOf(payload.activity) !== '' ||
        stringOf(payload.title) !== '' ||
        stringOf(payload.displayTitle) !== '' ||
        stringOf(payload.attention) !== '' ||
        stringOf(payload.lastError) !== '' ||
        payload.running === true ||
        isRecord(payload.turn)
      )
    case 'chrome':
      return (Array.isArray(payload.tabs) && payload.tabs.length > 0) || (Array.isArray(payload.presentations) && payload.presentations.length > 0)
    default:
      return Object.keys(payload).length > 0
  }
}

/** Section names visible per Phase-2 honesty rules, in contract order. */
export function visibleSections(surface) {
  if (!isRecord(surface)) return []
  return SURFACE_SECTION_ORDER.filter((name) => hasData(surface, name))
}

/** Payload of a visible section, or null for a hidden/absent one. */
export function sectionOf(surface, name) {
  if (!hasData(surface, name)) return null
  const payload = surfaceSections(surface)[name]
  return isRecord(payload) ? payload : null
}

/** Tab labels for the capability-gated right panel. */
const TAB_LABELS = {
  terminal: 'Terminal',
  files: 'Files',
  'pharos:git': 'Git',
  'pharos:artifacts': 'Artifacts',
  'pharos:plan': 'Plan',
  'pharos:todos': 'Todos',
  'pharos:goal': 'Goal',
  'pharos:usage': 'Usage',
  'pharos:cost': 'Cost',
  'pharos:model': 'Model',
  'pharos:mcp': 'MCP',
  'pharos:subagents': 'Subagents',
  'pharos:status': 'Status',
  'pharos:images': 'Images',
  'pharos:preview': 'Preview',
}

/** R2.5 priority order: kind → surface section that justifies it. */
const TAB_SECTIONS = [
  ['terminal', 'terminal'],
  ['files', 'projectTree'],
  ['pharos:git', 'git'],
  ['pharos:artifacts', 'artifacts'],
  ['pharos:plan', 'plan'],
  ['pharos:todos', 'todos'],
  ['pharos:goal', 'goal'],
  ['pharos:usage', 'contextUsage'],
  ['pharos:cost', 'cost'],
  ['pharos:model', 'model'],
  ['pharos:mcp', 'mcpServers'],
  ['pharos:subagents', 'subagents'],
  ['pharos:status', 'sessionStatus'],
  ['pharos:images', 'images'],
  ['pharos:preview', 'preview'],
]

/**
 * R2.5 ordered tab plan for the capability-gated panel.
 * Only tabs backed by a visible section with real data are listed.
 *
 * @returns {{kind:string,label:string,priority:number,source:string}[]}
 */
export function rightPanelTabs(surface) {
  const tabs = []
  TAB_SECTIONS.forEach(([kind, section], index) => {
    if (!hasData(surface, section)) return
    const capability = capabilityOf(surface, section)
    tabs.push({
      kind,
      label: TAB_LABELS[kind] ?? kind,
      priority: index + 1,
      source: stringOf(capability?.source) || stringOf(surface?.adapterKind),
    })
  })
  return tabs
}

/**
 * `workspaceFiles/list` result from a surface snapshot + one `FileTreePage`.
 *
 * dsh wants `{path: <root-relative dir, '' at root>, entries:[{name,type,size?}], truncated}`
 * while the Phase-2 page speaks absolute paths (`dir|file|symlink`).
 *
 * @param surface SessionSurface (may be null → honest empty listing).
 * @param requestedPath absolute directory that was requested.
 * @param pharosTreePage Phase-2 `FileTreePage` or null.
 */
export function fileListing(surface, requestedPath, pharosTreePage) {
  const root = projectRoot(surface)
  const pagePath = trimTrailingSlash(normalizePath(pharosTreePage?.path ?? requestedPath ?? ''))
  let relative = pagePath
  if (root !== '') {
    if (pagePath === root) relative = ''
    else if (pagePath.startsWith(`${root}/`)) relative = pagePath.slice(root.length + 1)
  }
  const entries = Array.isArray(pharosTreePage?.entries) ? pharosTreePage.entries : []
  return {
    path: relative,
    entries: entries
      .filter((entry) => isRecord(entry) && typeof entry.name === 'string')
      .map((entry) => {
        const mapped = { name: entry.name, type: fileEntryType(entry.kind) }
        const size = finiteNumber(entry.size)
        if (size !== undefined) mapped.size = size
        return mapped
      }),
    truncated: pharosTreePage?.truncated === true,
  }
}

/** dsh workspace entry type from a Phase-2 tree node kind. */
function fileEntryType(kind) {
  switch (kind) {
    case 'dir':
    case 'directory':
      return 'directory'
    case 'file':
      return 'file'
    case 'symlink':
      // A symlink is not a promised regular file (dsh read refuses it).
      return 'other'
    default:
      return 'other'
  }
}

/** One artifact item whose real path matches `absolutePath`, or null. */
export function artifactForPath(surface, absolutePath) {
  const artifacts = sectionOf(surface, 'artifacts')
  if (artifacts === null) return null
  const resolved = resolveWorkspacePath(surface, absolutePath)
  const raw = normalizePath(absolutePath)
  for (const item of Array.isArray(artifacts.items) ? artifacts.items : []) {
    if (!isRecord(item) || typeof item.path !== 'string') continue
    const itemPath = normalizePath(item.path)
    const display = normalizePath(item.displayPath)
    if (itemPath === resolved || itemPath === raw) return item
    if (display !== '' && (display === resolved || display === raw)) return item
  }
  return null
}

/** Opaque-but-deterministic freshness token from the deriver's own revision. */
function fileVersion(surface, artifact) {
  const revision = finiteNumber(surface?.revision) ?? 0
  return `pharos-surface-${revision}-${stringOf(artifact?.id)}`
}

/** Absolute path a stat/read reports: the artifact's canonical path. */
function artifactAbsolutePath(surface, absolutePath, artifact) {
  if (isRecord(artifact) && typeof artifact.path === 'string' && artifact.path !== '') {
    return normalizePath(artifact.path)
  }
  return resolveWorkspacePath(surface, absolutePath)
}

/**
 * `WorkspaceFileStat` from a surface artifact. `bytesLen` is the real content
 * length when the content route served bytes (omitted for diff-only artifacts).
 */
export function fileStat(surface, absolutePath, artifact, bytesLen) {
  if (!isRecord(artifact)) return null
  const stat = {
    absolutePath: artifactAbsolutePath(surface, absolutePath, artifact),
    version: fileVersion(surface, artifact),
  }
  const size = finiteNumber(bytesLen)
  if (size !== undefined) stat.bytes = size
  return stat
}

/** Split real file text into dsh line semantics (1-based, `\n` terminated). */
function textLines(text) {
  const source = typeof text === 'string' ? text : ''
  if (source === '') return []
  const lines = source.split('\n')
  // A final "\n" terminates the last line instead of starting an empty one.
  if (lines.length > 1 && lines[lines.length - 1] === '') lines.pop()
  return lines
}

/**
 * `WorkspaceFileText` page from real artifact content bytes decoded as UTF-8.
 * `offset` is 1-based; `limit` is the caller's line cap.
 */
export function fileText(surface, absolutePath, text, offset, limit) {
  if (!isRecord(surface)) return null
  const artifact = artifactForPath(surface, absolutePath)
  const stat = fileStat(surface, absolutePath, artifact, new TextEncoder().encode(typeof text === 'string' ? text : '').byteLength)
  if (stat === null) return null
  const lines = textLines(text)
  const first = Math.max(1, Math.trunc(finiteNumber(offset) ?? 1))
  const cap = Math.max(1, Math.trunc(finiteNumber(limit) ?? DEFAULT_MAX_LINES))
  const page = lines.slice(first - 1, first - 1 + cap)
  return {
    ...stat,
    offset: first,
    text: page.join('\n'),
    lines: page.length,
    eof: first - 1 + page.length >= lines.length,
  }
}

/** Byte cap for one `workspaceFiles/readBytes` window (dsh default). */
export const WORKSPACE_READ_MAX_BYTES = DEFAULT_MAX_BYTES

/**
 * Real retained terminal identities from the surface terminal section.
 *
 * `terminal.sessions` are provider PTY sessions; `terminal.recentCommands` are
 * captured command/job runs with retained output. Both are real streams Pharos
 * can attach read-only. `freshness` orders "newest retained stream" for
 * `terminal/create` (sessions outrank command captures; commands by time).
 *
 * @returns {{info:object, freshness:number}[]}
 */
export function terminalRetainedStreams(surface) {
  const terminal = sectionOf(surface, 'terminal')
  if (terminal === null) return []
  const cwd = projectRoot(surface)
  const streams = []
  let sessionRank = Number.MAX_SAFE_INTEGER
  for (const session of Array.isArray(terminal.sessions) ? terminal.sessions : []) {
    if (!isRecord(session) || typeof session.id !== 'string' || session.id === '') continue
    const shellPath = stringOf(session.shell)
    streams.push({
      info: {
        id: session.id,
        title: stringOf(session.title) || basename(session.cwd) || session.id,
        shell: { path: shellPath, args: [], name: shellPath === '' ? '' : basename(shellPath) },
        cwd: stringOf(session.cwd) || cwd,
        cols: Math.trunc(finiteNumber(session.cols) ?? 80),
        rows: Math.trunc(finiteNumber(session.rows) ?? 24),
        state: terminalState(session.state),
        exitCode: finiteNumber(session.exitCode) ?? null,
      },
      freshness: sessionRank--,
    })
  }
  for (const run of Array.isArray(terminal.recentCommands) ? terminal.recentCommands : []) {
    if (!isRecord(run) || typeof run.id !== 'string' || run.id === '') continue
    const source = stringOf(run.source)
    const completed = Date.parse(stringOf(run.completedAt))
    const started = Date.parse(stringOf(run.startedAt))
    const freshness = Number.isFinite(completed) ? completed : Number.isFinite(started) ? started : 0
    streams.push({
      info: {
        id: run.id,
        title: stringOf(run.command) || run.id,
        // Pharos captured the *command*, not the provider's shell binary: the
        // path stays empty (unknown) and the real run source is the display
        // name. No executable path is invented.
        shell: { path: '', args: [], name: source === '' ? 'command' : source },
        cwd: stringOf(run.cwd) || cwd,
        cols: 80,
        rows: 24,
        state: commandState(run.status),
        exitCode: finiteNumber(run.exitCode) ?? null,
      },
      freshness,
    })
  }
  return streams
}

function terminalState(value) {
  if (value === 'running' || value === 'exited' || value === 'failed') return value
  return 'exited'
}

function commandState(value) {
  if (value === 'running' || value === 'pending') return 'running'
  if (value === 'failed') return 'failed'
  return 'exited'
}

/** `terminal/list` value: real `WebTerminalInfo[]` (never a fake shell). */
export function terminalInfos(surface) {
  return terminalRetainedStreams(surface).map((stream) => stream.info)
}

/** `terminal/environment` value; cwd from projectTree, limits are host config. */
export function terminalEnvironment(surface) {
  return {
    cwd: projectRoot(surface),
    maxInputBytes: TERMINAL_LIMITS.maxInputBytes,
    maxBufferedBytes: TERMINAL_LIMITS.maxBufferedBytes,
    maxCols: TERMINAL_LIMITS.maxCols,
    maxRows: TERMINAL_LIMITS.maxRows,
    scrollback: TERMINAL_LIMITS.scrollback,
  }
}

/**
 * Normalize captured text for xterm presentation: a real PTY emits CRLF, while
 * captured command output is usually LF-only. xterm treats a bare `\n` as
 * "down one row, keep the column", which paints a diagonal staircase; the
 * display layer therefore spells line breaks as `\r\n`. Only line endings are
 * normalized — no other character is added, removed or reordered.
 */
export function terminalDisplayText(text) {
  return (typeof text === 'string' ? text : '').replace(/\r?\n/g, '\r\n')
}

/**
 * Read-only terminal attach frames for one real retained stream.
 *
 * The first frame is the complete bounded screen dsh expects. Pharos only has
 * retained output bytes (no PTY screen), so the opening screen is the real
 * captured output text when the caller has it, else empty; output frames carry
 * any additional real bytes. Line endings are normalized for xterm presentation
 * only ({@link terminalDisplayText}); `writable` is always false (Pharos refuses
 * input).
 */
export function terminalSnapshotFrames(surface, streamId, outputText) {
  const info = terminalInfos(surface).find((entry) => entry.id === streamId)
  if (info === undefined) return []
  return [
    {
      type: 'snapshot',
      sequence: 1,
      screen: terminalDisplayText(typeof outputText === 'string' ? outputText : ''),
      info,
      writable: false,
    },
  ]
}

/**
 * dsh projection wire values derived from the surface.
 *
 * Only keys the surface really populates are returned; the gateway merges them
 * over the 3b usage-derived projection values, so whatever the surface cannot
 * supply keeps its existing honest value/absence.
 */
export function surfaceProjections(surface, session) {
  const values = {}
  if (!isRecord(surface)) return values

  const plan = sectionOf(surface, 'plan')
  if (plan !== null) values.plan = { active: plan.active === true, pending: plan.pending === true }

  const todos = sectionOf(surface, 'todos')
  if (todos !== null) {
    const items = []
    for (const item of Array.isArray(todos.items) ? todos.items : []) {
      const status = TODO_STATUS[item?.status]
      // `unknown` has no dsh TodoItem status; omitting it is honest.
      if (status === undefined || typeof item.text !== 'string') continue
      items.push({ content: item.text, status })
    }
    values.todos = items
  }

  const goalSection = sectionOf(surface, 'goal')
  if (goalSection !== null && isRecord(goalSection.goal)) {
    const goal = goalSection.goal
    const updatedAt = Date.parse(stringOf(goalSection.updatedAt))
    const phase =
      (GOAL_PHASES.has(stringOf(goalSection.phase)) && stringOf(goalSection.phase)) ||
      (GOAL_PHASES.has(stringOf(goal.status)) && stringOf(goal.status)) ||
      'active'
    values.goal = {
      // The surface carries no goal identity; this is a derived, non-authoritative
      // id used only by the read-only goal dock (Pharos has no goal mutation RPC).
      goal: {
        id: 'pharos-surface-goal',
        revision: Math.max(1, Math.trunc(finiteNumber(goalSection.revision) ?? 1)),
        objective: stringOf(goal.objective),
        phase,
        maxGoalRounds: Math.trunc(finiteNumber(goalSection.maxRounds) ?? 0),
        ...(stringOf(goalSection.blockedReason) === ''
          ? {}
          : { blockedReason: { code: 'blocked', message: stringOf(goalSection.blockedReason) } }),
      },
      roundsStarted: Math.trunc(finiteNumber(goalSection.roundsStarted) ?? 0),
      createdAt: Number.isFinite(updatedAt) ? updatedAt : 0,
      updatedAt: Number.isFinite(updatedAt) ? updatedAt : 0,
    }
  }

  const usage = sectionOf(surface, 'contextUsage')
  if (usage !== null) {
    const input = finiteNumber(usage.inputTokens)
    const output = finiteNumber(usage.outputTokens)
    const cached = finiteNumber(usage.cacheReadTokens) ?? finiteNumber(usage.cachedInputTokens)
    const cacheWrite = finiteNumber(usage.cacheWriteTokens)
    if (input !== undefined || output !== undefined || cached !== undefined || cacheWrite !== undefined) {
      values.tokenUsage = {
        uncachedInputTokens: input ?? 0,
        outputTokens: output ?? 0,
        cacheReadTokens: cached ?? 0,
        cacheWriteTokens: cacheWrite ?? 0,
      }
    }
    const window = finiteNumber(usage.contextWindow)
    const used = finiteNumber(usage.usedTokens)
    const pressure = used ?? (input !== undefined || cached !== undefined ? (input ?? 0) + (cached ?? 0) : undefined)
    if (window !== undefined || pressure !== undefined) {
      values.contextPressure = {
        ...(pressure === undefined ? {} : { pressureTokens: pressure }),
        ...(window === undefined ? {} : { contextWindow: window }),
      }
    }
    const breakdown = Array.isArray(usage.breakdown) ? usage.breakdown : []
    if (breakdown.length > 0) {
      const mapped = { systemTokens: undefined, toolsTokens: undefined, messageTokens: undefined }
      for (const row of breakdown) {
        const label = stringOf(row?.label).toLowerCase()
        const tokens = finiteNumber(row?.tokens)
        if (tokens === undefined) continue
        if (label === 'system') mapped.systemTokens = tokens
        else if (label === 'tools' || label === 'tool') mapped.toolsTokens = tokens
        else if (label === 'messages' || label === 'message') mapped.messageTokens = tokens
      }
      if (mapped.systemTokens !== undefined || mapped.toolsTokens !== undefined || mapped.messageTokens !== undefined) {
        values.contextBreakdown = {
          systemTokens: mapped.systemTokens ?? 0,
          toolsTokens: mapped.toolsTokens ?? 0,
          messageTokens: mapped.messageTokens ?? 0,
        }
      }
    }
  }

  const model = sectionOf(surface, 'model')
  if (model !== null) {
    const provider = stringOf(model.provider)
    const modelId = stringOf(model.model)
    if (provider !== '' && modelId !== '') {
      values.modelSelection = {
        lastUsed: {
          provider,
          model: modelId,
          ...(stringOf(model.reasoningEffort) === '' ? {} : { reasoningEffort: stringOf(model.reasoningEffort) }),
        },
        next: null,
      }
    }
  }

  const tree = sectionOf(surface, 'projectTree')
  if (tree !== null) {
    const cwd = stringOf(tree.cwd) || projectRoot(surface)
    if (cwd !== '') values.workingDirectory = cwd
  }

  const subagents = sectionOf(surface, 'subagents')
  if (subagents !== null) {
    const catalog = []
    for (const task of Array.isArray(subagents.tasks) ? subagents.tasks : []) {
      if (!isRecord(task) || typeof task.id !== 'string' || task.id === '') continue
      const startedAt = Date.parse(stringOf(task.startedAt))
      catalog.push({
        id: task.id,
        createdAt: Number.isFinite(startedAt) ? startedAt : 0,
        mode: 'unknown',
        label: stringOf(task.name) || stringOf(task.role) || task.id,
      })
    }
    values.subagentCatalog = catalog
    // Surface carries no per-turn timing; the honest default is zero, never an estimate.
    values.subagentTiming = { settledMs: 0 }
  }

  const status = sectionOf(surface, 'sessionStatus')
  if (status !== null) {
    const title = stringOf(status.title) || stringOf(status.displayTitle)
    if (title !== '') values.title = title
  }

  // `session` is accepted for signature parity; the surface status title is the
  // authoritative provider title when present and nothing is derived from the
  // Pharos session row (the 3b base value already carries it).
  void session
  return values
}

/** Merge surface-derived projection values over the 3b usage-derived ones. */
export function mergeProjectionValues(base, surfaceValues) {
  const merged = { ...(isRecord(base) ? base : {}) }
  for (const [key, value] of Object.entries(isRecord(surfaceValues) ? surfaceValues : {})) {
    if (value !== undefined) merged[key] = value
  }
  return merged
}

/**
 * Deliverables changes-review summary side route (optional right-panel path).
 * Derived strictly from the surface artifacts list; returns null when the
 * surface has no artifacts data. Diff bodies are lazy and not part of the
 * snapshot, so no hunks are invented here.
 */
export function changesSummary(surface, seq) {
  const artifacts = sectionOf(surface, 'artifacts')
  if (artifacts === null) return null
  const revision = Math.trunc(finiteNumber(surface?.revision) ?? 0)
  return {
    revision,
    seq: Math.trunc(finiteNumber(seq) ?? revision),
    totalAdditions: Math.trunc(finiteNumber(artifacts.totalAdditions) ?? 0),
    totalDeletions: Math.trunc(finiteNumber(artifacts.totalDeletions) ?? 0),
    files: (Array.isArray(artifacts.items) ? artifacts.items : [])
      .filter((item) => isRecord(item) && typeof item.path === 'string')
      .map((item) => ({
        path: item.path,
        change: stringOf(item.change),
        additions: Math.trunc(finiteNumber(item.additions) ?? 0),
        deletions: Math.trunc(finiteNumber(item.deletions) ?? 0),
        binary: item.binary === true,
        hasDiff: item.hasDiff === true,
      })),
  }
}

/**
 * Deliverables changes-review diff side route. The surface snapshot never
 * carries diff bodies (they are lazy `?as=diff` reads), so this stays null; the
 * gateway serves real diffs through the content route instead.
 */
export function changesDiff(surface, seq, index) {
  void surface
  void seq
  void index
  return null
}
