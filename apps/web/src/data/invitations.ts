/** Same-origin tenant invitation API. The acceptance link is only returned at creation. */
export type InvitationRole = 'member' | 'admin'
export type InvitationStatus = 'pending' | 'accepting' | 'accepted' | 'revoked' | 'expired'
export type Invitation = { id: string; email: string; role: InvitationRole; status: InvitationStatus; expiresAt: string }
export type InvitationDraft = { email: string; role: InvitationRole }
export type AcceptInvitation = { token: string; name: string; password: string } | { token: string }
export type InvitationErrorKind = 'unauthorized' | 'forbidden' | 'conflict' | 'unavailable' | 'offline' | 'invalid-response' | 'request-failed'
export class InvitationError extends Error {
  constructor(kind: InvitationErrorKind, message: string, status?: number, code?: string) { super(message); this.name = 'InvitationError'; this.kind = kind; this.status = status; this.code = code }
  readonly kind: InvitationErrorKind
  readonly status?: number
  readonly code?: string
}
function segment(value: string): string {
  if (!value.trim() || value === '.' || value === '..') throw new InvitationError('invalid-response', 'Invalid resource ID')
  return encodeURIComponent(value)
}
function record(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new InvitationError('invalid-response', 'Invalid invitation response')
  return value as Record<string, unknown>
}
function invitation(value: unknown): Invitation {
  const v = record(value)
  if (typeof v.id !== 'string' || !v.id.trim() || typeof v.email !== 'string' || !v.email.trim() || (v.role !== 'member' && v.role !== 'admin') || (v.status !== 'pending' && v.status !== 'accepting' && v.status !== 'accepted' && v.status !== 'revoked' && v.status !== 'expired') || typeof v.expiresAt !== 'string' || !Number.isFinite(Date.parse(v.expiresAt))) throw new InvitationError('invalid-response', 'Invalid invitation response')
  return { id: v.id, email: v.email, role: v.role, status: v.status, expiresAt: v.expiresAt }
}
export function createInvitationClient(fetcher: typeof fetch = globalThis.fetch) {
  async function request(path: string, method: 'GET' | 'POST' | 'DELETE', body?: object, signal?: AbortSignal): Promise<Response> {
    let response: Response
    try { response = await fetcher(path, { method, credentials: 'include', cache: 'no-store', redirect: 'error', signal, ...(body ? { headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) } : {}) }) }
    catch (error) { if (signal?.aborted) throw error; throw new InvitationError('offline', 'Invitation service could not be reached') }
    if (!response.ok) {
      let code: string | undefined
      try { const data = record(await response.json()); const error = data.error; code = typeof error === 'object' && error !== null && typeof (error as Record<string, unknown>).code === 'string' ? (error as Record<string, string>).code : typeof data.code === 'string' ? data.code : undefined } catch { /* error body is optional */ }
      const kind = response.status === 401 ? 'unauthorized' : response.status === 403 ? 'forbidden' : response.status === 409 ? 'conflict' : response.status === 503 ? 'unavailable' : 'request-failed'
      throw new InvitationError(kind, `Invitation request failed (HTTP ${response.status})`, response.status, code)
    }
    return response
  }
  async function body(response: Response): Promise<Record<string, unknown>> {
    try { return record(await response.json()) } catch { throw new InvitationError('invalid-response', 'Invalid invitation response') }
  }
  return {
    async create(tenantId: string, draft: InvitationDraft, signal?: AbortSignal): Promise<{ invitation: Invitation; acceptLink: string }> {
      const value = await body(await request(`/api/v1/tenants/${segment(tenantId)}/invitations`, 'POST', draft, signal))
      const item = invitation(value.invitation)
      if (typeof value.acceptLink !== 'string' || !value.acceptLink.trim()) throw new InvitationError('invalid-response', 'Invitation link was not returned')
      let url: URL
      try { url = new URL(value.acceptLink, globalThis.location?.origin ?? 'http://localhost') } catch { throw new InvitationError('invalid-response', 'Invalid invitation link') }
      if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password || (globalThis.location && url.origin !== globalThis.location.origin) || url.pathname !== '/invite' || url.search || !new URLSearchParams(url.hash.slice(1)).get('token')) throw new InvitationError('invalid-response', 'Invalid invitation link')
      return { invitation: item, acceptLink: value.acceptLink }
    },
    async list(tenantId: string, signal?: AbortSignal): Promise<Invitation[]> {
      const value = await body(await request(`/api/v1/tenants/${segment(tenantId)}/invitations`, 'GET', undefined, signal))
      if (!Array.isArray(value.invitations)) throw new InvitationError('invalid-response', 'Invalid invitation response')
      return value.invitations.map(invitation)
    },
    async revoke(tenantId: string, invitationId: string, signal?: AbortSignal): Promise<void> {
      const value = await body(await request(`/api/v1/tenants/${segment(tenantId)}/invitations/${segment(invitationId)}`, 'DELETE', undefined, signal))
      if (value.revoked !== true) throw new InvitationError('invalid-response', 'Revocation was not confirmed')
    },
    async accept(input: AcceptInvitation, signal?: AbortSignal): Promise<{ tenantId: string; requiresLogin: true }> {
      const value = await body(await request('/api/v1/invitations/accept', 'POST', input, signal))
      if (value.accepted !== true || value.requiresLogin !== true || typeof value.tenantId !== 'string' || !value.tenantId.trim()) throw new InvitationError('invalid-response', 'Acceptance was not confirmed')
      return { tenantId: value.tenantId, requiresLogin: true }
    },
  }
}
