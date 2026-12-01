// @vitest-environment jsdom
import { cleanup, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { afterEach, expect, it, vi } from 'vitest'
import { ServerSessionSelection } from './server-session-selection'
vi.mock('./session-workspace', () => ({ SessionWorkspace: ({ selection }: { selection: { nodeId: string; sessionId: string } }) => <div>{selection.nodeId}/{selection.sessionId}</div> }))
afterEach(() => { cleanup(); vi.restoreAllMocks() })
it('opens only the selected canonical session in Server inventory', async () => {
  const fetcher = vi.spyOn(globalThis, 'fetch').mockResolvedValue(Response.json({ nodeId: 'n', inventoryStale: false, staleProviders: [], sessions: [{ nodeId: 'n', sessionId: 's', title: 'Real', agentType: 'codex', status: 'idle', updatedAt: '2026-01-01T00:00:00Z' }] }))
  render(<QueryClientProvider client={new QueryClient()}><ServerSessionSelection tenant="t" principal="p" revision={1} nodeId="n" sessionId="s" /></QueryClientProvider>)
  expect(await screen.findByText('n/s')).toBeTruthy()
  expect(String(fetcher.mock.calls[0][0])).toContain('/tenants/t/nodes/n/inventory')
  expect(fetcher.mock.calls[0][1]).toMatchObject({ credentials: 'include' })
})
it('does not open a session absent from inventory', async () => {
  vi.spyOn(globalThis, 'fetch').mockResolvedValue(Response.json({ nodeId: 'n', inventoryStale: false, staleProviders: [], sessions: [] }))
  render(<QueryClientProvider client={new QueryClient()}><ServerSessionSelection tenant="t" principal="p" revision={1} nodeId="n" sessionId="missing" /></QueryClientProvider>)
  expect(await screen.findByText('Session unavailable')).toBeTruthy()
})
