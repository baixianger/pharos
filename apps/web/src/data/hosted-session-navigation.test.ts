import { expect, it, vi } from 'vitest'
import { readRecentProjectSessions } from './hosted-session-navigation'
import { MachineReadError, type LocalSession, type MachineInventory, type MachineReader } from './machine-read'

const at = '2026-01-01T00:00:00Z'
const row = (sessionId: string, workspacePath = '/work/project'): LocalSession => ({ nodeId: 'n', sessionId, workspacePath, title: sessionId, agentType: 'codex', status: 'idle', updatedAt: at })
const page = (sessions: LocalSession[], nextCursor: string | null): MachineInventory => ({ nodeId: 'n', inventoryStale: true, staleProviders: ['codex'], sourceComplete: false, transportTruncated: true, snapshotId: 'snapshot', asOf: at, sessions, nextCursor })
const reader = (sessions: MachineReader['sessions']): MachineReader => ({ scopeKey: 'n', nodeId: 'n', sessions, usage: vi.fn() })

it('stops after three location matches even when the mirror has another page', async () => {
  const sessions = vi.fn().mockResolvedValue(page([row('a'), row('b'), row('c')], 'next'))
  const result = await readRecentProjectSessions(reader(sessions), '/work/project', () => true, new AbortController().signal)
  expect(result.sessions.map(s => s.sessionId)).toEqual(['a', 'b', 'c'])
  expect(result).toMatchObject({ inventoryStale: true, sourceComplete: false, transportTruncated: true })
  expect(sessions).toHaveBeenCalledTimes(1)
})

it('skips nested Projects and repeats the exact location query when continuing', async () => {
  const sessions = vi.fn()
    .mockResolvedValueOnce(page([row('nested', '/work/project/child')], 'next'))
    .mockResolvedValueOnce(page([row('a'), row('b'), row('c')], 'unread'))
  const signal = new AbortController().signal
  const result = await readRecentProjectSessions(reader(sessions), '/work/project', s => s.workspacePath === '/work/project', signal)
  expect(result.sessions.map(s => s.sessionId)).toEqual(['a', 'b', 'c'])
  expect(sessions).toHaveBeenNthCalledWith(2, signal, { archived: 'hide', limit: 3, workspacePath: '/work/project', cursor: 'next' })
  expect(sessions).toHaveBeenCalledTimes(2)
})

it('does not silently restart an expired snapshot or mix two snapshots', async () => {
  const next = page([row('b')], null)
  for (const failure of [new MachineReadError('snapshot-expired', 'expired'), { ...next, snapshotId: 'replacement' }]) {
    const sessions = vi.fn().mockResolvedValueOnce(page([row('a')], 'next'))
    if (failure instanceof Error) sessions.mockRejectedValueOnce(failure)
    else sessions.mockResolvedValueOnce(failure)
    await expect(readRecentProjectSessions(reader(sessions), '/work/project', () => true, new AbortController().signal)).rejects.toMatchObject({ kind: failure instanceof Error ? 'snapshot-expired' : 'invalid-response' })
    expect(sessions).toHaveBeenCalledTimes(2)
  }
})

it('caps scans of a broad parent location instead of draining the mirror or showing false empty success', async () => {
  const sessions = vi.fn().mockImplementation(async () => page([row(`child-${sessions.mock.calls.length}`, '/work/project/child')], `next-${sessions.mock.calls.length}`))
  await expect(readRecentProjectSessions(reader(sessions), '/work/project', () => false, new AbortController().signal)).rejects.toMatchObject({ kind: 'unsupported' })
  expect(sessions).toHaveBeenCalledTimes(20)
})
