/** Read-only projections of the current Pharos HTTP handlers, not a generated SDK. */
export type Scope = { server: string; tenant: string; principal: string }
export type Conversation = { channelId: string; threadId?: string }
export type Host = {
  hostId: string
  displayName: string
  reachable: boolean
  isThisHost: boolean
  agents: Agent[]
}
export type Agent = {
  provider: string
  installed: boolean
  loggedIn: boolean
  capabilities: string[]
  probe: string
}
export type Session = {
  sessionId: string
  machineId: string
  agentType: string
  workspacePath?: string
  title: string
  status: string
  updatedAt: string
  inventoryStale?: boolean
}
export type Observation = {
  status: string
  source: string
  sampledAt?: string
  reason?: string
}
export type MachineSessions = {
  machineId: string
  inventoryStale: boolean
  staleProviders: string[]
  observation?: Observation
  sessions: Session[]
}
export type ProjectLocation = { nodeId: string; path: string }
/** Session IDs are preserved as returned and are not guaranteed globally machine-qualified. */
export type Project = {
  projectId?: string
  locations: ProjectLocation[]
  repositoryUrl?: string
  projectPath: string
  name: string
  trackedDevices: string[]
  activeSessionsCount: number
  relatedSessionIds?: string[]
}
export type Channel = { channelId: string; title: string; unreadCount: number }
export type Thread = {
  threadId: string
  channelId: string
  title: string
  status: string
  unreadCount: number
}
export type Message = {
  id: string
  conversation: Conversation & { kind: "channel" | "thread" }
  senderId: string
  senderName: string
  text: string
  timestamp: string
  receipt: string
}
export type Card = {
  cardId: string
  channelId: string
  title: string
  status: string
  position: number
  assigneeMemberId?: string
  sessionId?: string
  blockerReason?: string
}
export type Board = { channelId: string; cards: Card[] }
export type ErrorKind =
  | "unauthorized"
  | "forbidden"
  | "unsupported"
  | "offline"
  | "invalid-response"
  | "http"
export class ApiError extends Error {
  readonly kind: ErrorKind
  readonly status?: number
  readonly code?: string
  constructor(
    kind: ErrorKind,
    message: string,
    status?: number,
    code?: string
  ) {
    super(message)
    this.name = "ApiError"
    this.kind = kind
    this.status = status
    this.code = code
  }
}
type ObjectValue = Record<string, unknown>
function object(value: unknown): ObjectValue {
  if (typeof value !== "object" || value === null || Array.isArray(value))
    throw new ApiError("invalid-response", "Expected an object")
  return value as ObjectValue
}
function string(value: unknown): string {
  if (typeof value !== "string")
    throw new ApiError("invalid-response", "Expected a string")
  return value
}
function bool(value: unknown): boolean {
  if (typeof value !== "boolean")
    throw new ApiError("invalid-response", "Expected a boolean")
  return value
}
function number(value: unknown): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value))
    throw new ApiError("invalid-response", "Expected a safe integer")
  return value
}
function optionalString(value: unknown): string | undefined {
  return value == null ? undefined : string(value)
}
function optionalBool(value: unknown): boolean | undefined {
  return value == null ? undefined : bool(value)
}
function array<T>(value: unknown, parse: (value: unknown) => T): T[] {
  if (!Array.isArray(value))
    throw new ApiError("invalid-response", "Expected an array")
  return value.map(parse)
}
function agent(value: unknown): Agent {
  const v = object(value)
  return {
    provider: string(v.provider),
    installed: bool(v.installed),
    loggedIn: bool(v.loggedIn),
    capabilities: array(v.capabilities, string),
    probe: string(v.probe),
  }
}
function host(value: unknown): Host {
  const v = object(value)
  return {
    hostId: string(v.hostId),
    displayName: string(v.displayName),
    reachable: bool(v.reachable),
    isThisHost: bool(v.isThisHost),
    agents: array(v.agents, agent),
  }
}
function session(value: unknown): Session {
  const v = object(value)
  return {
    sessionId: string(v.sessionId),
    machineId: string(v.machineId),
    agentType: string(v.agentType),
    workspacePath: optionalString(v.workspacePath),
    title: string(v.title),
    status: string(v.status),
    updatedAt: string(v.updatedAt),
    inventoryStale: optionalBool(v.inventoryStale),
  }
}
function observation(value: unknown): Observation {
  const v = object(value)
  return {
    status: string(v.status),
    source: string(v.source),
    sampledAt: optionalString(v.sampledAt),
    reason: optionalString(v.reason),
  }
}
function nonblank(value: unknown): string {
  const result = string(value)
  if (!result.trim())
    throw new ApiError("invalid-response", "Expected a nonblank identity")
  return result
}
function projectLocation(value: unknown): ProjectLocation {
  const v = object(value)
  return { nodeId: nonblank(v.nodeId ?? v.hostId), path: nonblank(v.path) }
}
function project(value: unknown): Project {
  const v = object(value)
  return {
    projectId: v.projectId == null ? undefined : nonblank(v.projectId),
    locations:
      v.locations === undefined ? [] : array(v.locations, projectLocation),
    repositoryUrl: optionalString(v.repositoryUrl),
    projectPath: string(v.projectPath),
    name: string(v.name),
    trackedDevices: array(v.trackedDevices, string),
    activeSessionsCount: number(v.activeSessionsCount),
    relatedSessionIds:
      v.relatedSessionIds == null
        ? undefined
        : array(v.relatedSessionIds, string),
  }
}
function channel(value: unknown): Channel {
  const v = object(value)
  return {
    channelId: string(v.channelId),
    title: string(v.title),
    unreadCount: number(v.unreadCount),
  }
}
function thread(value: unknown): Thread {
  const v = object(value)
  return {
    channelId: string(v.channelId),
    threadId: string(v.threadId),
    title: string(v.title),
    status: string(v.status),
    unreadCount: number(v.unreadCount),
  }
}
function message(value: unknown): Message {
  const v = object(value)
  const c = object(v.conversation)
  const kind = string(c.kind)
  if (kind !== "channel" && kind !== "thread")
    throw new ApiError("invalid-response", "Unknown conversation kind")
  const conversation: Message["conversation"] = {
    kind,
    channelId: string(c.channelId),
    ...(kind === "thread" ? { threadId: string(c.threadId) } : {}),
  }
  return {
    id: string(v.id),
    conversation,
    senderId: string(v.senderId),
    senderName: string(v.senderName),
    text: string(v.text),
    timestamp: string(v.timestamp),
    receipt: string(v.receipt),
  }
}
function card(value: unknown): Card {
  const v = object(value)
  return {
    cardId: string(v.cardId),
    channelId: string(v.channelId),
    title: string(v.title),
    status: string(v.status),
    position: number(v.position),
    assigneeMemberId: optionalString(v.assigneeMemberId),
    sessionId: optionalString(v.sessionId),
    blockerReason: optionalString(v.blockerReason),
  }
}
function segment(id: string): string {
  if (!id || id === "." || id === "..")
    throw new Error("A resource ID is required")
  return encodeURIComponent(id)
}
export function queryKeys(scope: Scope) {
  const base = ["pharos", scope.server, scope.tenant, scope.principal] as const
  return {
    hosts: () => [...base, "hosts"] as const,
    projects: () => [...base, "projects"] as const,
    sessions: (hostId: string) =>
      [...base, "machines", hostId, "sessions"] as const,
    channels: () => [...base, "channels"] as const,
    threads: (channelId: string) =>
      [...base, "channels", channelId, "threads"] as const,
    messages: (c: Conversation) =>
      [
        ...base,
        "channels",
        c.channelId,
        "messages",
        c.threadId ?? null,
      ] as const,
    kanban: (channelId: string) =>
      [...base, "channels", channelId, "kanban"] as const,
  }
}
export type ClientOptions = Scope & {
  bearerToken?: string
  fetch?: typeof fetch
}
export function createPharosClient(options: ClientOptions) {
  const base = options.server.replace(/\/$/, "")
  const fetcher = options.fetch ?? globalThis.fetch
  async function get(path: string, signal?: AbortSignal): Promise<unknown> {
    let response: Response
    try {
      response = await fetcher(`${base}${path}`, {
        method: "GET",
        credentials: "omit",
        signal,
        headers: options.bearerToken
          ? { Authorization: `Bearer ${options.bearerToken}` }
          : {},
      })
    } catch (error) {
      if (signal?.aborted) throw error
      throw new ApiError("offline", "The server could not be reached")
    }
    if (!response.ok) {
      let code: string | undefined
      let detail: string | undefined
      try {
        const body = object(await response.json())
        const error = object(body.error)
        code = optionalString(error.code)
        detail = optionalString(error.message)
      } catch {
        /* error envelopes are not guaranteed */
      }
      const kind: ErrorKind =
        response.status === 401
          ? "unauthorized"
          : response.status === 403
            ? "forbidden"
            : code?.toLowerCase().includes("unsupported")
              ? "unsupported"
              : "http"
      throw new ApiError(
        kind,
        detail ?? `HTTP ${response.status}`,
        response.status,
        code
      )
    }
    try {
      return await response.json()
    } catch {
      throw new ApiError("invalid-response", "Expected JSON response")
    }
  }
  return {
    async listProjects(signal?: AbortSignal): Promise<Project[]> {
      return array(await get("/api/v1/projects", signal), project)
    },
    async listHosts(signal?: AbortSignal): Promise<Host[]> {
      return array(object(await get("/api/v1/hosts", signal)).hosts, host)
    },
    async listMachineSessions(
      hostId: string,
      signal?: AbortSignal
    ): Promise<MachineSessions> {
      const v = object(
        await get(`/api/v1/machines/${segment(hostId)}/sessions`, signal)
      )
      const machineId = string(v.machineId)
      const sessions = array(v.sessions, session)
      if (machineId !== hostId || sessions.some((s) => s.machineId !== hostId))
        throw new ApiError("invalid-response", "Machine ownership mismatch")
      return {
        machineId,
        inventoryStale: bool(v.inventoryStale),
        staleProviders:
          v.staleProviders === undefined ? [] : array(v.staleProviders, string),
        observation:
          v.observation == null ? undefined : observation(v.observation),
        sessions,
      }
    },
    async listChannels(signal?: AbortSignal): Promise<Channel[]> {
      return array(
        object(await get("/api/v1/channels", signal)).channels,
        channel
      )
    },
    async listThreads(
      channelId: string,
      signal?: AbortSignal
    ): Promise<Thread[]> {
      const items = array(
        object(
          await get(`/api/v1/channels/${segment(channelId)}/threads`, signal)
        ).threads,
        thread
      )
      if (items.some((t) => t.channelId !== channelId))
        throw new ApiError("invalid-response", "Channel ownership mismatch")
      return items
    },
    async listMessages(
      c: Conversation,
      signal?: AbortSignal
    ): Promise<Message[]> {
      const path = `/api/v1/channels/${segment(c.channelId)}${c.threadId === undefined ? "" : `/threads/${segment(c.threadId)}`}/messages`
      const items = array(object(await get(path, signal)).messages, message)
      if (
        items.some(
          (m) =>
            m.conversation.channelId !== c.channelId ||
            m.conversation.threadId !== c.threadId ||
            m.conversation.kind !==
              (c.threadId === undefined ? "channel" : "thread")
        )
      )
        throw new ApiError(
          "invalid-response",
          "Conversation ownership mismatch"
        )
      return items
    },
    async getKanban(channelId: string, signal?: AbortSignal): Promise<Board> {
      const v = object(
        await get(`/api/v1/channels/${segment(channelId)}/kanban`, signal)
      )
      const board = {
        channelId: string(v.channelId),
        cards: array(v.cards, card),
      }
      if (
        board.channelId !== channelId ||
        board.cards.some((c) => c.channelId !== channelId)
      )
        throw new ApiError("invalid-response", "Channel ownership mismatch")
      return board
    },
  }
}
