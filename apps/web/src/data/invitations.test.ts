import { describe, expect, it, vi } from 'vitest'
import { createInvitationClient } from './invitations'
const summary = { id: 'i', email: 'a@example.test', role: 'member', status: 'pending', expiresAt: '2026-12-01T00:00:00Z' }
const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status })
describe('tenant invitations', () => {
  it('creates with cookies and returns the one-time link', async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValue(json({ invitation: summary, acceptLink: '/invite#token=secret' }))
    const result = await createInvitationClient(fetcher).create('tenant / a', { email: 'a@example.test', role: 'member' })
    expect(result.acceptLink).toBe('/invite#token=secret')
    expect(fetcher).toHaveBeenCalledWith('/api/v1/tenants/tenant%20%2F%20a/invitations', expect.objectContaining({ method: 'POST', credentials: 'include', body: JSON.stringify({ email: 'a@example.test', role: 'member' }) }))
  })
  it('rejects missing, malformed or credentialed links', async () => {
    for (const body of [{}, { acceptLink: 'http://[' }, { acceptLink: 'https://user:pass@example.test/' }, { acceptLink: 'javascript:alert(1)' }]) {
      await expect(createInvitationClient(vi.fn<typeof fetch>().mockResolvedValue(json(body))).create('t', { email: 'a@example.test', role: 'member' })).rejects.toMatchObject({ kind: 'invalid-response' })
    }
  })
  it.each([[401, 'unauthorized'], [403, 'forbidden'], [409, 'conflict'], [503, 'unavailable']] as const)('classifies HTTP %i', async (status, kind) => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValue(json({}, status))
    await expect(createInvitationClient(fetcher).create('t', { email: 'a@example.test', role: 'admin' })).rejects.toMatchObject({ kind, status })
    expect(fetcher).toHaveBeenCalledTimes(1)
  })
  it('does not retry an ambiguous network failure', async () => {
    const fetcher = vi.fn<typeof fetch>().mockRejectedValue(new TypeError('lost response'))
    await expect(createInvitationClient(fetcher).create('t', { email: 'a@example.test', role: 'member' })).rejects.toMatchObject({ kind: 'offline' })
    expect(fetcher).toHaveBeenCalledTimes(1)
  })
  it('posts acceptance and revokes using encoded paths', async () => {
    const fetcher = vi.fn<typeof fetch>().mockImplementation(async () => json({ accepted: true, tenantId: 't', requiresLogin: true, revoked: true }))
    const client = createInvitationClient(fetcher)
    await client.accept({ token: 'secret', name: 'A', password: 'password' })
    await client.revoke('t', 'id / one')
    expect(fetcher.mock.calls[0][0]).toBe('/api/v1/invitations/accept')
    expect(fetcher.mock.calls[1][0]).toBe('/api/v1/tenants/t/invitations/id%20%2F%20one')
  })
})
describe('frozen response validation', () => {
  it('drops extra secret fields from list and rejects unknown status', async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValueOnce(json({ invitations: [{ ...summary, token: 'secret', acceptLink: '/invite#token=secret' }] })).mockResolvedValueOnce(json({ invitations: [{ ...summary, status: 'unknown' }] }))
    const client = createInvitationClient(fetcher)
    expect(await client.list('t')).toEqual([summary])
    await expect(client.list('t')).rejects.toMatchObject({ kind: 'invalid-response' })
  })
  it('requires the explicit acceptance receipt', async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValue(json({ accepted: true, tenantId: 't' }))
    await expect(createInvitationClient(fetcher).accept({ token: 'x' })).rejects.toMatchObject({ kind: 'invalid-response' })
  })
})
