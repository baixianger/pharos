/** Persist last-opened workspace item per section (local only). */

const KEY = 'pharos.workspace-nav.v1'

export type ChannelNavMemory = {
  channelId?: string
  panel?: 'superagent' | 'files' | 'kanban'
  threadId?: string
}

export type WorkspaceNavMemory = {
  channels?: ChannelNavMemory
  sessions?: { machineId?: string; sessionId?: string }
  machines?: { nodeId?: string }
}

function readAll(): WorkspaceNavMemory {
  try {
    const raw = localStorage.getItem(KEY)
    if (!raw) return {}
    const value: unknown = JSON.parse(raw)
    if (!value || typeof value !== 'object' || Array.isArray(value)) return {}
    return value as WorkspaceNavMemory
  } catch {
    return {}
  }
}

function writeAll(next: WorkspaceNavMemory) {
  try {
    localStorage.setItem(KEY, JSON.stringify(next))
  } catch {
    /* Storage is optional. */
  }
}

export function readWorkspaceNavMemory(): WorkspaceNavMemory {
  return readAll()
}

export function rememberChannelNav(value: ChannelNavMemory) {
  const all = readAll()
  writeAll({ ...all, channels: { ...all.channels, ...value } })
}

export function rememberSessionNav(value: { machineId?: string; sessionId?: string }) {
  const all = readAll()
  writeAll({ ...all, sessions: value })
}

export function rememberMachineNav(value: { nodeId?: string }) {
  const all = readAll()
  writeAll({ ...all, machines: value })
}
