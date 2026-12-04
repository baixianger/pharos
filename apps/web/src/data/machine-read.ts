/** Node-local reads (legacy loopback) and Server-mirrored reads. Domain id is always `nodeId`. */
export type OwnerConnection = {
  source: 'node-owner'
  endpoint: string
  principalId: string
  /** Enrolled Node id (wire may still say hostId/machineId). */
  nodeId: string
  /** Change whenever credentials or their authorization change; never include the secret. */
  authorizationRevision: string
  bearerToken: string
}
export type MachineObservation = { status: 'available' | 'partial' | 'stale' | 'unavailable'; source: string; sampledAt?: string; reason?: string }
export type SystemMetrics = { observation?: MachineObservation; sourceObservation?: MachineObservation; sampledAt?: string; cpuPercent?: number; cpuSampleWindowMs?: number; gpuPercent?: number; memoryUsedBytes?: number; memoryTotalBytes?: number; memoryPercent?: number; diskUsedBytes?: number; diskTotalBytes?: number; diskPercent?: number }
export type UsageWindow = { label: string; group?: string; sharedPool?: string; usedPercent?: number; usedAmount?: number; limitAmount?: number; unit?: string; unlimited?: boolean; balance?: number; display?: string; resetsAt?: string }
export type ProviderUsage = { id: string; name: string; observation?: MachineObservation; provider?: string; quotaKind?: string; balance?: string; accountLabel?: string; plan?: string; installed: boolean; loggedIn?: boolean; status: string; windows: UsageWindow[]; sessionCount?: number; tokensUsed?: number; error?: string }
export type MachineUsage = { transportStale?: boolean; sourceObservation?: MachineObservation; nodeId: string; displayName: string; reachable: boolean; updatedAt: string; observation?: MachineObservation; providers: ProviderUsage[]; systemMetrics?: SystemMetrics }
export type LocalSession = {
  sessionId: string
  nodeId: string
  title: string
  workspacePath?: string
  agentType: string
  status: string
  updatedAt: string
  inventoryStale?: boolean
  archived?: boolean
  /** First-prompt / latest preview when the inventory already carries it. */
  latestMessagePreview?: string
  model?: string
  tokensUsed?: number
  nativeId?: string
  resumeCommand?: string
  provenance?: string
}
export type MachineInventory = { transportStale?: boolean; transportTruncated?: boolean; snapshotRows?: number; nodeId: string; inventoryStale: boolean; staleProviders: string[]; observation?: MachineObservation; sessions: LocalSession[]; snapshotId?: string; asOf?: string; nextCursor?: string | null; sourceComplete?: boolean; totalSessions?: number }
/** Project location discovered on a Node from session workspaces (ADR-0003). Display metadata only. */
export type DiscoveredProject = { path: string; name: string; remoteKey?: string; remoteUrl?: string; branch?: string; kind: 'git' | 'worktree' | 'folder'; sessionCount: number; lastActiveAt?: string; agentTypes: string[] }
export type MachineProjects = { nodeId: string; observation?: MachineObservation; projects: DiscoveredProject[] }
export type MachineReadErrorKind = 'unauthorized' | 'forbidden' | 'unsupported' | 'offline' | 'invalid-response' | 'snapshot-expired' | 'http'
export class MachineReadError extends Error {
  readonly kind: MachineReadErrorKind
  constructor(kind: MachineReadErrorKind, message: string) { super(message); this.name = 'MachineReadError'; this.kind = kind }
}
const invalid = (): never => { throw new MachineReadError('invalid-response', 'Invalid machine response') }
function object(v: unknown): Record<string, unknown> { return typeof v === 'object' && v !== null && !Array.isArray(v) ? v as Record<string, unknown> : invalid() }
function string(v: unknown): string { return typeof v === 'string' ? v : invalid() }
function nonblank(v: unknown): string { const s = string(v); return s.trim() ? s : invalid() }
function boolean(v: unknown): boolean { return typeof v === 'boolean' ? v : invalid() }
function optionalString(v: unknown): string | undefined { return v == null ? undefined : string(v) }
function optionalNumber(v: unknown, max = Number.MAX_SAFE_INTEGER): number | undefined { return v == null ? undefined : typeof v === 'number' && Number.isFinite(v) && v >= 0 && v <= max ? v : invalid() }
function timestamp(v: unknown): string { const s = nonblank(v); return /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/.test(s) && Number.isFinite(Date.parse(s)) ? s : invalid() }
/** Accept sole Node id from wire aliases (Node usage uses machineId; Server locations use hostId). */
function wireNodeId(x: Record<string, unknown>): string {
  return nonblank(x.machineId ?? x.nodeId ?? x.hostId)
}
function observation(v: unknown): MachineObservation | undefined {
  if (v == null) return undefined
  const x = object(v), status = string(x.status)
  if (!['available', 'partial', 'stale', 'unavailable'].includes(status)) return invalid()
  return { status: status as MachineObservation['status'], source: nonblank(x.source), sampledAt: x.sampledAt == null ? undefined : timestamp(x.sampledAt), reason: optionalString(x.reason) }
}
function metrics(v: unknown): SystemMetrics | undefined {
  if (v == null) return undefined
  const x = object(v)
  const out = { observation: observation(x.observation), sourceObservation: observation(x.sourceObservation), sampledAt: x.sampledAt == null ? undefined : timestamp(x.sampledAt), cpuPercent: optionalNumber(x.cpuPercent, 100), cpuSampleWindowMs: optionalNumber(x.cpuSampleWindowMs), gpuPercent: optionalNumber(x.gpuPercent, 100), memoryUsedBytes: optionalNumber(x.memoryUsedBytes), memoryTotalBytes: optionalNumber(x.memoryTotalBytes), memoryPercent: optionalNumber(x.memoryPercent, 100), diskUsedBytes: optionalNumber(x.diskUsedBytes), diskTotalBytes: optionalNumber(x.diskTotalBytes), diskPercent: optionalNumber(x.diskPercent, 100) }
  for (const n of [out.cpuSampleWindowMs, out.memoryUsedBytes, out.memoryTotalBytes, out.diskUsedBytes, out.diskTotalBytes]) if (n !== undefined && !Number.isSafeInteger(n)) invalid()
  if ((out.memoryTotalBytes !== undefined && out.memoryTotalBytes <= 0) || (out.diskTotalBytes !== undefined && out.diskTotalBytes <= 0) || (out.memoryUsedBytes !== undefined && out.memoryTotalBytes !== undefined && out.memoryUsedBytes > out.memoryTotalBytes) || (out.diskUsedBytes !== undefined && out.diskTotalBytes !== undefined && out.diskUsedBytes > out.diskTotalBytes)) return invalid()
  return out
}
function optionalFinite(v: unknown): number | undefined {
  if (v == null) return undefined
  if (typeof v !== 'number' || !Number.isFinite(v)) return invalid()
  return v
}
function parseProviders(v: unknown): ProviderUsage[] {
  if (v === undefined) return []
  if (!Array.isArray(v)) return invalid()
  return v.map(item => {
    const p = object(item)
    const windows = p.windows === undefined ? [] : Array.isArray(p.windows) ? p.windows.map(raw => {
      const w = object(raw)
      return {
        label: string(w.label),
        group: optionalString(w.group),
        sharedPool: optionalString(w.sharedPool),
        usedPercent: optionalFinite(w.usedPercent),
        usedAmount: optionalFinite(w.usedAmount),
        limitAmount: optionalFinite(w.limitAmount),
        unit: optionalString(w.unit),
        unlimited: w.unlimited == null ? undefined : boolean(w.unlimited),
        balance: optionalFinite(w.balance),
        display: optionalString(w.display),
        resetsAt: optionalString(w.resetsAt),
      }
    }) : invalid()
    const sessionCount = optionalNumber(p.sessionCount)
    const tokensUsed = optionalNumber(p.tokensUsed)
    if (sessionCount !== undefined && !Number.isSafeInteger(sessionCount)) invalid()
    if (tokensUsed !== undefined && !Number.isSafeInteger(tokensUsed)) invalid()
    return {
      id: nonblank(p.id),
      name: string(p.name),
      observation: observation(p.observation),
      provider: optionalString(p.provider),
      quotaKind: optionalString(p.quotaKind),
      balance: optionalString(p.balance),
      accountLabel: optionalString(p.accountLabel),
      plan: optionalString(p.plan),
      installed: boolean(p.installed),
      loggedIn: p.loggedIn == null ? undefined : boolean(p.loggedIn),
      status: nonblank(p.status),
      windows,
      sessionCount,
      tokensUsed,
      error: optionalString(p.error),
    }
  })
}
export function parseMachineUsage(value: unknown, expectedNodeId: string): MachineUsage {
  const x = object(value); const nodeId = wireNodeId(x)
  if (nodeId !== expectedNodeId) return invalid()
  return { transportStale: x.transportStale == null ? undefined : boolean(x.transportStale), sourceObservation: observation(x.sourceObservation), nodeId, displayName: string(x.displayName), reachable: boolean(x.reachable), updatedAt: timestamp(x.updatedAt), observation: observation(x.observation), providers: parseProviders(x.providers), systemMetrics: metrics(x.systemMetrics) }
}
export function parseMachineInventory(value: unknown, expectedNodeId: string): MachineInventory {
  const x = object(value); const nodeId = wireNodeId(x)
  if (nodeId !== expectedNodeId || !Array.isArray(x.sessions)) return invalid()
  if (x.staleProviders !== undefined && !Array.isArray(x.staleProviders)) return invalid()
  const sessions = x.sessions.map(raw => {
    const s = object(raw)
    const sessionNodeId = wireNodeId(s)
    if (sessionNodeId !== expectedNodeId) return invalid()
    const status = nonblank(s.status)
    if (!['idle', 'working', 'needs_human', 'stopped', 'unknown'].includes(status)) return invalid()
    const tokensUsed = optionalNumber(s.tokensUsed)
    if (tokensUsed !== undefined && !Number.isSafeInteger(tokensUsed)) return invalid()
    return {
      sessionId: nonblank(s.sessionId),
      nodeId: sessionNodeId,
      title: string(s.title),
      workspacePath: s.workspacePath == null ? undefined : string(s.workspacePath),
      agentType: nonblank(s.agentType),
      status,
      updatedAt: timestamp(s.updatedAt),
      inventoryStale: s.inventoryStale == null ? undefined : boolean(s.inventoryStale),
      archived: s.archived == null ? undefined : boolean(s.archived),
      latestMessagePreview: optionalString(s.latestMessagePreview),
      model: optionalString(s.model),
      tokensUsed,
      nativeId: optionalString(s.nativeId),
      resumeCommand: optionalString(s.resumeCommand),
      provenance: optionalString(s.provenance),
    }
  })
  if (new Set(sessions.map(s => s.sessionId)).size !== sessions.length) return invalid()
  const paginated = x.snapshotId !== undefined || x.asOf !== undefined || x.nextCursor !== undefined || x.sourceComplete !== undefined
  const snapshotId = paginated ? nonblank(x.snapshotId) : undefined
  const asOf = paginated ? timestamp(x.asOf) : undefined
  const nextCursor = paginated ? (x.nextCursor === null ? null : nonblank(x.nextCursor)) : undefined
  const sourceComplete = paginated ? boolean(x.sourceComplete) : undefined
  if (nextCursor && sessions.length === 0) return invalid()
  const totalSessions = optionalNumber(x.totalSessions)
  if (totalSessions !== undefined && (!Number.isSafeInteger(totalSessions) || totalSessions <= sessions.length)) return invalid()
  return { transportStale: x.transportStale == null ? undefined : boolean(x.transportStale), transportTruncated: x.transportTruncated == null ? undefined : boolean(x.transportTruncated), snapshotRows: optionalNumber(x.snapshotRows), nodeId, inventoryStale: boolean(x.inventoryStale), staleProviders: (x.staleProviders ?? []).map(nonblank), observation: observation(x.observation), sessions, snapshotId, asOf, nextCursor, sourceComplete, totalSessions }
}
export function parseMachineProjects(value: unknown, expectedNodeId: string): MachineProjects {
  const x = object(value); const nodeId = wireNodeId(x)
  if (nodeId !== expectedNodeId || !Array.isArray(x.projects)) return invalid()
  const projects = x.projects.map(raw => {
    const p = object(raw)
    const path = nonblank(p.path), kind = string(p.kind)
    if (!path.startsWith('/') || !['git', 'worktree', 'folder'].includes(kind)) return invalid()
    const remoteUrl = optionalString(p.remoteUrl)
    if (remoteUrl !== undefined && remoteUrl.includes('@')) return invalid()
    const sessionCount = optionalNumber(p.sessionCount) ?? invalid()
    if (!Number.isSafeInteger(sessionCount)) return invalid()
    if (p.agentTypes !== undefined && !Array.isArray(p.agentTypes)) return invalid()
    return { path, name: nonblank(p.name), remoteKey: optionalString(p.remoteKey), remoteUrl, branch: optionalString(p.branch), kind: kind as DiscoveredProject['kind'], sessionCount, lastActiveAt: p.lastActiveAt == null ? undefined : timestamp(p.lastActiveAt), agentTypes: ((p.agentTypes ?? []) as unknown[]).map(nonblank) }
  })
  if (new Set(projects.map(p => p.path)).size !== projects.length) return invalid()
  return { nodeId, observation: observation(x.observation), projects }
}
export type InventoryQuery = { archived: 'hide' | 'include' | 'only'; limit: number; cursor?: string; /** Literal Server mirror workspace filter. */ workspacePath?: string }
export type MachineReader = { scopeKey: string; nodeId: string; workspaceFiltering?: boolean; usage: (refresh?: boolean, signal?: AbortSignal) => Promise<MachineUsage>; sessions: (signal?: AbortSignal, query?: InventoryQuery) => Promise<MachineInventory>; projects?: (signal?: AbortSignal) => Promise<MachineProjects> }
export type HostedMachineReader = MachineReader & { session: (sessionId: string, signal?: AbortSignal) => Promise<MachineInventory> }
export function createOwnerMachineReader(connection: OwnerConnection, fetcher: typeof fetch = fetch): MachineReader {
  let url: URL
  try { url = new URL(connection.endpoint) } catch { return invalid() }
  if (connection.source !== 'node-owner' || !['http:', 'https:'].includes(url.protocol) || url.username || url.password || url.search || url.hash || !connection.principalId.trim() || !connection.nodeId.trim() || !connection.authorizationRevision.trim() || !connection.bearerToken.trim() || /[\r\n]/.test(connection.bearerToken)) return invalid()
  const base = url.href.replace(/\/$/, '')
  const scopeKey = JSON.stringify([connection.source, base, connection.principalId, connection.nodeId, connection.authorizationRevision])
  async function get(path: string, signal?: AbortSignal): Promise<unknown> {
    let response: Response
    try { response = await fetcher(`${base}${path}`, { method: 'GET', headers: { Authorization: `Bearer ${connection.bearerToken}` }, credentials: 'omit', cache: 'no-store', redirect: 'error', signal }) }
    catch (error) { if (signal?.aborted) throw error; throw new MachineReadError('offline', 'Machine could not be reached') }
    if (!response.ok) {
      let code = ''; try { code = String(object(object(await response.json()).error).code ?? '') } catch { /* error envelope is optional */ }
      const kind = response.status === 401 ? 'unauthorized' : response.status === 403 ? 'forbidden' : response.status === 409 && code === 'inventorySnapshotExpired' ? 'snapshot-expired' : code.toLowerCase().includes('unsupported') ? 'unsupported' : 'http'
      throw new MachineReadError(kind, `HTTP ${response.status}`)
    }
    try { return await response.json() } catch { return invalid() }
  }
  const path = `/api/v1/machines/${encodeURIComponent(connection.nodeId)}`
  return { scopeKey, nodeId: connection.nodeId, usage: async (refresh = false, signal) => parseMachineUsage(await get(`${path}/usage${refresh ? '?refresh=1' : ''}`, signal), connection.nodeId), sessions: async (signal, query) => { const params = query ? new URLSearchParams({ archived: query.archived, limit: String(query.limit), ...(query.cursor ? { cursor: query.cursor } : {}) }) : undefined; return parseMachineInventory(await get(`${path}/sessions${params ? `?${params}` : ''}`, signal), connection.nodeId) }, projects: async signal => parseMachineProjects(await get(`${path}/projects`, signal), connection.nodeId) }
}

/** Server-mirrored machine reads (Node → WSS → Server). Same-origin session cookie. */
export function createHostedMachineReader(tenantId: string, nodeId: string, fetcher: typeof fetch = fetch): HostedMachineReader {
  if (!tenantId.trim() || !nodeId.trim() || tenantId === '.' || tenantId === '..' || nodeId === '.' || nodeId === '..') return invalid()
  const scopeKey = JSON.stringify(['hosted-machine', tenantId, nodeId])
  const base = `/api/v1/tenants/${encodeURIComponent(tenantId)}/nodes/${encodeURIComponent(nodeId)}`
  async function get(path: string, signal?: AbortSignal): Promise<unknown> {
    let response: Response
    try { response = await fetcher(path, { method: 'GET', credentials: 'include', cache: 'no-store', redirect: 'error', signal }) }
    catch (error) { if (signal?.aborted) throw error; throw new MachineReadError('offline', 'Machine mirror unavailable') }
    if (!response.ok) {
      const kind = response.status === 401 ? 'unauthorized' : response.status === 403 ? 'forbidden' : response.status === 409 ? 'snapshot-expired' : 'http'
      throw new MachineReadError(kind, `HTTP ${response.status}`)
    }
    try { return await response.json() } catch { return invalid() }
  }
  return {
    scopeKey,
    nodeId,
    workspaceFiltering: true,
    usage: async (...args) => parseMachineUsage(await get(`${base}/usage`, args[1]), nodeId),
    sessions: async (signal, query) => {
      const params = query ? `?${new URLSearchParams({
        archived: query.archived,
        limit: String(query.limit),
        ...(query.workspacePath !== undefined ? { workspacePath: query.workspacePath } : {}),
        ...(query.cursor ? { cursor: query.cursor } : {}),
      })}` : ''
      return parseMachineInventory(await get(`${base}/inventory${params}`, signal), nodeId)
    },
    session: async (sessionId, signal) => {
      if (!sessionId.trim() || sessionId === '.' || sessionId === '..') return invalid()
      const inventory = parseMachineInventory(await get(`${base}/sessions/${encodeURIComponent(sessionId)}`, signal), nodeId)
      if (inventory.sessions.length !== 1 || inventory.sessions[0].sessionId !== sessionId || inventory.nextCursor !== null) return invalid()
      return inventory
    },
    projects: async (signal) => parseMachineProjects(await get(`${base}/discovered-projects`, signal), nodeId),
  }
}

/** Read every page of one immutable inventory snapshot; provider completeness remains separate. */
export async function readAllOwnerSessions(reader: MachineReader, signal: AbortSignal): Promise<MachineInventory> {
  const first = await reader.sessions(signal, { archived: 'hide', limit: 200 }); if (signal.aborted) throw new DOMException('Aborted', 'AbortError')
  if (first.snapshotId === undefined) return first
  const all = [...first.sessions], ids = new Set(all.map(s => s.sessionId)), cursors = new Set<string>(); let cursor = first.nextCursor
  while (cursor) {
    if (cursors.has(cursor) || cursors.size >= 100) throw new MachineReadError('invalid-response', 'Invalid inventory cursor'); cursors.add(cursor)
    const page = await reader.sessions(signal, { archived: 'hide', limit: 200, cursor }); if (signal.aborted) throw new DOMException('Aborted', 'AbortError')
    if (page.snapshotId !== first.snapshotId || page.asOf !== first.asOf || page.sourceComplete !== first.sourceComplete || page.transportTruncated !== first.transportTruncated || page.snapshotRows !== first.snapshotRows || page.inventoryStale !== first.inventoryStale) throw new MachineReadError('invalid-response', 'Inventory snapshot changed')
    for (const row of page.sessions) { if (ids.has(row.sessionId)) throw new MachineReadError('invalid-response', 'Duplicate session'); ids.add(row.sessionId); all.push(row) }
    cursor = page.nextCursor
  }
  return { ...first, sessions: all, nextCursor: null }
}
