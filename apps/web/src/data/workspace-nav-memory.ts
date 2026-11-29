/** Persist last-opened workspace item per section, scoped to principal+tenant. */

const KEY = 'pharos.workspace-nav.v1'

export type ChannelNavMemory = {
  channelId?: string
  panel?: 'superagent' | 'files' | 'kanban'
  threadId?: string
}

export type WorkspaceNavMemory = {
  channels?: ChannelNavMemory
  sessions?: { nodeId?: string; sessionId?: string }
  machines?: { nodeId?: string }
}

type ScopedStore = Record<string, WorkspaceNavMemory>

function readStore(): ScopedStore {
  try {
    const raw = localStorage.getItem(KEY)
    if (!raw) return {}
    const value: unknown = JSON.parse(raw)
    if (!value || typeof value !== 'object' || Array.isArray(value)) return {}
    return value as ScopedStore
  } catch {
    return {}
  }
}

function writeStore(next: ScopedStore) {
  try {
    localStorage.setItem(KEY, JSON.stringify(next))
  } catch {
    /* Storage is optional. */
  }
}

function normalizeSessions(value: unknown): WorkspaceNavMemory['sessions'] {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return undefined
  const row = value as Record<string, unknown>
  const nodeId = typeof row.nodeId === 'string' ? row.nodeId : typeof row.machineId === 'string' ? row.machineId : undefined
  const sessionId = typeof row.sessionId === 'string' ? row.sessionId : undefined
  if (!nodeId && !sessionId) return undefined
  return { nodeId, sessionId }
}

export function readWorkspaceNavMemory(scope: string): WorkspaceNavMemory {
  if (!scope) return {}
  const raw = readStore()[scope] ?? {}
  return {
    ...raw,
    sessions: normalizeSessions(raw.sessions),
  }
}

export function rememberChannelNav(scope: string, value: ChannelNavMemory) {
  if (!scope) return
  const all = readStore()
  const current = all[scope] ?? {}
  writeStore({ ...all, [scope]: { ...current, channels: { ...current.channels, ...value } } })
}

export function rememberSessionNav(scope: string, value: { nodeId?: string; sessionId?: string }) {
  if (!scope) return
  const all = readStore()
  const current = all[scope] ?? {}
  writeStore({ ...all, [scope]: { ...current, sessions: value } })
}

export function rememberMachineNav(scope: string, value: { nodeId?: string }) {
  if (!scope) return
  const all = readStore()
  const current = all[scope] ?? {}
  writeStore({ ...all, [scope]: { ...current, machines: value } })
}
