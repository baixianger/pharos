/**
 * Pharos session data → the dsh Host wire shapes the vendored client expects.
 *
 * This is the *data layer only* (REPORT §16.6): the vendored dsh packages keep
 * 100% of their own rendering, event-window assembly, projection folding and
 * interaction code. This module maps real Pharos data (session summaries,
 * canonical turns with `parts`, progress) onto dsh's own wire vocabulary:
 *
 *   - `session/list`          → `{items: [dsh SessionSummary]}`
 *   - `workspace/follow`      → workspace baseline
 *   - `session/control`       → projection baseline per session
 *   - `session/follow`        → snapshot (`header`, `records`, `projections`)
 *                               built from dsh `SessionEvent` records
 *
 * Every value is derived from a Pharos field; nothing is synthesised. Shapes
 * follow the installed dsh 0.2.2-rc.1 contracts:
 *   `@deepseek-ai/dsh-api-session-controller/lib/types` (wire types),
 *   `@deepseek-ai/dsh-session/lib/types/types` (SessionEvent union),
 *   `@deepseek-ai/dsh-llm/lib/types` (content blocks / TokenUsage),
 *   `@deepseek-ai/dsh-session-projection` (projection wire views).
 *
 * The durable dsh event log is append-only and contiguous from seq 0, so this
 * module allocates one seq per emitted event (surface events carry
 * `surfaceOp: 'append'`, exactly as the dsh Host writes them).
 */

import { normalizeToolInput, toolViewKey } from './map-tools.js'

/** Preview budgets copied from dsh's own `turnOutline` projection. */
const PROMPT_PREVIEW_LIMIT = 50
const RESPONSE_PREVIEW_LIMIT = 120

/** dsh image-intake limits (Host boot constant, not provider data). */
const IMAGE_LIMITS = {
  maxImageBytes: 52428800,
  maxImagesPerMessage: 20,
  maxMessageImageBytes: 209715200,
  maxImagePixels: 64000000,
  maxImageDimension: 65535,
  mediaTypes: ['image/png', 'image/jpeg', 'image/webp', 'image/gif'],
}

/** Unix epoch milliseconds from a Pharos RFC3339 timestamp; 0 when absent. */
export function epochMs(timestamp) {
  if (typeof timestamp !== 'string') return 0
  const value = Date.parse(timestamp)
  return Number.isFinite(value) ? value : 0
}

/** Collapse whitespace and clip like dsh's turn-outline preview. */
function preview(text, limit) {
  const normalized = String(text ?? '').replace(/\s+/g, ' ').trim()
  if (normalized.length > limit - 1) return `${normalized.slice(0, limit - 1).trimEnd()}…`
  return normalized
}

/**
 * dsh permission-preset value for a Pharos session mode.
 *
 * Pharos Safe means "workspace sandbox + ask before escalation" and YOLO means
 * "no sandbox, never ask" — the same two dsh presets, so the stock access chip
 * shows dsh's own native vocabulary instead of an invented one.
 */
export function permissionPreset(mode) {
  return mode === 'yolo' ? 'danger-full-access' : 'workspace-write'
}

function isRecord(value) {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

/** Contiguous seq allocator for one synthesized durable event log. */
export class EventLog {
  constructor(start = 0) {
    this.seq = start
  }

  next() {
    return this.seq++
  }
}

function event(log, type, time, data, surface = false) {
  const record = { type, seq: log.next(), time, data }
  if (surface) record.surfaceOp = 'append'
  return record
}

/** Keep thin-adapter replies when only the known user prompt has rich parts. */
function partsOf(turn) {
  const parts = Array.isArray(turn.parts) ? turn.parts : []
  if (parts.some(part => part?.type === 'text')) return parts
  const fallback = [...parts]
  if (Array.isArray(turn.assistantText)) {
    for (const text of turn.assistantText) {
      if (typeof text === 'string' && text !== '') fallback.push({ type: 'text', text })
    }
  }
  return fallback
}

/** Split a turn's parts into dsh steps using the provider's Step markers. */
function stepGroups(parts) {
  const groups = []
  let current = null
  const open = () => {
    current = { step: groups.length + 1, parts: [] }
    groups.push(current)
  }
  for (const part of parts) {
    if (!isRecord(part)) continue
    if (part.type === 'step') {
      if (current !== null && current.parts.length === 0 && groups.length > 0) {
        // Two consecutive markers: keep one group and adopt the proven number.
        current.step = Number(part.step) || current.step
        continue
      }
      open()
      current.step = Number(part.step) || groups.length
      continue
    }
    if (current === null) open()
    current.parts.push(part)
  }
  if (groups.length === 0) open()
  return groups
}

/** Convert one Pharos turn into ordered dsh SessionEvent records. */
function turnEvents(log, turn, rpcId = null) {
  const turnNumber = Number(turn.turnNumber) || 1
  const startTime = epochMs(turn.createdAt)
  const endTime = turn.completedAt ? epochMs(turn.completedAt) : startTime
  const events = []
  let correlatedUser = false
  events.push(event(log, 'turn/start', startTime, { turn: turnNumber }))

  const parts = partsOf(turn)
  const groups = stepGroups(parts)
  /** @type {{provider?: string, model?: string} | null} */
  let source = null
  let interrupted = false

  for (const group of groups) {
    events.push(event(log, 'step/start', startTime, { turn: turnNumber, step: group.step }))
    const assistantBlocks = []
    const toolCalls = []
    let usage = null
    let userText = null
    for (const part of group.parts) {
      switch (part.type) {
        case 'userText':
          if (typeof part.text === 'string' && part.text !== '') userText = part.text
          break
        case 'text':
          if (typeof part.text === 'string' && part.text !== '') {
            assistantBlocks.push({ type: 'text', text: part.text })
          }
          break
        case 'reasoning':
          if (typeof part.text === 'string' && part.text !== '') {
            assistantBlocks.push({ type: 'reasoning', text: part.text })
          }
          break
        case 'toolCall':
          toolCalls.push(part)
          assistantBlocks.push({
            type: 'tool-call',
            id: String(part.callId ?? ''),
            name: String(part.name ?? ''),
            arguments: typeof part.input === 'string' ? part.input : '{}',
          })
          break
        case 'usage':
          usage = part
          if (typeof part.provider === 'string' && part.provider !== '') source = { provider: part.provider }
          if (typeof part.model === 'string' && part.model !== '') source = { ...(source ?? {}), model: part.model }
          break
        case 'error':
          // Turn-level failure, folded into the turn/end reason below.
          break
        default:
          break
      }
    }
    if (userText !== null) {
      events.push(
        event(
          log,
          'user/message',
          startTime,
          {
            id: `pharos-user-${turnNumber}-${group.step}`,
            role: 'user',
            content: [{ type: 'text', text: userText }],
            source: rpcId === null || correlatedUser ? { kind: 'user' } : { kind: 'user', rpcId },
          },
          true,
        ),
      )
      if (rpcId !== null) correlatedUser = true
    }
    if (assistantBlocks.length > 0) {
      const data = {
        turn: turnNumber,
        step: group.step,
        message: {
          id: `pharos-assistant-${turnNumber}-${group.step}`,
          role: 'assistant',
          content: assistantBlocks,
          source: { kind: 'model', provider: source?.provider ?? '', model: source?.model ?? '' },
        },
        stream: [],
      }
      if (usage !== null) {
        const tokenUsage = {}
        if (Number.isFinite(usage.inputTokens)) tokenUsage.inputTokens = usage.inputTokens
        if (Number.isFinite(usage.outputTokens)) tokenUsage.outputTokens = usage.outputTokens
        if (Number.isFinite(usage.cachedInputTokens)) tokenUsage.cacheReadTokens = usage.cachedInputTokens
        if (Number.isFinite(usage.reasoningTokens)) tokenUsage.reasoningTokens = usage.reasoningTokens
        if (Object.keys(tokenUsage).length >= 2) data.usage = tokenUsage
      }
      if (turn.status === 'cancelled') {
        data.interrupted = true
        interrupted = true
      }
      events.push(event(log, 'assistant/message', startTime, data, true))
    }
    for (const call of toolCalls) {
      const callId = String(call.callId ?? '')
      const name = String(call.name ?? '')
      const rawArgs = typeof call.input === 'string' && call.input !== '' ? call.input : '{}'
      // Provider-native arguments are rewritten into the dsh tool vocabulary
      // only when the stock card can read them faithfully (map-tools.js).
      const args = normalizeToolInput(toolViewKey(name), rawArgs)
      events.push(event(log, 'tool/call', startTime, { turn: turnNumber, step: group.step, callId, name, arguments: args }))
      const status = call.status
      if (status === 'preparing' || status === 'running') continue
      const isError = status === 'failed' || status === 'interrupted'
      const content = []
      if (typeof call.output === 'string' && call.output !== '') content.push({ type: 'text', text: call.output })
      const result = {
        turn: turnNumber,
        step: group.step,
        message: {
          id: `pharos-tool-${callId}`,
          role: 'tool',
          content,
          toolCallId: callId,
          source: { kind: 'tool', callId },
          ...(isError ? { isError: true } : {}),
        },
      }
      if (isError) {
        result.error =
          status === 'interrupted'
            ? { name: 'interrupted', code: 'interrupted', reason: typeof call.error === 'string' ? call.error : 'interrupted' }
            : { name: 'error', code: 'ERROR', reason: typeof call.error === 'string' ? call.error : 'failed' }
      }
      if (call.meta !== undefined && call.meta !== null) result.meta = call.meta
      events.push(event(log, 'tool/result', startTime, result, true))
    }
    events.push(event(log, 'step/end', endTime, { turn: turnNumber, step: group.step }))
  }

  let reason
  switch (turn.status) {
    case 'completed':
      reason = { kind: 'completed' }
      break
    case 'failed':
      reason = { kind: 'error', error: { message: turnErrorMessage(turn), code: 'UNKNOWN' } }
      break
    case 'cancelled':
      reason = { kind: 'aborted', reason: { kind: 'user' } }
      break
    case 'needs_human':
      reason = { kind: 'aborted', reason: { kind: 'legacy' } }
      break
    default:
      // A still-open turn. The durable log ends before turn/end on purpose so
      // the stock client keeps the dsh "running" presentation (Deep diving…
      // and the open turn-process line); no invented result.
      return { events, open: true, turn: turnNumber }
  }
  events.push(event(log, 'turn/end', endTime, { turn: turnNumber, reason }))
  return { events, open: false, turn: turnNumber, interrupted }
}

function turnErrorMessage(turn) {
  const parts = partsOf(turn)
  for (const part of parts) {
    if (isRecord(part) && part.type === 'error' && typeof part.message === 'string' && part.message !== '') {
      return part.message
    }
  }
  return typeof turn.vendorError === 'string' && turn.vendorError !== '' ? turn.vendorError : 'Turn failed'
}

/** dsh `compaction` projection wire view default. */
const EMPTY_PLAN = { active: false, pending: false }

/**
 * Build the dsh projection wire values for one session from real Pharos data.
 * Every key uses the installed dsh projection wire view; values Pharos cannot
 * supply keep dsh's own empty default (absent capability, not fabricated data).
 */
export function projectionValues(session, turns, progress, config) {
  const allParts = turns.flatMap((turn) => partsOf(turn))
  const tokenUsage = {
    uncachedInputTokens: 0,
    outputTokens: 0,
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
  }
  let steps = 0
  let lastModel = null
  for (const part of allParts) {
    if (part.type === 'step') steps += 1
    if (part.type !== 'usage') continue
    if (Number.isFinite(part.inputTokens)) tokenUsage.uncachedInputTokens += part.inputTokens
    if (Number.isFinite(part.outputTokens)) tokenUsage.outputTokens += part.outputTokens
    if (Number.isFinite(part.cachedInputTokens)) tokenUsage.cacheReadTokens += part.cachedInputTokens
    if (Number.isFinite(part.provider) && Number.isFinite(part.model)) lastModel = { provider: part.provider, model: part.model }
    else if (typeof part.provider === 'string' && typeof part.model === 'string' && part.provider !== '') {
      lastModel = { provider: part.provider, model: part.model }
    }
  }
  if (steps === 0) steps = turns.length
  const outline = []
  for (const turn of turns) {
    const parts = partsOf(turn)
    const prompt = parts.find((part) => part.type === 'userText')
    const response = parts
      .filter((part) => part.type === 'text')
      .map((part) => part.text)
      .join(' ')
    outline.push({
      turn: Number(turn.turnNumber) || outline.length + 1,
      seq: Number(turn.outlineSeq) || 0,
      prompt: preview(prompt?.text, PROMPT_PREVIEW_LIMIT),
      response: preview(response, RESPONSE_PREVIEW_LIMIT),
    })
  }
  // The context meter folds the newest request's prompt-side pressure
  // (uncached input + cache traffic) against the provider advertised window,
  // exactly like dsh's token-meter projection. Both values are real usage parts.
  let lastUsage = null
  for (const part of allParts) if (part.type === 'usage') lastUsage = part
  let contextPressure = {}
  if (lastUsage !== null && Number.isFinite(lastUsage.contextWindow)) {
    contextPressure = {
      pressureTokens:
        (lastUsage.inputTokens ?? 0) + (lastUsage.cachedInputTokens ?? 0),
      contextWindow: lastUsage.contextWindow,
    }
  }
  const todos = (progress?.todos ?? []).map((todo) => ({
    content: String(todo.text ?? ''),
    status: todo.status === 'inProgress' ? 'in_progress' : todo.status === 'completed' ? 'completed' : 'pending',
  }))
  const goal = progress?.goal
    ? { objective: String(progress.goal.objective ?? ''), status: String(progress.goal.status ?? '') }
    : null
  const blank = turns.length === 0
  return {
    sessionStats: {
      turns: turns.length,
      steps,
      llmMs: 0,
      toolMs: 0,
      ttftMs: 0,
      ttftSteps: 0,
      decodeMs: 0,
      decodeTokens: 0,
    },
    turnOutline: outline,
    userQuestions: { active: [], settled: [] },
    tokenUsage,
    contextPressure,
    title: session.title ?? null,
    agentPreset: 'standard',
    goal,
    modelSelection: { lastUsed: lastModel, next: null },
    workingDirectory: session.workspacePath ?? null,
    contextBreakdown: { systemTokens: 0, toolsTokens: 0, messageTokens: 0 },
    inbox: { 'next-turn': [], 'next-step': [] },
    permissions: { currentValue: permissionPreset(config?.mode) },
    subagentCatalog: [],
    subagentTiming: { settledMs: 0 },
    subagent: null,
    todos,
    plan: EMPTY_PLAN,
    sessionListMetadata: { blank, lastPromptAt: null },
    imageLimits: IMAGE_LIMITS,
  }
}

/** dsh `session/list` value from Pharos `GET /api/v1/sessions`. */
export function sessionListValue(sessions) {
  return {
    items: sessions.map((session) => ({
      agentAvailable: true,
      sessionId: session.sessionId,
      updatedAt: epochMs(session.updatedAt),
      running: session.status === 'working',
      blank: false,
      cwd: session.workspacePath,
    })),
  }
}

/** dsh `workspace/follow` baseline: one workspace per real Pharos workspace path. */
export function workspaceBaseline(sessions) {
  const byPath = new Map()
  for (const session of sessions) {
    const path = session.workspacePath
    if (typeof path !== 'string' || path === '') continue
    const entry = byPath.get(path)
    if (entry !== undefined) {
      entry.sessionIds.push(session.sessionId)
      continue
    }
    byPath.set(path, {
      workspaceId: `pharos-workspace-${byPath.size + 1}`,
      path,
      title: path.replace(/[/\\]+$/, '').split(/[/\\]/).pop() ?? path,
      sessionIds: [session.sessionId],
    })
  }
  return {
    type: 'baseline',
    value: { items: [...byPath.values()], archivedSessionIds: [], pinnedSessionIds: [] },
  }
}

/** dsh `session/control` baseline: the projection baseline for every session. */
export function controlBaseline(entries) {
  const projections = {}
  for (const entry of entries) {
    const turns = entry.turns ?? []
    // This watermark shares the exact synthetic journal sequence used by follow.
    const asOfSeq = followSnapshot({ session: entry.session, turns, progress: entry.progress, config: entry.config }).cursor
    projections[entry.session.sessionId] = {
      asOfSeq,
      values: projectionValues(entry.session, turns, entry.progress, entry.config),
    }
  }
  return { type: 'baseline', value: { projections } }
}

/**
 * Build the complete `session/follow` opening snapshot for one real session.
 *
 * `records` is the synthesized dsh durable event log from Pharos canonical
 * turns; `projections` uses the same dsh projection wire views as the control
 * stream; `assistantStream` is the opted-in empty baseline (real dsh Hosts send
 * one too, and the stock client requires it when `assistantStream: true`).
 */
export function followSnapshot({ session, turns, progress, config, rpcIdForTurn = () => null }) {
  const log = new EventLog(0)
  const records = []
  // Real dsh sessions open with the permission/sandbox/approval-policy events
  // (captured from the Host). They encode the session's access mode, which
  // Pharos reports through `GET /api/v1/sessions/{id}/config`.
  const createdAt = turns.length > 0 ? epochMs(turns[0].createdAt) : Date.now()
  records.push(event(log, 'permission/preset', createdAt, { preset: permissionPreset(config?.mode) }))
  records.push(event(log, 'sandbox/mode', createdAt, { mode: permissionPreset(config?.mode) }))
  records.push(event(log, 'approval/policy', createdAt, { policy: config?.mode === 'yolo' ? 'never' : 'ask' }))
  let openTurn = null
  for (const turn of turns) {
    const result = turnEvents(log, turn, rpcIdForTurn(turn))
    records.push(...result.events)
    if (result.open) openTurn = result.turn
    // Keep the outline projection's anchor seq deterministic: the dsh
    // turn-outline unit anchors each entry at its turn/start seq.
    turn.outlineSeq = records.find((record) => record.type === 'turn/start' && record.data.turn === result.turn)?.seq ?? 0
  }
  const cursor = records.length > 0 ? records[records.length - 1].seq : -1
  return {
    type: 'snapshot',
    header: {
      version: 4,
      id: session.sessionId,
      createdAt,
      cwd: session.workspacePath,
      isSeeded: false,
      delegationDepth: 0,
      agentPreset: 'standard',
    },
    cursor,
    records: records.map((record) => ({ type: 'event', event: record })),
    hasMore: false,
    projections: {
      asOfSeq: cursor,
      values: projectionValues(session, turns, progress, config),
    },
    assistantStream: { revision: 0 },
    ...(openTurn === null ? {} : { pharosOpenTurn: openTurn }),
  }
}

/**
 * Convert one Pharos history response into dsh `session/follow` live entries
 * for turns committed after the opening snapshot (used by the events bridge).
 */
export function appendedTurnEntries(startSeq, turn, rpcId = null) {
  const log = new EventLog(startSeq)
  const result = turnEvents(log, turn, rpcId)
  return {
    cursor: log.seq - 1,
    entries: result.events.map((record) => ({ type: 'event', event: record })),
    open: result.open,
  }
}
