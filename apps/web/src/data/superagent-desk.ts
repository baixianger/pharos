export type SchedulerHealth = { progress: 'unknown' | 'fresh' | 'stale'; lastProgressMs: number | null; lastCronSuccessMs: number | null; lastCronErrorMs: number | null; lastCronError: string | null }
export type SuperAgent = { channelId: string; agentId: string; availability: 'ready' | 'unavailable' | 'unknown'; schedulerHealth?: SchedulerHealth }
export type DirectMessage = { id: string; runId: string; role: 'user' | 'assistant'; body: string }
export type RunStatus = 'accepted' | 'blocked' | 'running' | 'waiting' | 'completed' | 'failed' | 'cancelled' | 'uncertain'
export type Consent = { actions: ('create_thread' | 'create_task' | 'publish_message' | 'dispatch_task')[]; threadIds: string[] }
export class DeskError extends Error {
  status?: number
  uncertain: boolean
  constructor(status?: number, uncertain = false) { super('Request failed'); this.status = status; this.uncertain = uncertain }
}
const segment = (s: string) => { if (!s || s === '.' || s === '..') throw new DeskError(); return encodeURIComponent(s) }
function object(v: unknown): Record<string, unknown> { if (!v || typeof v !== 'object' || Array.isArray(v)) throw new DeskError(); return v as Record<string, unknown> }
function string(v: unknown): string { if (typeof v !== 'string' || !v) throw new DeskError(); return v }
import { clientOriginHeaders } from './client-origin'
function agent(v: unknown): SuperAgent { const x = object(v); if (x.availability !== 'ready' && x.availability !== 'unavailable' && x.availability !== 'unknown') throw new DeskError(); const h=object(x.schedulerHealth); if (!['unknown','fresh','stale'].includes(String(h.progress))) throw new DeskError(); const time=(v:unknown) => { if (v !== null && (typeof v !== 'number' || !Number.isSafeInteger(v))) throw new DeskError(); return v as number|null }; if (h.lastCronError !== null && typeof h.lastCronError !== 'string') throw new DeskError(); return { channelId: string(x.channelId), agentId: string(x.agentId), availability: x.availability, schedulerHealth:{progress:h.progress as SchedulerHealth['progress'],lastProgressMs:time(h.lastProgressMs),lastCronSuccessMs:time(h.lastCronSuccessMs),lastCronErrorMs:time(h.lastCronErrorMs),lastCronError:h.lastCronError as string|null} } }
export type RunInfo = { status: RunStatus; blockedReason: 'scope_mismatch' | 'retry_pending' | null }
function runInfo(v: Record<string,unknown>): RunInfo { const status=string(v.status); if (!['accepted','blocked','running','waiting','completed','failed','cancelled','uncertain'].includes(status)) throw new DeskError(); const reason=v.blockedReason; if (reason !== null && reason !== 'scope_mismatch' && reason !== 'retry_pending') throw new DeskError(); if ((status === 'blocked') !== (reason !== null)) throw new DeskError(); return {status:status as RunStatus,blockedReason:reason} }
export function createSuperAgentClient(fetcher: typeof fetch = globalThis.fetch) {
  async function request(path: string, signal: AbortSignal, payload?: { body: string; consent?: Consent }, key?: string) {
    let res: Response
    try { res = await fetcher(path, { method: payload ? 'POST' : 'GET', credentials: 'include', cache: 'no-store', redirect: 'error', signal, headers: { ...clientOriginHeaders(), ...(payload ? { 'Content-Type': 'application/json', 'Idempotency-Key': key! } : {}) }, ...(payload ? { body: JSON.stringify(payload) } : {}) }) } catch (e) { if (signal.aborted) throw e; throw new DeskError(undefined, !!payload) }
    if (!res.ok) {
      let notAccepted = false
      try { notAccepted = object(object(await res.json()).error).code === 'notAccepted' } catch { /* An unknown error stays fenced. */ }
      throw new DeskError(res.status, !!payload && res.status >= 500 && !notAccepted)
    }
    try { return object(await res.json()) } catch { throw new DeskError(undefined, !!payload) }
  }
  const root = (tenant: string, channel: string) => `/api/v1/tenants/${segment(tenant)}/channels/${segment(channel)}/superagent`
  return {
    async list(t: string, signal: AbortSignal) { const v = await request(`/api/v1/tenants/${segment(t)}/superagents`, signal); if (!Array.isArray(v.superagents)) throw new DeskError(); return v.superagents.map(agent) },
    async messages(t: string, c: string, after: string | null, signal: AbortSignal) { const v = await request(`${root(t,c)}/messages?window=latest&limit=50${after ? `&before=${encodeURIComponent(after)}` : ''}`, signal); if (!Array.isArray(v.messages) || !(v.previousCursor === null || typeof v.previousCursor === 'string')) throw new DeskError(); return { messages: v.messages.map((item): DirectMessage => { const x = object(item); if (x.role !== 'user' && x.role !== 'assistant') throw new DeskError(); return { id: string(x.id), runId: string(x.runId), role: x.role, body: string(x.body) } }), nextCursor: v.previousCursor as string | null } },
    async send(t: string, c: string, body: string, key: string, consent: Consent | undefined, signal: AbortSignal) { const v = await request(`${root(t,c)}/messages`, signal, { body, ...(consent ? { consent } : {}) }, key); if (v.status !== 'accepted') throw new DeskError(undefined, true); try { return { messageId: string(v.messageId), runId: string(v.runId) } } catch { throw new DeskError(undefined, true) } },
    async recover(t: string, c: string, id: string, signal: AbortSignal) { const v = await request(`${root(t,c)}/requests/${segment(id)}`, signal); return { messageId: string(v.messageId), runId: string(v.runId), ...runInfo(v) } },
    async cancel(t: string, c: string, id: string, signal: AbortSignal) { let res: Response; try { res = await fetcher(`${root(t,c)}/runs/${segment(id)}/cancel`, {method:'POST', credentials:'include', cache:'no-store', redirect:'error', signal}) } catch (e) { if (signal.aborted) throw e; throw new DeskError(undefined, true) } if (!res.ok) throw new DeskError(res.status, res.status >= 500); const v=object(await res.json()); if (v.runId !== id) throw new DeskError(undefined, true); return runInfo(v) },
    async run(t: string, c: string, id: string, signal: AbortSignal) { const v = await request(`${root(t,c)}/runs/${segment(id)}`, signal); if (v.runId !== id) throw new DeskError(); return runInfo(v) },
  }
}
export type SuperAgentClient = ReturnType<typeof createSuperAgentClient>

/** Only the opaque request ID is stored. Credentials and message content stay out of storage. */
export async function pendingStorageKey(scope: { account: string; tenant: string; principal: string; channel: string; agent: string }): Promise<string> {
  const bytes = new TextEncoder().encode(JSON.stringify([scope.account, scope.tenant, scope.principal, scope.channel, scope.agent]))
  const digest = await crypto.subtle.digest('SHA-256', bytes)
  return `pharos.superagent.pending.${Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, '0')).join('')}`
}
export function readPending(storage: Storage, key: string): string | null {
  const value = storage.getItem(key)
  if (value !== null && !/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(value)) throw new Error('Invalid pending request')
  return value
}
export function writePending(storage: Storage, key: string, requestId: string): void {
  if (storage.getItem(key) !== null) throw new Error('Pending request exists')
  storage.setItem(key, requestId)
  if (storage.getItem(key) !== requestId) throw new Error('Pending request was not saved')
}
export function clearPending(storage: Storage, key: string, requestId: string): void {
  if (storage.getItem(key) !== requestId) throw new Error('Pending request changed')
  storage.removeItem(key)
  if (storage.getItem(key) !== null) throw new Error('Pending request was not cleared')
}
