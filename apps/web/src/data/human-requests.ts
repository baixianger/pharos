/** Hosted HumanRequest API. Node permission cards are deliberately excluded. */
export type HumanOption = { id: string; label: string }
export type HumanRequest = {
  id: string; channelId: string; threadId: string; kind: 'approval' | 'clarification' | 'choice'
  question: string; options: HumanOption[]; eligible: 'members' | 'reviewers'; expiresAt: number | null
  revision: number; state: 'pending' | 'answered' | 'expired'; delivery: 'pending' | 'acknowledged' | null
  sourceKind: string; sourceId: string; sourceRevision: string; sourceHash: string
}
export type HumanAnswer = { optionId: string | null; text: string | null }
export type CreateHumanRequest = { kind: 'clarification' | 'choice' | 'approval'; question: string; options: HumanOption[]; eligible: 'members' | 'reviewers'; expiresAt: number | null }
export class HumanRequestError extends Error {
  readonly status?: number
  readonly uncertain: boolean
  constructor(status?: number, uncertain = false) { super('Human request unavailable'); this.status = status; this.uncertain = uncertain }
}
const object = (v: unknown): Record<string, unknown> => {
  if (!v || typeof v !== 'object' || Array.isArray(v)) throw new HumanRequestError()
  return v as Record<string, unknown>
}
const text = (v: unknown): string => { if (typeof v !== 'string' || !v.trim()) throw new HumanRequestError(); return v }
const segment = (v: string): string => { if (!v || v === '.' || v === '..') throw new HumanRequestError(); return encodeURIComponent(v) }
function request(value: unknown): HumanRequest {
  const v = object(value)
  if (!['approval', 'clarification', 'choice'].includes(v.kind as string) || !['members', 'reviewers'].includes(v.eligible as string) || !['pending', 'answered', 'expired'].includes(v.state as string) || ![null, 'pending', 'acknowledged'].includes(v.delivery as string | null) || !Number.isSafeInteger(v.revision) || (v.revision as number) < 1 || !(v.expiresAt === null || (typeof v.expiresAt === 'number' && Number.isSafeInteger(v.expiresAt))) || !Array.isArray(v.options)) throw new HumanRequestError()
  return { id: text(v.id), channelId: text(v.channelId), threadId: text(v.threadId), kind: v.kind as HumanRequest['kind'], question: text(v.question), options: v.options.map(o => { const x = object(o); return { id: text(x.id), label: text(x.label) } }), eligible: v.eligible as HumanRequest['eligible'], expiresAt: v.expiresAt as number | null, revision: v.revision as number, state: v.state as HumanRequest['state'], delivery: v.delivery as HumanRequest['delivery'], sourceKind: text(v.sourceKind), sourceId: text(v.sourceId), sourceRevision: text(v.sourceRevision), sourceHash: text(v.sourceHash) }
}
export function createHumanRequestsClient(fetcher: typeof fetch = fetch) {
  async function call(path: string, signal: AbortSignal, body?: unknown, key?: string) {
    let response: Response
    try { response = await fetcher(path, { method: body === undefined ? 'GET' : 'POST', credentials: 'include', cache: 'no-store', redirect: 'error', signal, ...(body === undefined ? {} : { headers: { 'Content-Type': 'application/json', ...(key ? { 'Idempotency-Key': key } : {}) }, body: JSON.stringify(body) }) }) }
    catch (error) { if (signal.aborted) throw error; throw new HumanRequestError(undefined, body !== undefined) }
    if (!response.ok) throw new HumanRequestError(response.status, body !== undefined && response.status >= 500)
    try { return object(await response.json()) } catch { throw new HumanRequestError(undefined, body !== undefined) }
  }
  const base = (tenant: string, channel: string) => `/api/v1/tenants/${segment(tenant)}/channels/${segment(channel)}`
  return {
    async list(tenant: string, channel: string, thread: string | undefined, signal: AbortSignal) {
      const suffix = thread ? `?threadId=${encodeURIComponent(thread)}` : ''
      const v = await call(`${base(tenant, channel)}/human-requests${suffix}`, signal)
      if (!Array.isArray(v.requests)) throw new HumanRequestError()
      const items = v.requests.map(request)
      if (items.some(item => item.channelId !== channel || (thread && item.threadId !== thread))) throw new HumanRequestError()
      return items
    },
    async create(tenant: string, channel: string, thread: string, spec: CreateHumanRequest, key: string, signal: AbortSignal) {
      const v = await call(`${base(tenant, channel)}/threads/${segment(thread)}/human-requests`, signal, spec, key)
      const result = request(v.request)
      if (result.channelId !== channel || result.threadId !== thread || result.sourceKind !== 'thread') throw new HumanRequestError(undefined, true)
      return result
    },
    async feedbackReview(tenant: string, channel: string, item: HumanRequest, signal: AbortSignal) {
      if (item.sourceKind !== 'feedback' || !/^[0-9a-f]{64}$/.test(item.sourceHash)) throw new HumanRequestError()
      const v = await call(`${base(tenant, channel)}/feedback/${segment(item.sourceId)}/reviews/${segment(item.id)}`, signal)
      if (v.payloadHash !== item.sourceHash || v.sourceRevision !== item.sourceRevision || v.reviewThreadId !== item.threadId || !(v.sourceThreadId === null || typeof v.sourceThreadId === 'string') || typeof v.returnToThread !== 'boolean' || (v.returnToThread && !v.sourceThreadId)) throw new HumanRequestError()
      return { title: text(v.title), body: text(v.body), repository: text(v.repository), returnToThread: v.returnToThread, reviewThreadId: item.threadId, sourceThreadId: v.sourceThreadId as string | null, payloadHash: item.sourceHash, sourceRevision: item.sourceRevision }
    },
    async confirmFeedbackReview(tenant: string, channel: string, item: HumanRequest, signal: AbortSignal) {
      if (item.sourceKind !== 'feedback' || !/^[0-9a-f]{64}$/.test(item.sourceHash)) throw new HumanRequestError()
      const v = await call(`${base(tenant, channel)}/feedback/${segment(item.sourceId)}/reviews/${segment(item.id)}/view`, signal, { payloadHash: item.sourceHash, sourceRevision: item.sourceRevision })
      if (v.ok !== true) throw new HumanRequestError(undefined, true)
    },
    async decide(tenant: string, channel: string, id: string, revision: number, answer: HumanAnswer, key: string, signal: AbortSignal) {
      const v = object((await call(`${base(tenant, channel)}/human-requests/${segment(id)}/decisions`, signal, { revision, answer }, key)).decision)
      if (v.requestId !== id || v.revision !== revision || !['pending', 'acknowledged'].includes(v.delivery as string) || object(v.answer).optionId !== answer.optionId || object(v.answer).text !== answer.text) throw new HumanRequestError(undefined, true)
      return { id: text(v.id), delivery: v.delivery as 'pending' | 'acknowledged' }
    },
  }
}
export type HumanRequestsClient = ReturnType<typeof createHumanRequestsClient>
