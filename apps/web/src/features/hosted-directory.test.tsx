// @vitest-environment jsdom
import type { ReactNode } from 'react'
import { afterEach, expect, it, vi } from 'vitest'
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
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => new Response(JSON.stringify(String(input).endsWith('/nodes') ? { nodes: [{ nodeId: 'n', displayName: 'Desk', ownerPrincipalId: 'other', presence: 'stale', lastSeenAt: 1 }] } : { sessions: [{ sessionRef: 'opaque', nodeId: 'n', name: 'Shared work', providerType: null, projectRef: null, ownerPrincipalId: 'u', channelIds: [], presence: 'stale', lastSeenAt: 1 }] })))
  const select = vi.fn()
  mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={[]} mode="sessions" onSelectSession={select} />)
  expect(await screen.findByRole('button', { name: 'Shared work' })).toBeTruthy(); expect(screen.getByText('Unknown project')).toBeTruthy(); expect(screen.getByText('Desk')).toBeTruthy()
  fireEvent.click(screen.getByRole('radio', { name: 'Project' })); fireEvent.click(screen.getByRole('button', { name: 'Unknown project' })); expect(screen.getByText('Unknown project')).toBeTruthy(); expect(screen.getByText('Desk')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Shared work' })); expect(select).toHaveBeenCalledWith(expect.objectContaining({ nodeId: 'n', sessionRef: 'opaque' }))
})
it('groups local sessions only by a unique exact authorized machine and workspace location', async () => {
  const owner = { source: 'node-owner' as const, endpoint: 'https://owner.test', principalId: 'u', nodeId: 'm', authorizationRevision: '1', bearerToken: 'secret' }
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => { const p = String(input); if (p.includes('/api/v1/machines/')) return new Response(JSON.stringify({ machineId: 'm', inventoryStale: false, staleProviders: [], snapshotId: 'snap', asOf: '2026-01-01T00:00:00Z', nextCursor: null, sourceComplete: false, sessions: [{ sessionId: '1', machineId: 'm', title: 'Exact', workspacePath: '/work/a', agentType: 'codex', status: 'idle', updatedAt: '2026-01-01T00:00:00Z' }, { sessionId: '2', machineId: 'm', title: 'Ambiguous', workspacePath: '/work/b', agentType: 'codex', status: 'idle', updatedAt: '2026-01-01T00:00:00Z' }, { sessionId: '3', machineId: 'm', title: 'Unknown', workspacePath: '/work/a/sub', agentType: 'codex', status: 'idle', updatedAt: '2026-01-01T00:00:00Z' }] })); return new Response(JSON.stringify(p.endsWith('/nodes') ? { nodes: [] } : { sessions: [] })) })
  const projects = [{ projectId: 'a', name: 'Project A', locations: [{ nodeId: 'm', path: '/work/a' }] }, { projectId: 'b', name: 'Project B', locations: [{ nodeId: 'm', path: '/work/b' }] }, { projectId: 'c', name: 'Project C', locations: [{ nodeId: 'm', path: '/work/b' }] }]; mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={projects} mode="sessions" owner={owner} ownerScope="scope" />); await screen.findByRole('button', { name: 'Exact' }); expect(screen.getByText('Project A')).toBeTruthy(); expect(screen.getByText('Unknown project')).toBeTruthy(); expect(screen.getByText('Partial inventory')).toBeTruthy(); expect(screen.queryByText('Project B')).toBeNull(); fireEvent.click(screen.getByRole('radio', { name: 'Project' })); expect(screen.getByText('Project A')).toBeTruthy(); fireEvent.click(screen.getByRole('button', { name: 'Unknown project' })); expect(screen.getByRole('button', { name: 'Ambiguous' })).toBeTruthy(); expect(document.body.textContent).not.toContain('/work/a')
})
it('collapses machine folders without a separate open-machine control', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => new Response(JSON.stringify(String(input).endsWith('/nodes') ? { nodes: [{ nodeId: 'n', displayName: 'Desk', ownerPrincipalId: 'other', presence: 'recent', lastSeenAt: 1 }] } : { sessions: [{ sessionRef: 'opaque', nodeId: 'n', name: 'Shared work', providerType: 'codex', projectRef: 'p', ownerPrincipalId: 'u', channelIds: [], presence: 'recent', lastSeenAt: 1 }] })))
  const select = vi.fn(), user = userEvent.setup()
  mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={[{ projectId: 'p', name: 'Project' }]} mode="sessions" onSelectNode={select} />)
  await screen.findByRole('button', { name: 'Shared work' })
  expect(screen.queryByRole('button', { name: 'Open machine Desk' })).toBeNull()
  const folder = screen.getByRole('button', { name: 'Desk' })
  expect(folder.getAttribute('aria-expanded')).toBe('true')
  folder.focus()
  await user.keyboard('{Enter}')
  expect(screen.queryByRole('button', { name: 'Shared work' })).toBeNull()
  expect(select).not.toHaveBeenCalled()
  await user.keyboard(' ')
  expect(screen.getByRole('button', { name: 'Shared work' })).toBeTruthy()
})

it('shows the empty component only after an empty successful directory response', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => new Response(JSON.stringify(String(input).endsWith('/nodes') ? { nodes: [] } : { sessions: [] })))
  mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={[]} mode="sessions" />)
  const title = await screen.findByText('No sessions.'); expect(title.closest('[data-slot="empty"]')).toBeTruthy()
})

it('lists hosted inventory sessions and groups unregistered workspaces by folder name', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path = String(input)
    if (path.endsWith('/nodes')) {
      return new Response(JSON.stringify({ nodes: [{ nodeId: 'n', displayName: 'Desk', ownerPrincipalId: 'u', presence: 'recent', lastSeenAt: 1 }] }))
    }
    if (path.includes('/nodes/n/inventory')) {
      return new Response(JSON.stringify({
        machineId: 'n',
        inventoryStale: false,
        staleProviders: [],
        sessions: [
          { sessionId: 's1', machineId: 'n', title: 'Cursor work', workspacePath: '/Users/me/personal/pharos', agentType: 'cursor', status: 'idle', updatedAt: '2026-01-02T00:00:00Z' },
          { sessionId: 's2', machineId: 'n', title: 'Other', workspacePath: '/Users/me/other', agentType: 'codex', status: 'idle', updatedAt: '2026-01-01T00:00:00Z' },
        ],
      }))
    }
    return new Response(JSON.stringify({ sessions: [] }))
  })
  const select = vi.fn()
  mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={[]} mode="sessions" onSelectSession={select} />)
  expect(await screen.findByRole('button', { name: 'Cursor work' })).toBeTruthy()
  expect(screen.getByText('pharos')).toBeTruthy()
  expect(screen.getByText('other')).toBeTruthy()
  expect(screen.getByText('Desk')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Cursor work' }))
  expect(select).toHaveBeenCalledWith(expect.objectContaining({ nodeId: 'n', sessionRef: 's1', name: 'Cursor work' }))
})

it('labels an empty machine directory correctly', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => new Response(JSON.stringify(String(input).endsWith('/nodes') ? { nodes: [] } : { sessions: [] })))
  mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={[]} mode="machines" />)
  expect(await screen.findByText('No machines.')).toBeTruthy(); expect(screen.queryByText('No sessions.')).toBeNull()
})
it('lists machines flat with presence and opens the node', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => new Response(JSON.stringify(String(input).endsWith('/nodes') ? { nodes: [{ nodeId: 'n', displayName: 'Desk', ownerPrincipalId: 'other', presence: 'recent', lastSeenAt: 1 }] } : { sessions: [{ sessionRef: 'opaque', nodeId: 'n', name: 'Shared work', providerType: null, projectRef: null, ownerPrincipalId: 'u', channelIds: [], presence: 'stale', lastSeenAt: 1 }] })))
  const select = vi.fn()
  mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={[]} mode="machines" onSelectNode={select} />)
  expect(await screen.findByRole('button', { name: 'Desk' })).toBeTruthy()
  expect(screen.getByText('Recent')).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Shared work' })).toBeNull()
  expect(screen.queryByRole('radiogroup', { name: 'Group shared directory' })).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Desk' }))
  expect(select).toHaveBeenCalledWith(expect.objectContaining({ nodeId: 'n', displayName: 'Desk' }))
})
it.each(['pending', 'error', 'partial', 'stale', 'complete'])('reports local %s inventory without a false empty state', async state => {
  const owner = { source: 'node-owner' as const, endpoint: 'https://owner.test', principalId: 'u', nodeId: 'm', authorizationRevision: '1', bearerToken: 'secret' }
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => { if (String(input).includes('/api/v1/machines/')) { if (state === 'pending') return new Promise<Response>(() => { }); if (state === 'error') return new Response('', { status: 500 }); return new Response(JSON.stringify({ machineId: 'm', inventoryStale: state === 'stale', staleProviders: [], snapshotId: 'snap', asOf: '2026-01-01T00:00:00Z', nextCursor: null, sourceComplete: state !== 'partial', sessions: [] })) } return new Response(JSON.stringify(String(input).endsWith('/nodes') ? { nodes: [] } : { sessions: [] })) })
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}><SidebarProvider><HostedDirectory tenant="t" principal="u" revision={1} projects={[]} mode="sessions" owner={owner} ownerScope="scope" /></SidebarProvider></QueryClientProvider>)
  if (state === 'complete') { expect(await screen.findByText('No sessions.')).toBeTruthy() } else { await screen.findByText(state === 'error' ? 'Local sessions unavailable.' : state === 'pending' ? 'Loading…' : 'Partial inventory'); expect(screen.queryByText('No sessions.')).toBeNull() }
  expect(screen.getByRole('button', { name: 'Refresh' })).toBeTruthy(); if (state === 'error') expect(screen.getByRole('button', { name: 'Retry local' })).toBeTruthy()
})

it('bounds each top-level group to three active sessions without polling historical rows', async () => {
  const nodes = ['a', 'b'].map(nodeId => ({ nodeId, displayName: `Machine ${nodeId}`, ownerPrincipalId: 'u', presence: 'recent', lastSeenAt: 1 }))
  const fetcher = vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path = String(input)
    if (path.endsWith('/nodes')) return Response.json({ nodes })
    const nodeId = nodes.find(node => path.includes(`/nodes/${node.nodeId}/inventory`))?.nodeId
    if (nodeId) {
      const params = new URL(path, 'https://server.test').searchParams
      expect(params.get('archived')).toBe('hide')
      expect(params.get('limit')).toBe('3')
      const rows = [4, 3, 2, 1].map(i => ({ machineId: nodeId, sessionId: `${nodeId}${i}`, title: `${nodeId}${i}`, agentType: 'codex', status: 'idle', archived: false, workspacePath: i % 2 ? '/work/p' : '/work/q', updatedAt: `2026-01-0${i}T00:00:00Z` }))
      const filtered = rows.filter(row => !params.has('workspacePath') || row.workspacePath === params.get('workspacePath')).slice(0, 3)
      return Response.json({ machineId: nodeId, inventoryStale: false, staleProviders: [], sessions: filtered })
    }
    return Response.json(path.endsWith('/discovered-projects') ? { machineId: nodes.find(n => path.includes(`/nodes/${n.nodeId}/`))?.nodeId, projects: [] } : { sessions: [] })
  })
  const more = vi.fn()
  mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={[{ projectId: 'p', name: 'P', locations: nodes.map(n => ({ nodeId: n.nodeId, path: '/work/p' })) }, { projectId: 'q', name: 'Q', locations: nodes.map(n => ({ nodeId: n.nodeId, path: '/work/q' })) }]} mode="sessions" onMoreSessions={more} selectedSession={{ nodeId: 'a', sessionId: 'a1' }} />)
  await screen.findByRole('button', { name: 'b4' })
  for (const id of ['a4', 'a3', 'a2', 'b4', 'b3', 'b2']) expect(screen.getByRole('button', { name: id })).toBeTruthy()
  for (const id of ['a1', 'b1', 'a5', 'b5']) expect(screen.queryByRole('button', { name: id })).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'More sessions on Machine a' }))
  expect(more).toHaveBeenLastCalledWith(expect.objectContaining({ nodeId: 'a' }), undefined)
  fireEvent.click(screen.getByRole('radio', { name: 'Project' }))
  fireEvent.click(screen.getByRole('button', { name: 'P' }))
  await screen.findByRole('button', { name: 'a3' })
  expect(['a1', 'a3', 'b1', 'b3'].filter(id => screen.queryByRole('button', { name: id }))).toHaveLength(3)
  fireEvent.click(screen.getByRole('button', { name: 'Q' }))
  await screen.findByRole('button', { name: 'a4' })
  expect(['a2', 'a4', 'b2', 'b4'].filter(id => screen.queryByRole('button', { name: id }))).toHaveLength(3)
  fireEvent.click(screen.getByRole('button', { name: 'More sessions on Machine a in P' }))
  expect(more).toHaveBeenLastCalledWith(expect.objectContaining({ nodeId: 'a' }), ['/work/p'])
  expect(fetcher.mock.calls.some(([input]) => String(input).endsWith('/status'))).toBe(false)
})

it('does not duplicate owner sessions or reintroduce an archived inventory row from the shared directory', async () => {
  const owner = { source: 'node-owner' as const, endpoint: 'https://owner.test', principalId: 'u', nodeId: 'n', authorizationRevision: '1', bearerToken: 'secret' }
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path = String(input)
    if (path.includes('/api/v1/machines/n/sessions') || path.includes('/inventory?')) return Response.json({ machineId: 'n', inventoryStale: false, staleProviders: [], sessions: ['active', 'archived'].map(id => ({ machineId: 'n', sessionId: id, title: id, archived: id === 'archived', agentType: 'codex', status: 'idle', updatedAt: '2026-01-01T00:00:00Z' })) })
    if (path.endsWith('/nodes')) return Response.json({ nodes: [{ nodeId: 'n', displayName: 'Desk', ownerPrincipalId: 'u', presence: 'recent', lastSeenAt: 1 }] })
    if (path.endsWith('/discovered-projects')) return Response.json({ machineId: 'n', projects: [] })
    return Response.json({ sessions: ['active', 'archived'].map(id => ({ nodeId: 'n', sessionRef: id, name: `shared ${id}`, providerType: 'codex', projectRef: null, ownerPrincipalId: 'u', channelIds: [], presence: 'unknown', lastSeenAt: 1 })) })
  })
  mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={[]} mode="sessions" owner={owner} />)
  expect(await screen.findByRole('button', { name: 'active' })).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'shared active' })).toBeNull()
  expect(screen.queryByRole('button', { name: /archived/ })).toBeNull()
  expect(screen.getAllByRole('button', { name: 'Desk' })).toHaveLength(1)
})

it('keeps a locally archived session hidden when the older cloud mirror still calls it active', async () => {
  const owner = { source: 'node-owner' as const, endpoint: 'https://owner.test', principalId: 'u', nodeId: 'n', authorizationRevision: '1', bearerToken: 'secret' }
  const row = (id: string, title: string, archived: boolean) => ({ machineId: 'n', sessionId: id, title, archived, agentType: 'codex', status: 'idle', updatedAt: '2026-01-01T00:00:00Z' })
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path = String(input)
    if (path.includes('/api/v1/machines/n/sessions')) return Response.json({ machineId: 'n', inventoryStale: false, staleProviders: [], sessions: [row('active', 'local active', false), row('archived', 'local archived', true)] })
    if (path.includes('/inventory?')) return Response.json({ machineId: 'n', inventoryStale: true, staleProviders: [], sessions: [row('active', 'cloud active', false), row('archived', 'cloud archived', false), row('cloud-only', 'cloud only', false)] })
    if (path.endsWith('/nodes')) return Response.json({ nodes: [{ nodeId: 'n', displayName: 'Desk', ownerPrincipalId: 'u', presence: 'recent', lastSeenAt: 1 }] })
    if (path.endsWith('/discovered-projects')) return Response.json({ machineId: 'n', projects: [] })
    return Response.json({ sessions: [] })
  })
  mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={[]} mode="sessions" owner={owner} />)
  await screen.findByRole('button', { name: 'local active' })
  // Both sources have arrived before checking the merge.
  await screen.findByRole('button', { name: 'cloud only' })
  expect(screen.queryByRole('button', { name: 'cloud archived' })).toBeNull()
  expect(screen.queryByRole('button', { name: 'local archived' })).toBeNull()
  expect(screen.queryByRole('button', { name: 'cloud active' })).toBeNull()
})

it('loads only an expanded Project location instead of querying every catalog folder', async () => {
  const projects = Array.from({ length: 150 }, (_, i) => ({ projectId: `p${i}`, name: `Project ${i}`, locations: [{ nodeId: 'n', path: `/work/p${i}` }] }))
  const fetcher = vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path = String(input)
    if (path.endsWith('/nodes')) return Response.json({ nodes: [{ nodeId: 'n', displayName: 'Desk', ownerPrincipalId: 'u', presence: 'recent', lastSeenAt: 1 }] })
    if (path.endsWith('/discovered-projects')) return Response.json({ machineId: 'n', projects: [] })
    if (path.includes('/inventory?')) return Response.json({ machineId: 'n', inventoryStale: false, staleProviders: [], snapshotId: 'snapshot', asOf: '2026-01-01T00:00:00Z', sourceComplete: false, nextCursor: 'do-not-drain', sessions: [3, 2, 1].map(i => ({ machineId: 'n', sessionId: `s${i}`, title: `Recent ${i}`, agentType: 'codex', status: 'idle', updatedAt: '2026-01-01T00:00:00Z', workspacePath: '/work/p149' })) })
    return Response.json({ sessions: [] })
  })
  mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={projects} group="project" mode="sessions" />)
  await screen.findByRole('button', { name: 'Project 149' })
  expect(fetcher.mock.calls.filter(([input]) => String(input).includes('/inventory'))).toHaveLength(0)
  fireEvent.click(screen.getByRole('button', { name: 'Project 149' }))
  expect(await screen.findByRole('button', { name: 'Recent 3' })).toBeTruthy()
  const reads = fetcher.mock.calls.filter(([input]) => String(input).includes('/inventory'))
  expect(reads).toHaveLength(1)
  expect(String(reads[0][0])).toBe('/api/v1/tenants/t/nodes/n/inventory?archived=hide&limit=3&workspacePath=%2Fwork%2Fp149')
})

it('does not refill an owned recent page from unfiltered stale sharing records', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path = String(input)
    if (path.endsWith('/nodes')) return Response.json({ nodes: [{ nodeId: 'n', displayName: 'Desk', ownerPrincipalId: 'u', presence: 'recent', lastSeenAt: 1 }] })
    if (path.endsWith('/discovered-projects')) return Response.json({ machineId: 'n', projects: [] })
    if (path.includes('/inventory?')) return Response.json({ machineId: 'n', inventoryStale: false, staleProviders: [], sessions: [{ machineId: 'n', sessionId: 'active', title: 'Active work', agentType: 'codex', status: 'idle', updatedAt: '2026-01-01T00:00:00Z' }] })
    return Response.json({ sessions: [{ nodeId: 'n', sessionRef: 'archived', name: 'Stale archived share', providerType: 'codex', projectRef: null, ownerPrincipalId: 'u', channelIds: [], presence: 'unknown', lastSeenAt: 1 }] })
  })
  mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={[]} mode="sessions" />)
  await screen.findByRole('button', { name: 'Active work' })
  expect(screen.queryByRole('button', { name: 'Stale archived share' })).toBeNull()
})

it('keeps an unfiltered Machine escape route when project locations cannot cover unknown workspaces', async () => {
  const node = { nodeId: 'n', displayName: 'Desk', ownerPrincipalId: 'u', presence: 'recent', lastSeenAt: 1 }
  const fetcher = vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path = String(input)
    if (path.endsWith('/nodes')) return Response.json({ nodes: [node] })
    if (path.endsWith('/discovered-projects')) return Response.json({ machineId: 'n', observation: { status: 'partial', source: 'scan' }, projects: [] })
    return Response.json({ sessions: [] })
  })
  const more = vi.fn()
  mount(<HostedDirectory tenant="t" principal="u" revision={1} projects={[]} mode="sessions" group="project" onMoreSessions={more} />)
  fireEvent.click(await screen.findByRole('button', { name: 'All sessions on Desk' }))
  expect(more).toHaveBeenLastCalledWith(node)
  expect(screen.queryByText('No sessions.')).toBeNull()
  expect(await screen.findByText('Partial inventory')).toBeTruthy()
  expect(fetcher.mock.calls.some(([input]) => String(input).includes('/inventory'))).toBe(false)
})
