import { expect, it, vi } from 'vitest'
import { createHostedClient } from './hosted-collaboration'

it('loads every task page and preserves execution and review history', async () => {
  const task = { threadId: 'th', objective: 'Work', state: 'awaiting_review', revision: 2, result: 'ok', resultDigest: 'a'.repeat(64), reviewPolicy: 'required', author: 'user:u', createdAt: 1, updatedAt: 2, attempts: [{ operationId: 'op', nodeId: 'mac', grantId: 'g', grantRevision: 1, sessionRef: 'session', projectRef: null, state: 'completed', leaseEpoch: 1, dispatcher: null }], reviews: [{ id: 'r', revision: 1, resultDigest: 'a'.repeat(64), reviewer: 'user:u', approved: false }] }
  const fetcher = vi.fn().mockResolvedValueOnce(Response.json({ tasks: [], nextCursor: 'cursor' })).mockResolvedValueOnce(Response.json({ tasks: [task], nextCursor: null }))
  const tasks = await createHostedClient(fetcher).tasks('tenant', 'channel')
  expect(fetcher).toHaveBeenCalledTimes(2)
  expect(String(fetcher.mock.calls[1][0])).toContain('before=cursor')
  expect(tasks[0]).toMatchObject({ author: 'user:u', attempts: [{ nodeId: 'mac', sessionRef: 'session', dispatcher: null }], reviews: [{ reviewer: 'user:u', approved: false }] })
})
it('rejects a repeated cursor rather than presenting a partial task list', async () => {
  const fetcher = vi.fn(async () => Response.json({ tasks: [], nextCursor: 'cursor' }))
  await expect(createHostedClient(fetcher).tasks('tenant', 'channel')).rejects.toThrow('Task list incomplete')
})
it('preserves a thread root message association', async () => {
  const fetcher = vi.fn(async () => Response.json({ threads: [{ id: 'thread', channelId: 'channel', title: 'Topic', rootMessageId: 'message' }] }))
  expect(await createHostedClient(fetcher).threads('tenant', 'channel', new AbortController().signal)).toMatchObject([{ id: 'thread', rootMessageId: 'message' }])
})
