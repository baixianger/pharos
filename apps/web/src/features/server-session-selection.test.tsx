// @vitest-environment jsdom
import { cleanup, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { afterEach, expect, it, vi } from 'vitest'
import { ServerSessionSelection } from './server-session-selection'
vi.mock('./session-workspace', () => ({ SessionWorkspace: ({ selection }: { selection: { nodeId: string; sessionId: string } }) => <div>{selection.nodeId}/{selection.sessionId}</div> }))
afterEach(() => { cleanup(); vi.restoreAllMocks() })
it('opens only the selected canonical session in Server inventory', async () => {
  const fetcher = vi.spyOn(globalThis, 'fetch').mockResolvedValue(Response.json({ nodeId: 'n', inventoryStale: false, staleProviders: [], snapshotId: 'snap', asOf: '2026-01-01T00:00:00Z', nextCursor: null, sourceComplete: false, sessions: [{ nodeId: 'n', sessionId: 's', title: 'Real', agentType: 'codex', status: 'idle', updatedAt: '2026-01-01T00:00:00Z' }] }))
  render(<QueryClientProvider client={new QueryClient()}><ServerSessionSelection tenant="t" principal="p" revision={1} nodeId="n" sessionId="s" /></QueryClientProvider>)
  expect(await screen.findByText('n/s')).toBeTruthy()
  expect(String(fetcher.mock.calls[0][0])).toBe('/api/v1/tenants/t/nodes/n/sessions/s')
  expect(fetcher.mock.calls[0][1]).toMatchObject({ credentials: 'include' })
})
it('does not open a session absent from inventory', async () => {
  const fetcher = vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response('{}', { status: 404 }))
  render(<QueryClientProvider client={new QueryClient()}><ServerSessionSelection tenant="t" principal="p" revision={1} nodeId="n" sessionId="missing" /></QueryClientProvider>)
  expect(await screen.findByText('Session unavailable')).toBeTruthy()
  expect(fetcher).toHaveBeenCalledTimes(1)
})

it('keeps selected metadata scoped to authorization revision and independent of recent lists', async () => {
  const client = new QueryClient()
  client.setQueryData(['hosted-session-metadata', 't', 'p', 'n', 'old', 1], { nodeId: 'n', sessions: [{ nodeId: 'n', sessionId: 'old', title: 'Older archived work', archived: true, agentType: 'codex', status: 'idle', updatedAt: '2025-01-01T00:00:00Z' }] })
  const fetcher = vi.spyOn(globalThis, 'fetch').mockRejectedValue(new Error('Unexpected duplicate inventory read'))
  const view = render(<QueryClientProvider client={client}><ServerSessionSelection tenant="t" principal="p" revision={1} nodeId="n" sessionId="old" /></QueryClientProvider>)
  expect(await screen.findByText('n/old')).toBeTruthy()
  expect(fetcher).not.toHaveBeenCalled()
  view.rerender(<QueryClientProvider client={client}><ServerSessionSelection tenant="t" principal="p" revision={2} nodeId="n" sessionId="old" /></QueryClientProvider>)
  expect(await screen.findByText('Session unavailable')).toBeTruthy()
  expect(fetcher).toHaveBeenCalledTimes(1)
})
