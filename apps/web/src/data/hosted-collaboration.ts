/** Provisional hosted tenant contract; never uses the local owner-daemon client. */
export type HostedChannel = { id: string; name: string }
export type HostedThread = { id: string; channelId: string; title: string }
export type ChatActor = { kind: 'user' | 'agent'; actorId: string; ownerPrincipalId: string; sessionRef: string | null }
export type ChannelMember = ChatActor & { role: string }
export type HostedMessage = { id: string; threadId: string; author: ChatActor; body: string }
export type ChannelMessage = { id: string; channelId: string; author: ChatActor; body: string; replyToMessageId: string | null }
export type HostedTask = { threadId: string; objective: string; state: string; revision: number; result: string | null; resultDigest: string | null; reviewPolicy: 'required' | 'none' }
export type ExecutionTarget = { nodeId: string; grantId: string; sessionRef: string; projectRef: string | null; revision: number; expiresAt: number }
export class HostedError extends Error {
  readonly status?: number
  readonly uncertain: boolean
  constructor(message: string, status?: number, uncertain = false) { super(message); this.name = 'HostedError'; this.status = status; this.uncertain = uncertain }
}
function obj(value: unknown): Record<string, unknown> { if (!value || typeof value !== 'object' || Array.isArray(value)) throw new HostedError('Invalid server response', undefined, true); return value as Record<string, unknown> }
function str(value: unknown): string { if (typeof value !== 'string' || !value.trim()) throw new HostedError('Invalid server response', undefined, true); return value }
function segment(value: string) { if (!value || value === '.' || value === '..') throw new HostedError('Invalid resource ID'); return encodeURIComponent(value) }
function channel(value: unknown): HostedChannel { const v = obj(value); return { id: str(v.id), name: str(v.name) } }
function thread(value: unknown): HostedThread { const v = obj(value); return { id: str(v.id), channelId: str(v.channelId), title: str(v.title) } }
function actor(value: unknown): ChatActor {
  const v = obj(value)
  if (v.kind !== 'user' && v.kind !== 'agent') throw new HostedError('Invalid server response', undefined, true)
  return { kind: v.kind, actorId: str(v.actorId), ownerPrincipalId: str(v.ownerPrincipalId), sessionRef: v.sessionRef === null ? null : str(v.sessionRef) }
}
function message(value: unknown): HostedMessage { const v = obj(value); return { id: str(v.id), threadId: str(v.threadId), author: actor(v.author), body: str(v.body) } }
function channelMessage(value: unknown, channelId: string): ChannelMessage { const v = obj(value); const returnedChannel = str(v.channelId); if (returnedChannel !== channelId || !(v.replyToMessageId === null || typeof v.replyToMessageId === 'string')) throw new HostedError('Invalid server response', undefined, true); return { id: str(v.id), channelId: returnedChannel, author: actor(v.author), body: str(v.body), replyToMessageId: v.replyToMessageId as string | null } }
function task(value: unknown): HostedTask { const v = obj(value); if ((!Number.isSafeInteger(v.revision) || (v.revision as number) < 1) || (v.result !== null && typeof v.result !== 'string') || (v.resultDigest !== null && (typeof v.resultDigest !== 'string' || !/^[0-9a-f]{64}$/i.test(v.resultDigest))) || ((v.result === null) !== (v.resultDigest === null)) || (v.reviewPolicy !== 'required' && v.reviewPolicy !== 'none')) throw new HostedError('Invalid server response', undefined, true); return { threadId: str(v.threadId), objective: str(v.objective), state: str(v.state), revision: v.revision as number, result: v.result as string | null, resultDigest: v.resultDigest as string | null, reviewPolicy: v.reviewPolicy } }
export function createHostedClient(fetcher: typeof fetch = globalThis.fetch) {
  async function request(tenantId: string, path: string, method: 'GET' | 'POST', data?: object, key?: string, signal?: AbortSignal): Promise<Record<string, unknown>> {
    let response: Response
    try { response = await fetcher(`/api/v1/tenants/${segment(tenantId)}${path}`, { method, credentials: 'include', cache: 'no-store', redirect: 'error', signal, ...(data ? { headers: { 'Content-Type': 'application/json', ...(key ? { 'Idempotency-Key': key } : {}) }, body: JSON.stringify(data) } : {}) }) } catch (e) { if (signal?.aborted) throw e; throw new HostedError('Server unavailable', undefined, method !== 'GET') }
    if (!response.ok) throw new HostedError(`Request failed (HTTP ${response.status})`, response.status, method !== 'GET' && response.status >= 500)
    try { return obj(await response.json()) } catch { throw new HostedError('Invalid server response', undefined, method !== 'GET') }
  }
  return {
    async channelMessages(t: string, c: string, before: string | null, signal?: AbortSignal) { const v = await request(t, `/channels/${segment(c)}/messages?window=latest${before ? `&before=${encodeURIComponent(before)}` : ''}`, 'GET', undefined, undefined, signal); if (!Array.isArray(v.messages) || !(v.previousCursor === null || typeof v.previousCursor === 'string')) throw new HostedError('Invalid server response'); return { messages: v.messages.map(item => channelMessage(item, c)), previousCursor: v.previousCursor as string | null } },
    async sendChannelMessage(t: string, c: string, body: string, key: string, signal?: AbortSignal) { return channelMessage(await request(t, `/channels/${segment(c)}/messages`, 'POST', { body }, key, signal), c) },
    async members(t: string, c: string, signal?: AbortSignal): Promise<ChannelMember[]> { const v = await request(t, `/channels/${segment(c)}/members`, 'GET', undefined, undefined, signal); if (!Array.isArray(v.members)) throw new HostedError('Invalid server response'); return v.members.map(value => ({ ...actor(value), role: str(obj(value).role) })) },
    async tasks(t: string, c: string, signal?: AbortSignal): Promise<HostedTask[]> { const v = await request(t, `/channels/${segment(c)}/tasks`, 'GET', undefined, undefined, signal); if (!Array.isArray(v.tasks)) throw new HostedError('Invalid server response'); return v.tasks.map(task) },
    async targets(t: string, c: string, signal?: AbortSignal): Promise<ExecutionTarget[]> { const v = await request(t, `/channels/${segment(c)}/execution-targets`, 'GET', undefined, undefined, signal); if (!Array.isArray(v.targets)) throw new HostedError('Invalid server response'); return v.targets.map(value => { const x = obj(value); if ((x.projectRef !== null && typeof x.projectRef !== 'string') || (!Number.isSafeInteger(x.revision) || (x.revision as number) < 1) || (!Number.isSafeInteger(x.expiresAt) || (x.expiresAt as number) < 1)) throw new HostedError('Invalid server response'); return { nodeId: str(x.nodeId), grantId: str(x.grantId), sessionRef: str(x.sessionRef), projectRef: x.projectRef as string | null, revision: x.revision as number, expiresAt: x.expiresAt as number } }) },
    async channels(t: string, signal?: AbortSignal) { const v = await request(t, '/channels', 'GET', undefined, undefined, signal); if (!Array.isArray(v.channels)) throw new HostedError('Invalid server response'); return v.channels.map(channel) },
    async createChannel(t: string, name: string, key: string, signal?: AbortSignal) { return channel(await request(t, '/channels', 'POST', { name }, key, signal)) },
    async threads(t: string, c: string, signal?: AbortSignal) { const v = await request(t, `/channels/${segment(c)}/threads`, 'GET', undefined, undefined, signal); if (!Array.isArray(v.threads)) throw new HostedError('Invalid server response'); const result = v.threads.map(thread); if (result.some(item => item.channelId !== c)) throw new HostedError('Channel mismatch'); return result },
    async createThread(t: string, c: string, title: string, key: string, signal?: AbortSignal) { const result = thread(await request(t, `/channels/${segment(c)}/threads`, 'POST', { title }, key, signal)); if (result.channelId !== c) throw new HostedError('Channel mismatch', undefined, true); return result },
    async messages(t: string, id: string, signal?: AbortSignal) { const v = await request(t, `/threads/${segment(id)}/messages`, 'GET', undefined, undefined, signal); if (!Array.isArray(v.messages)) throw new HostedError('Invalid server response'); const result = v.messages.map(message); if (result.some(item => item.threadId !== id)) throw new HostedError('Thread mismatch'); return result },
    async sendMessage(t: string, id: string, body: string, key: string, signal?: AbortSignal) { const result = message(await request(t, `/threads/${segment(id)}/messages`, 'POST', { body }, key, signal)); if (result.threadId !== id) throw new HostedError('Thread mismatch', undefined, true); return result },
    async getTask(t: string, id: string, signal?: AbortSignal) { const result = task(await request(t, `/tasks/${segment(id)}`, 'GET', undefined, undefined, signal)); if (result.threadId !== id) throw new HostedError('Thread mismatch'); return result },
    async createTask(t: string, id: string, objective: string, reviewPolicy: 'required' | 'none', key: string, signal?: AbortSignal) { const result = task(await request(t, `/tasks/${segment(id)}`, 'POST', { objective, reviewPolicy }, key, signal)); if (result.threadId !== id) throw new HostedError('Thread mismatch', undefined, true); return result },
    async dispatch(t: string, id: string, nodeId: string, grantId: string, expectedRevision: number, key: string, signal?: AbortSignal) { const v = await request(t, `/tasks/${segment(id)}/dispatch`, 'POST', { nodeId, grantId, expectedRevision }, key, signal); return { operationId: str(v.operationId) } },
    async review(t: string, id: string, revision: number, resultDigest: string, approve: boolean, signal?: AbortSignal) { const v = await request(t, `/tasks/${segment(id)}/review`, 'POST', { revision, resultDigest, approve }, undefined, signal); if (v.ok !== true) throw new HostedError('Review was not confirmed', undefined, true) },
  }
}
