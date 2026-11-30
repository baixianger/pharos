import { describe, expect, it, vi } from 'vitest'
import { createHostedClient } from './hosted-collaboration'
const json = (x: unknown, status = 200) => new Response(JSON.stringify(x), { status })
const row = { threadId: 'th', objective: 'work', state: 'ready', revision: 1, result: null, resultDigest: null, reviewPolicy: 'required' }
describe('hosted tenant contract', () => {
  it('uses cookies, encoded tenant IDs and an idempotency key', async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValue(json({ id: 'c', name: 'C' }))
    await createHostedClient(fetcher).createChannel('t / one', 'C', 'key')
    expect(fetcher).toHaveBeenCalledWith('/api/v1/tenants/t%20%2F%20one/channels', expect.objectContaining({ credentials: 'include', method: 'POST', headers: expect.objectContaining({ 'Idempotency-Key': 'key' }) }))
  })
  it('rejects a wrong scope and malformed task mutation receipt as uncertain', async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValueOnce(json({ threads: [{ id: 'th', channelId: 'other', title: 'x' }] })).mockResolvedValueOnce(json({ error: 'bad' }))
    const client = createHostedClient(fetcher)
    await expect(client.threads('t', 'c')).rejects.toThrow('Channel mismatch')
    await expect(client.createTask('t', 'th', 'work', 'required', 'k')).rejects.toMatchObject({ uncertain: true })
  })
  it('requires a positive revision and a valid paired result digest', async () => {
    for (const item of [{ ...row, revision: 0 }, { ...row, result: 'x', resultDigest: null }, { ...row, result: 'x', resultDigest: 'bad' }]) {
      const client = createHostedClient(vi.fn<typeof fetch>().mockResolvedValue(json(item)))
      await expect(client.getTask('t', 'th')).rejects.toThrow()
    }
  })
  it('keeps 5xx and network write outcomes unknown without retries', async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValueOnce(json({}, 503)).mockRejectedValueOnce(new TypeError('lost'))
    const client = createHostedClient(fetcher)
    await expect(client.sendMessage('t', 'th', 'hello', 'same')).rejects.toMatchObject({ uncertain: true })
    await expect(client.sendMessage('t', 'th', 'hello', 'same')).rejects.toMatchObject({ uncertain: true })
    expect(fetcher).toHaveBeenCalledTimes(2)
    expect(fetcher.mock.calls.map(call => (call[1]?.headers as Record<string, string>)['Idempotency-Key'])).toEqual(['same', 'same'])
  })
  it('only accepts typed execution targets', async () => {
    const target = { nodeId: 'n', grantId: 'g', sessionRef: 's', projectRef: null, revision: 1, expiresAt: 2000000000 }
    const fetcher = vi.fn<typeof fetch>().mockResolvedValueOnce(json({ targets: [target] })).mockResolvedValueOnce(json({ targets: [{ ...target, revision: 0 }] }))
    expect(await createHostedClient(fetcher).targets('t', 'c')).toEqual([target])
    await expect(createHostedClient(fetcher).targets('t', 'c')).rejects.toThrow()
  })
})

describe('trusted message actor', () => {
  it('parses user and agent identities without merging owner or session', async () => {
    const rows = [
      { id: 'm1', threadId: 'th', author: { kind: 'user', actorId: 'user-id', ownerPrincipalId: 'owner-id', sessionRef: null }, body: 'hello' },
      { id: 'm2', threadId: 'th', author: { kind: 'agent', actorId: 'agent-id', ownerPrincipalId: 'owner-id', sessionRef: 'session-id' }, body: 'working' },
    ]
    const fetcher = vi.fn<typeof fetch>().mockResolvedValueOnce(json({ messages: rows })).mockResolvedValueOnce(json(rows[1]))
    const client = createHostedClient(fetcher)
    expect(await client.messages('t', 'th')).toEqual(rows)
    expect((await client.sendMessage('t', 'th', 'working', 'key')).author).toEqual(rows[1].author)
  })
  it.each(['legacy-user', { kind: 'bot', actorId: 'a', ownerPrincipalId: 'o' }, { kind: 'agent', actorId: 'a' }, { kind: 'user', actorId: 'a', ownerPrincipalId: 'o' }, { kind: 'agent', actorId: 'a', ownerPrincipalId: 'o', sessionRef: 4 }])('rejects untrusted actor shape %j', async author => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValue(json({ messages: [{ id: 'm', threadId: 'th', author, body: 'x' }] }))
    await expect(createHostedClient(fetcher).messages('t', 'th')).rejects.toThrow('Invalid server response')
  })
})

it('drops internal membership identity from parsed authors', async () => {
  const fetcher = vi.fn<typeof fetch>().mockResolvedValue(json({ messages: [{ id: 'm', threadId: 'th', author: { kind: 'agent', actorId: 'agent', ownerPrincipalId: 'owner', sessionRef: null, membership_instance: 'internal-secret' }, body: 'x' }] }))
  expect((await createHostedClient(fetcher).messages('t', 'th'))[0].author).toEqual({ kind: 'agent', actorId: 'agent', ownerPrincipalId: 'owner', sessionRef: null })
})
it('parses channel member actors and retains unknown roles without granting meaning', async () => {
  const fetcher = vi.fn<typeof fetch>().mockResolvedValue(json({ members: [{ kind: 'agent', actorId: 'agent', ownerPrincipalId: 'owner', sessionRef: null, role: 'future-role', membership_instance: 'hidden' }] }))
  expect(await createHostedClient(fetcher).members('tenant / one', 'channel / one')).toEqual([{ kind: 'agent', actorId: 'agent', ownerPrincipalId: 'owner', sessionRef: null, role: 'future-role' }])
  expect(fetcher.mock.calls[0][0]).toBe('/api/v1/tenants/tenant%20%2F%20one/channels/channel%20%2F%20one/members')
})
describe('channel main stream', () => {
  const row = { id: 'm', channelId: 'c', author: { kind: 'user', actorId: 'u', ownerPrincipalId: 'u', sessionRef: null }, body: 'hello', replyToMessageId: null }
  it('loads the latest and earlier pages in the channel scope', async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValueOnce(json({ messages: [row], previousCursor: 'm' })).mockResolvedValueOnce(json({ messages: [], previousCursor: null }))
    const client = createHostedClient(fetcher)
    expect(await client.channelMessages('t', 'c', null)).toEqual({ messages: [row], previousCursor: 'm' })
    await client.channelMessages('t', 'c', 'm')
    expect(fetcher.mock.calls.map(([url]) => url)).toEqual(['/api/v1/tenants/t/channels/c/messages?window=latest', '/api/v1/tenants/t/channels/c/messages?window=latest&before=m'])
  })
  it('rejects a message from a different channel on send', async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValue(json({ ...row, channelId: 'other' }))
    await expect(createHostedClient(fetcher).sendChannelMessage('t', 'c', 'hello', 'k')).rejects.toMatchObject({ uncertain: true })
  })
})

it('reads bounded Thread pages and rejects foreign Thread messages', async () => {
  const item = { id: 'm', threadId: 'th', author: { kind: 'user', actorId: 'u', ownerPrincipalId: 'u', sessionRef: null }, body: 'hello' }
  const fetcher = vi.fn<typeof fetch>()
    .mockResolvedValueOnce(json({ messages: [item], previousCursor: 'm' }))
    .mockResolvedValueOnce(json({ messages: [], nextCursor: null }))
    .mockResolvedValueOnce(json({ messages: [{ ...item, threadId: 'other' }], previousCursor: null }))
  const client = createHostedClient(fetcher)
  expect(await client.messagePage('t', 'th', {})).toEqual({ messages: [item], cursor: 'm' })
  expect(await client.messagePage('t', 'th', { after: 'm' })).toEqual({ messages: [], cursor: null })
  await expect(client.messagePage('t', 'th', { before: 'm' })).rejects.toThrow('Thread mismatch')
  expect(fetcher.mock.calls.map(([url]) => url)).toEqual([
    '/api/v1/tenants/t/threads/th/messages?window=latest',
    '/api/v1/tenants/t/threads/th/messages?after=m',
    '/api/v1/tenants/t/threads/th/messages?window=latest&before=m',
  ])
})

it('requires explicit acceptance of a dispatch', async () => {
  const fetcher = vi.fn<typeof fetch>()
    .mockResolvedValueOnce(json({ operationId: 'op', dispatchAcceptance: 'accepted' }))
    .mockResolvedValueOnce(json({ operationId: 'op' }))
  const client = createHostedClient(fetcher)
  expect(await client.dispatch('t', 'th', 'node', 'grant', 1, 'key')).toEqual({ operationId: 'op' })
  await expect(client.dispatch('t', 'th', 'node', 'grant', 1, 'key')).rejects.toMatchObject({ uncertain: true })
})
