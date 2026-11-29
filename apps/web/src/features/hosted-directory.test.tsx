// @vitest-environment jsdom
import { afterEach, expect, it, vi, type ReactNode } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { SidebarProvider } from '@/components/ui/sidebar'
import { HostedDirectory } from './hosted-directory'
Object.defineProperty(window, 'matchMedia', { writable: true, value: () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }) })
afterEach(() => { cleanup(); vi.restoreAllMocks() })
function mount(ui: ReactNode) {
  return render(<QueryClientProvider client={new QueryClient()}><SidebarProvider>{ui}</SidebarProvider></QueryClientProvider>)
}
it('groups explicitly shared sessions by machine or project without inventing a mapping', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => new Response(JSON.stringify(String(input).endsWith('/nodes') ? { nodes: [{ nodeId: 'n', displayName: 'Desk', ownerPrincipalId: 'u', presence: 'stale', lastSeenAt: 1 }] } : { sessions: [{ sessionRef: 'opaque', nodeId: 'n', name: 'Shared work', providerType: null, projectRef: null, ownerPrincipalId: 'u', channelIds: [], presence: 'stale', lastSeenAt: 1 }] })))
  const select = vi.fn()
  mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={[]} mode="sessions" onSelectSession={select} />)
  expect(await screen.findByRole('button', { name: 'Shared work' })).toBeTruthy(); expect(screen.getByText('Unknown project')).toBeTruthy(); expect(screen.getByText('Desk')).toBeTruthy()
  fireEvent.click(screen.getByRole('radio', { name: 'Project' })); expect(screen.getByText('Unknown project')).toBeTruthy(); expect(screen.getByText('Desk')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Shared work' })); expect(select).toHaveBeenCalledWith(expect.objectContaining({ nodeId: 'n', sessionRef: 'opaque' }))
})
it('groups local sessions only by a unique exact authorized machine and workspace location', async () => {
  const owner = { source: 'node-owner' as const, endpoint: 'https://owner.test', principalId: 'u', hostId: 'm', authorizationRevision: '1', bearerToken: 'secret' }
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => { const p = String(input); if (p.includes('/api/v1/machines/')) return new Response(JSON.stringify({ machineId: 'm', inventoryStale: false, staleProviders: [], snapshotId: 'snap', asOf: '2026-01-01T00:00:00Z', nextCursor: null, sourceComplete: false, sessions: [{ sessionId: '1', machineId: 'm', title: 'Exact', workspacePath: '/work/a', agentType: 'codex', status: 'idle', updatedAt: '2026-01-01T00:00:00Z' }, { sessionId: '2', machineId: 'm', title: 'Ambiguous', workspacePath: '/work/b', agentType: 'codex', status: 'idle', updatedAt: '2026-01-01T00:00:00Z' }, { sessionId: '3', machineId: 'm', title: 'Unknown', workspacePath: '/work/a/sub', agentType: 'codex', status: 'idle', updatedAt: '2026-01-01T00:00:00Z' }] })); return new Response(JSON.stringify(p.endsWith('/nodes') ? { nodes: [] } : { sessions: [] })) })
  const projects = [{ projectId: 'a', name: 'Project A', locations: [{ hostId: 'm', path: '/work/a' }] }, { projectId: 'b', name: 'Project B', locations: [{ hostId: 'm', path: '/work/b' }] }, { projectId: 'c', name: 'Project C', locations: [{ hostId: 'm', path: '/work/b' }] }]; mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={projects} mode="sessions" owner={owner} ownerScope="scope" />); await screen.findByRole('button', { name: 'Exact' }); expect(screen.getByText('Project A')).toBeTruthy(); expect(screen.getByText('Unknown project')).toBeTruthy(); expect(screen.getByText('Partial inventory')).toBeTruthy(); expect(screen.queryByText('Project B')).toBeNull(); fireEvent.click(screen.getByRole('radio', { name: 'Project' })); expect(screen.getByText('Project A')).toBeTruthy(); expect(screen.getByRole('button', { name: 'Ambiguous' })).toBeTruthy(); expect(document.body.textContent).not.toContain('/work/a')
})
it('separates machine open from folder collapse in both group modes', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => new Response(JSON.stringify(String(input).endsWith('/nodes') ? { nodes: [{ nodeId: 'n', displayName: 'Desk', ownerPrincipalId: 'u', presence: 'recent', lastSeenAt: 1 }] } : { sessions: [{ sessionRef: 'opaque', nodeId: 'n', name: 'Shared work', providerType: 'codex', projectRef: 'p', ownerPrincipalId: 'u', channelIds: [], presence: 'recent', lastSeenAt: 1 }] })))
  const select = vi.fn(), user = userEvent.setup(); mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={[{ projectId: 'p', name: 'Project' }]} mode="sessions" onSelectNode={select} />); await screen.findByRole('button', { name: 'Shared work' }); expect(screen.getByRole('button', { name: 'Shared work' }).querySelector('img')?.getAttribute('data-icon')).toBe('inline-start'); const folder = screen.getByRole('button', { name: 'Desk' }); expect(folder.getAttribute('aria-expanded')).toBe('true'); await user.click(screen.getByRole('button', { name: 'Open machine Desk' })); expect(select).toHaveBeenCalledTimes(1); expect(folder.getAttribute('aria-expanded')).toBe('true'); folder.focus(); await user.keyboard('{Enter}'); expect(screen.queryByRole('button', { name: 'Shared work' })).toBeNull(); expect(select).toHaveBeenCalledTimes(1); await user.keyboard(' '); expect(screen.getByRole('button', { name: 'Shared work' })).toBeTruthy(); await user.click(screen.getByRole('radio', { name: 'Project' })); const second = screen.getByRole('button', { name: 'Desk' }); second.focus(); await user.keyboard(' '); expect(screen.queryByRole('button', { name: 'Shared work' })).toBeNull(); await user.keyboard('{Enter}'); expect(screen.getByRole('button', { name: 'Shared work' })).toBeTruthy(); expect(select).toHaveBeenCalledTimes(1)
})

it('shows the empty component only after an empty successful directory response', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => new Response(JSON.stringify(String(input).endsWith('/nodes') ? { nodes: [] } : { sessions: [] })))
  mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={[]} mode="sessions" />)
  const title = await screen.findByText('No sessions.'); expect(title.closest('[data-slot="empty"]')).toBeTruthy()
})

it('labels an empty machine directory correctly', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => new Response(JSON.stringify(String(input).endsWith('/nodes') ? { nodes: [] } : { sessions: [] })))
  mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={[]} mode="machines" />)
  expect(await screen.findByText('No machines.')).toBeTruthy(); expect(screen.queryByText('No sessions.')).toBeNull()
})
it('lists machines flat with presence and opens the node', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => new Response(JSON.stringify(String(input).endsWith('/nodes') ? { nodes: [{ nodeId: 'n', displayName: 'Desk', ownerPrincipalId: 'u', presence: 'recent', lastSeenAt: 1 }] } : { sessions: [{ sessionRef: 'opaque', nodeId: 'n', name: 'Shared work', providerType: null, projectRef: null, ownerPrincipalId: 'u', channelIds: [], presence: 'stale', lastSeenAt: 1 }] })))
  const select = vi.fn()
  mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={[]} mode="machines" onSelectNode={select} />)
  expect(await screen.findByRole('button', { name: 'Desk' })).toBeTruthy()
  expect(screen.getByText('recent')).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Shared work' })).toBeNull()
  expect(screen.queryByRole('radiogroup', { name: 'Group shared directory' })).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Desk' }))
  expect(select).toHaveBeenCalledWith(expect.objectContaining({ nodeId: 'n', displayName: 'Desk' }))
})
it.each(['pending', 'error', 'partial', 'stale', 'complete'])('reports local %s inventory without a false empty state', async state => {
  const owner = { source: 'node-owner' as const, endpoint: 'https://owner.test', principalId: 'u', hostId: 'm', authorizationRevision: '1', bearerToken: 'secret' }
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => { if (String(input).includes('/api/v1/machines/')) { if (state === 'pending') return new Promise<Response>(() => { }); if (state === 'error') return new Response('', { status: 500 }); return new Response(JSON.stringify({ machineId: 'm', inventoryStale: state === 'stale', staleProviders: [], snapshotId: 'snap', asOf: '2026-01-01T00:00:00Z', nextCursor: null, sourceComplete: state !== 'partial', sessions: [] })) } return new Response(JSON.stringify(String(input).endsWith('/nodes') ? { nodes: [] } : { sessions: [] })) })
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}><SidebarProvider><HostedDirectory tenant="t" principal="u" revision={1} projects={[]} mode="sessions" owner={owner} ownerScope="scope" /></SidebarProvider></QueryClientProvider>)
  if (state === 'complete') { expect(await screen.findByText('No sessions.')).toBeTruthy() } else { await screen.findByText(state === 'error' ? 'Local sessions unavailable.' : state === 'pending' ? 'Loading…' : 'Partial inventory'); expect(screen.queryByText('No sessions.')).toBeNull() }
  expect(screen.getByRole('button', { name: 'Refresh' })).toBeTruthy(); if (state === 'error') expect(screen.getByRole('button', { name: 'Retry local' })).toBeTruthy()
})
