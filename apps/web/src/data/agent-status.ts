/** ADR-0016 display-only agent activity states. Not authorization. */
export const AGENT_DISPLAY_STATES = ['idle', 'working', 'waiting_human', 'offline', 'unknown'] as const
export type AgentDisplayState = (typeof AGENT_DISPLAY_STATES)[number]

/** Magpie / machine inventory activity vocabulary → ADR wire labels. */
const INVENTORY_TO_DISPLAY: Record<string, AgentDisplayState> = {
  idle: 'idle',
  working: 'working',
  needs_human: 'waiting_human',
  waiting_human: 'waiting_human',
  stopped: 'offline',
  offline: 'offline',
  unknown: 'unknown',
}

export class AgentStatusError extends Error {
  readonly kind: 'offline' | 'unauthorized' | 'forbidden' | 'http' | 'invalid-response'
  constructor(kind: AgentStatusError['kind'], message: string) {
    super(message)
    this.name = 'AgentStatusError'
    this.kind = kind
  }
}

export type AgentStatusSnapshot = {
  displayState: AgentDisplayState
  state: AgentDisplayState | null
  observedAtMs: number | null
  sessionId: string | null
  /** Display-only window fill; null/absent means unknown. */
  contextUsedTokens: number | null
  contextWindowTokens: number | null
  contextPercent: number | null
}

function optionalNonNegInt(value: unknown, label: string): number | null {
  if (value === null || value === undefined) return null
  if (typeof value === 'number' && Number.isSafeInteger(value) && value >= 0) return value
  throw new AgentStatusError('invalid-response', `Invalid ${label}`)
}

function optionalPercent(value: unknown): number | null {
  if (value === null || value === undefined) return null
  if (typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 && value <= 100) return value
  throw new AgentStatusError('invalid-response', 'Invalid contextPercent')
}

function contextFields(x: Record<string, unknown>): Pick<AgentStatusSnapshot, 'contextUsedTokens' | 'contextWindowTokens' | 'contextPercent'> {
  const contextUsedTokens = optionalNonNegInt(x.contextUsedTokens, 'contextUsedTokens')
  const contextWindowTokens = optionalNonNegInt(x.contextWindowTokens, 'contextWindowTokens')
  const contextPercent = optionalPercent(x.contextPercent)
  if (contextUsedTokens === null || contextWindowTokens === null || contextPercent === null) {
    return { contextUsedTokens: null, contextWindowTokens: null, contextPercent: null }
  }
  return { contextUsedTokens, contextWindowTokens, contextPercent }
}

function object(v: unknown): Record<string, unknown> {
  if (!v || typeof v !== 'object' || Array.isArray(v)) throw new AgentStatusError('invalid-response', 'Invalid agent status response')
  return v as Record<string, unknown>
}

export function isAgentDisplayState(value: unknown): value is AgentDisplayState {
  return typeof value === 'string' && (AGENT_DISPLAY_STATES as readonly string[]).includes(value)
}

/** Normalize Magpie inventory or ADR wire status into a display label. */
export function toAgentDisplayState(raw: string | null | undefined): AgentDisplayState {
  if (!raw) return 'unknown'
  const mapped = INVENTORY_TO_DISPLAY[raw.trim()]
  return mapped ?? (isAgentDisplayState(raw.trim()) ? raw.trim() : 'unknown')
}

/** Human-readable label shown in the SPA (wire tokens are the product labels). */
export function formatAgentStatusLabel(state: AgentDisplayState): string {
  return state
}

export function parseAgentStatusSnapshot(value: unknown): AgentStatusSnapshot {
  const x = object(value)
  const display = x.displayState
  if (!isAgentDisplayState(display)) throw new AgentStatusError('invalid-response', 'Invalid displayState')
  const state = x.state === null || x.state === undefined ? null : isAgentDisplayState(x.state) ? x.state : (() => { throw new AgentStatusError('invalid-response', 'Invalid state') })()
  const observedAtMs = x.observedAtMs === null || x.observedAtMs === undefined
    ? null
    : typeof x.observedAtMs === 'number' && Number.isSafeInteger(x.observedAtMs) && x.observedAtMs >= 0
      ? x.observedAtMs
      : (() => { throw new AgentStatusError('invalid-response', 'Invalid observedAtMs') })()
  const sessionId = x.sessionId === null || x.sessionId === undefined
    ? null
    : typeof x.sessionId === 'string' ? x.sessionId : (() => { throw new AgentStatusError('invalid-response', 'Invalid sessionId') })()
  return { displayState: display, state, observedAtMs, sessionId, ...contextFields(x) }
}

function statusKind(status: number): AgentStatusError['kind'] {
  if (status === 401) return 'unauthorized'
  if (status === 403) return 'forbidden'
  return 'http'
}

/** Owner/Node GET /api/v1/sessions/status?session_id=… */
export async function getOwnerAgentStatus(
  connection: { endpoint: string; bearerToken: string },
  sessionId: string,
  signal?: AbortSignal,
  fetcher: typeof fetch = fetch,
): Promise<AgentStatusSnapshot> {
  if (!sessionId.trim()) throw new AgentStatusError('invalid-response', 'sessionId required')
  let url: URL
  try { url = new URL(connection.endpoint) } catch { throw new AgentStatusError('invalid-response', 'Invalid owner endpoint') }
  const base = url.href.replace(/\/$/, '')
  const path = `${base}/api/v1/sessions/status?session_id=${encodeURIComponent(sessionId)}`
  let response: Response
  try {
    response = await fetcher(path, {
      method: 'GET',
      headers: { Authorization: `Bearer ${connection.bearerToken}` },
      credentials: 'omit',
      cache: 'no-store',
      redirect: 'error',
      signal,
    })
  } catch (error) {
    if (signal?.aborted) throw error
    throw new AgentStatusError('offline', 'Owner unreachable')
  }
  if (!response.ok) throw new AgentStatusError(statusKind(response.status), `HTTP ${response.status}`)
  try { return parseAgentStatusSnapshot(await response.json()) } catch (error) {
    if (error instanceof AgentStatusError) throw error
    throw new AgentStatusError('invalid-response', 'Invalid agent status response')
  }
}

/** Hosted hub GET …/tenants/{t}/nodes/{n}/sessions/{s}/status (same-origin cookie). */
export async function getHostedAgentStatus(
  tenant: string,
  nodeId: string,
  sessionId: string,
  signal?: AbortSignal,
  fetcher: typeof fetch = fetch,
): Promise<AgentStatusSnapshot> {
  for (const part of [tenant, nodeId, sessionId]) {
    if (!part || part === '.' || part === '..') throw new AgentStatusError('invalid-response', 'Invalid path segment')
  }
  const path = `/api/v1/tenants/${encodeURIComponent(tenant)}/nodes/${encodeURIComponent(nodeId)}/sessions/${encodeURIComponent(sessionId)}/status`
  let response: Response
  try {
    response = await fetcher(path, { method: 'GET', credentials: 'include', cache: 'no-store', redirect: 'error', signal })
  } catch (error) {
    if (signal?.aborted) throw error
    throw new AgentStatusError('offline', 'Server unreachable')
  }
  if (!response.ok) throw new AgentStatusError(statusKind(response.status), `HTTP ${response.status}`)
  try {
    const x = object(await response.json())
    const display = x.displayState
    if (!isAgentDisplayState(display)) throw new AgentStatusError('invalid-response', 'Invalid displayState')
    const state = x.state === null || x.state === undefined ? null : isAgentDisplayState(x.state) ? x.state : (() => { throw new AgentStatusError('invalid-response', 'Invalid state') })()
    const observedAtMs = x.observedAtMs === null || x.observedAtMs === undefined
      ? null
      : typeof x.observedAtMs === 'number' && Number.isSafeInteger(x.observedAtMs) && x.observedAtMs >= 0
        ? x.observedAtMs
        : (() => { throw new AgentStatusError('invalid-response', 'Invalid observedAtMs') })()
    return { displayState: display, state, observedAtMs, sessionId, ...contextFields(x) }
  } catch (error) {
    if (error instanceof AgentStatusError) throw error
    throw new AgentStatusError('invalid-response', 'Invalid agent status response')
  }
}
