// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { ApiError, type createPharosClient, type MachineSessions } from '@/data/client'
import { WorkspaceView } from './workspace'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { SidebarProvider } from '@/components/ui/sidebar'
import type { ReactElement } from 'react'
Object.defineProperty(window, 'matchMedia', { writable: true, value: () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }) })
const scope = { server: 'http://example.test', tenant: 'test', principal: 'test' }
function mount(element: ReactElement) { const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } }); return render(element, { wrapper: ({ children }) => <QueryClientProvider client={queryClient}><SidebarProvider>{children}</SidebarProvider></QueryClientProvider> }) }

afterEach(cleanup)
function client() {
  return {
    listProjects: vi.fn(async () => []),
    listHosts: vi.fn(async () => [
      { hostId: 'a', displayName: 'Machine A', reachable: true, isThisHost: false, agents: [] },
      { hostId: 'b', displayName: 'Machine B', reachable: false, isThisHost: false, agents: [] },
    ]),
    listMachineSessions: vi.fn(async (machineId: string): Promise<MachineSessions> => ({ machineId, inventoryStale: machineId === 'b', staleProviders: [], sessions: [{ sessionId: 'same', machineId, workspacePath: '/repo', title: `Session on ${machineId}`, agentType: 'codex', status: 'idle', updatedAt: 'today' }] })),
    listChannels: vi.fn(async () => [{ channelId: 'one', title: 'Channel One', unreadCount: 0 }, { channelId: 'two', title: 'Channel Two', unreadCount: 0 }]),
    listThreads: vi.fn(async (channelId: string) => [{ channelId, threadId: 'same-thread', title: `Thread ${channelId}`, status: 'open', unreadCount: 0 }]),
    listMessages: vi.fn(async () => []),
    getKanban: vi.fn(async (channelId: string) => ({ channelId, cards: [] })),
  }
}
const typed = (value: ReturnType<typeof client>) => value as unknown as ReturnType<typeof createPharosClient>
describe('workspace ownership', () => {
  it('qualifies identical session IDs by machine and labels stale inventory', async () => {
    const api = client()
    mount(<WorkspaceView scope={scope} section="sessions" mode="real" client={typed(api)} />)
    fireEvent.click(await screen.findByRole('button', { name: 'Session on a' }))
    expect(screen.getByText('Machine A · a')).toBeTruthy()
    expect(screen.getByText('Workspace path: /repo')).toBeTruthy()
    fireEvent.click(await screen.findByRole('button', { name: 'Session on b' }))
    expect(screen.getByText('Machine B · b')).toBeTruthy()
    expect(screen.getAllByText('Stale inventory').length).toBeGreaterThan(0)
    expect(new Set(api.listMachineSessions.mock.calls.map(call => call[0]))).toEqual(new Set(['a', 'b']))
  })
  it('requests thread messages in their channel and clears selection when switching', async () => {
    const api = client()
    mount(<WorkspaceView scope={scope} section="channels" mode="real" client={typed(api)} />)
    fireEvent.click(await screen.findByRole('button', { name: 'Channel One' }))
    fireEvent.click(await screen.findByRole('button', { name: 'Thread one' }))
    await waitFor(() => expect(api.listMessages).toHaveBeenCalledWith({ channelId: 'one', threadId: 'same-thread' }, expect.anything()))
    fireEvent.click(screen.getByRole('button', { name: 'Channel Two' }))
    await waitFor(() => expect(api.listMessages).toHaveBeenCalledWith({ channelId: 'two' }, expect.anything()))
    expect(within(screen.getByRole('main')).queryByText('Thread in Channel One')).toBeNull()
    expect(api.listMessages).not.toHaveBeenCalledWith({ channelId: 'two', threadId: 'same-thread' }, expect.anything())
  })
  it('empty demo fixture shows the Home sessions empty state', async () => {
    mount(<WorkspaceView scope={scope} section="home" mode="demo" demoFixture="empty" client={typed(client())} />)
    const title = await screen.findByText('No sessions reported.')
    expect(title.closest('[data-slot="empty"]')).toBeTruthy()
    expect(screen.queryByRole('button', { name: /Demo Mac mini/ })).toBeNull()
  })

  it('populated demo fixture still shows demo machines', async () => {
    mount(<WorkspaceView scope={scope} section="machines" mode="demo" demoFixture="populated" client={typed(client())} />)
    expect(await screen.findByRole('button', { name: /Demo Mac mini/ })).toBeTruthy()
  })

  it('uses only synthetic data in Demo mode and exposes real errors without fallback', async () => {
    const api = client()
    api.listHosts.mockRejectedValueOnce(new Error('permission denied'))
    const view = mount(<WorkspaceView scope={scope} section="machines" mode="demo" client={typed(api)} />)
    expect(await screen.findByRole('heading', { name: 'Machines' })).toBeTruthy()
    expect(await screen.findByRole('button', { name: /Demo Mac mini/ })).toBeTruthy()
    expect(api.listHosts).not.toHaveBeenCalled()
    view.rerender(<WorkspaceView scope={scope} section="machines" mode="real" client={typed(api)} />)
    expect(await screen.findByText('permission denied')).toBeTruthy()
    expect(screen.queryByText('Demo · synthetic data')).toBeNull()
    expect(screen.queryByRole('button', { name: /Demo Mac mini/ })).toBeNull()
  })
  it('resets the selection on scope change and identifies access errors', async () => {
    const api = client()
    const view = mount(<WorkspaceView scope={scope} section="machines" mode="real" client={typed(api)} />)
    fireEvent.click(await screen.findByRole('button', { name: /Machine A/ }))
    expect(screen.getByText('Resource usage is not shown in this view.')).toBeTruthy()
    api.listHosts.mockRejectedValueOnce(new ApiError('forbidden', 'Not allowed', 403))
    view.rerender(<WorkspaceView scope={{ ...scope, principal: 'other' }} section="machines" mode="real" client={typed(api)} />)
    expect(await screen.findByText('Access denied')).toBeTruthy()
    expect(screen.queryByText('Resource usage is not shown in this view.')).toBeNull()
  })

  it('Home opens machine-qualified sessions and channels without a context sidebar', async () => {
    const api = client(), openSession = vi.fn(), openChannel = vi.fn()
    mount(<WorkspaceView scope={scope} section="home" mode="real" client={typed(api)} onOpenSession={openSession} onOpenChannel={openChannel} />)
    expect(await screen.findByText('Approvals, questions and blocked tasks are not available as an inbox from the current API.')).toBeTruthy()
    expect(screen.queryByRole('complementary')).toBeNull()
    fireEvent.click(await screen.findByRole('button', { name: /Session on b · Machine B/ }))
    expect(openSession).toHaveBeenCalledWith('b', 'same')
    fireEvent.click(screen.getByRole('button', { name: 'Channel One' }))
    expect(openChannel).toHaveBeenCalledWith('one', 'discussion')
    expect(screen.getByText('Incomplete inventory')).toBeTruthy()
  })
  it('Machines has no context sidebar and Channel tasks remain scoped to selection', async () => {
    const api = client()
    const view = mount(<WorkspaceView scope={scope} section="machines" mode="real" client={typed(api)} />)
    await screen.findByRole('button', { name: /Machine A/ })
    expect(screen.queryByRole('complementary')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: /Machine A/ }))
    expect((await screen.findByText('No agent information reported.')).closest('[data-slot="empty"]')).toBeTruthy()
    view.rerender(<WorkspaceView scope={scope} section="channels" mode="real" client={typed(api)} />)
    fireEvent.click(await screen.findByRole('button', { name: 'Channel Two' }))
    await userEvent.click(screen.getByRole('tab', { name: 'Tasks' }))
    await waitFor(() => expect(api.getKanban).toHaveBeenCalledWith('two', expect.anything()))
    expect(screen.getByText('Channel Two · read only')).toBeTruthy()
    expect(api.getKanban).not.toHaveBeenCalledWith('one', expect.anything())
  })
  it('does not route an unknown selected machine to any other owner', async () => {
    const api = client()
    mount(<WorkspaceView scope={scope} section="sessions" mode="real" client={typed(api)} selection={{ machineId: 'missing', sessionId: 'same' }} />)
    expect(await screen.findByText('Machine unavailable')).toBeTruthy()
    expect(api.listMachineSessions.mock.calls.every(call => call[0] !== 'missing')).toBe(true)
  })

  it('orders session timestamps by instant across time zones', async () => {
    const api = client()
    api.listMachineSessions.mockImplementation(async machineId => ({ machineId, inventoryStale: false, staleProviders: [], sessions: [{ sessionId: 'same', machineId, workspacePath: '/repo', title: `Session on ${machineId}`, agentType: 'codex', status: 'idle', updatedAt: machineId === 'a' ? '2026-01-01T12:00:00+02:00' : '2026-01-01T11:00:00Z' }] }))
    mount(<WorkspaceView scope={scope} section="home" mode="real" client={typed(api)} />)
    await screen.findByRole('button', { name: /Session on b/ })
    const buttons = screen.getAllByRole('button').filter(button => button.textContent?.includes('Session on'))
    expect(buttons.map(button => button.textContent)).toEqual(['Session on b · Machine B', 'Session on a · Machine A'])
  })

  it('closes mobile navigation after selecting a channel and a thread', async () => {
    const api = client()
    mount(<WorkspaceView scope={scope} section="channels" mode="real" client={typed(api)} />)
    await userEvent.click(screen.getByRole('button', { name: 'Browse channels' }))
    let dialog = await screen.findByRole('dialog')
    await userEvent.click(await within(dialog).findByRole('button', { name: 'Channel One' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    await userEvent.click(screen.getByRole('button', { name: 'Browse channels' }))
    dialog = await screen.findByRole('dialog')
    await userEvent.click(await within(dialog).findByRole('button', { name: 'Thread one' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    await waitFor(() => expect(api.listMessages).toHaveBeenCalledWith({ channelId: 'one', threadId: 'same-thread' }, expect.anything()))
  })
  it('keeps mobile navigation open while grouping and closes it after session selection', async () => {
    const api = client()
    mount(<WorkspaceView scope={scope} section="sessions" mode="real" client={typed(api)} />)
    await userEvent.click(screen.getByRole('button', { name: 'Browse sessions' }))
    const dialog = await screen.findByRole('dialog')
    await userEvent.click(within(dialog).getByRole('radio', { name: 'Machine' }))
    expect(screen.getByRole('dialog')).toBeTruthy()
    const group = await within(dialog).findByRole('button', { name: 'Machine A group' })
    expect(group.getAttribute('aria-expanded')).toBe('true')
    await userEvent.click(group)
    expect(group.getAttribute('aria-expanded')).toBe('false')
    expect(screen.getByRole('dialog')).toBeTruthy()
    await userEvent.click(group)
    expect(group.getAttribute('aria-expanded')).toBe('true')
    await userEvent.click(await within(dialog).findByRole('button', { name: 'Session on a' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    expect(screen.getByText('Machine A · a')).toBeTruthy()
  })

  it('keeps the selected machine session when switching trees and filtering ancestors', async () => {
    const api = client()
    mount(<WorkspaceView scope={scope} section="sessions" mode="demo" client={typed(api)} />)
    await userEvent.click(await screen.findByRole('button', { name: 'Earlier planning session' }))
    expect(screen.getByText('Demo laptop · demo-laptop')).toBeTruthy()
    await userEvent.click(screen.getByRole('radio', { name: 'Machine' }))
    expect(screen.getByText('Demo laptop · demo-laptop')).toBeTruthy()
    await userEvent.type(screen.getByRole('textbox', { name: 'Filter sessions' }), 'demo laptop')
    expect(screen.getByRole('button', { name: 'Earlier planning session' })).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Workspace implementation' })).toBeNull()
  })
  it('retains sessions with an explicit unknown grouping when project loading fails', async () => {
    const api = client()
    api.listProjects.mockRejectedValueOnce(new Error('Project access denied'))
    mount(<WorkspaceView scope={scope} section="sessions" mode="real" client={typed(api)} />)
    expect(await screen.findByText('Projects unavailable')).toBeTruthy()
    expect(await screen.findByRole('button', { name: 'Session on a' })).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Project assignment unavailable group' })).toBeTruthy()
  })
  it('opens the owner-qualified selected leaf from a Home deep link', async () => {
    const api = client()
    mount(<WorkspaceView scope={scope} section="sessions" mode="demo" client={typed(api)} selection={{ machineId: 'demo-laptop', sessionId: 'demo-session' }} />)
    expect(await screen.findByText('Demo laptop · demo-laptop')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Earlier planning session' })).toBeTruthy()
  })

  it('ignores tenant metadata in Demo mode', async () => {
    const api = client()
    mount(<WorkspaceView scope={scope} section="sessions" mode="demo" client={typed(api)} projectProjection={{ contextKey: 'real-tenant', loading: false, projects: [{ projectId: 'private', name: 'Private tenant project', locations: [{ hostId: 'demo-mac-mini', path: '/demo/alpha' }] }] }} />)
    expect((await screen.findAllByRole('button', { name: 'Demo project · demo-alpha group' })).length).toBeGreaterThan(0)
    expect(screen.queryByText(/Private tenant project/)).toBeNull()
    expect(screen.queryByText('Node sessions · Tenant project groups')).toBeNull()
  })
  it('replaces owner projects, reclassifies on same-context refresh and resets selection across contexts', async () => {
    const api = client()
    const projection = { contextKey: 'principal:tenant-one:owner', loading: false, projects: [{ projectId: 'p1', name: 'First tenant', locations: [{ hostId: 'a', path: '/repo' }] }] }
    const view = mount(<WorkspaceView scope={scope} section="sessions" mode="real" client={typed(api)} projectProjection={projection} />)
    expect(await screen.findByRole('button', { name: 'First tenant · p1 group' })).toBeTruthy()
    expect(api.listProjects).not.toHaveBeenCalled()
    await userEvent.click(screen.getByRole('button', { name: 'Session on a' }))
    expect(screen.getByText('Machine A · a')).toBeTruthy()
    const refresh = { ...projection, projects: [{ ...projection.projects[0], name: 'Renamed tenant' }] }
    view.rerender(<WorkspaceView scope={scope} section="sessions" mode="real" client={typed(api)} projectProjection={refresh} />)
    expect(screen.getByText('Machine A · a')).toBeTruthy()
    expect(await screen.findByRole('button', { name: 'Renamed tenant · p1 group' })).toBeTruthy()
    const other = { ...refresh, contextKey: 'principal:tenant-two:owner', projects: [{ ...refresh.projects[0], projectId: 'p2', name: 'Second tenant' }] }
    view.rerender(<WorkspaceView scope={scope} section="sessions" mode="real" client={typed(api)} projectProjection={other} />)
    expect(screen.queryByText('Machine A · a')).toBeNull()
    expect(await screen.findByRole('button', { name: 'Second tenant · p2 group' })).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Renamed tenant · p1 group' })).toBeNull()
  })
  it('does not fall back to owner metadata when tenant projection fails', async () => {
    const api = client()
    mount(<WorkspaceView scope={scope} section="sessions" mode="real" client={typed(api)} projectProjection={{ contextKey: 'tenant:owner', loading: false, error: 'Metadata unavailable' }} />)
    expect(await screen.findByText('Metadata unavailable')).toBeTruthy()
    expect(await screen.findByRole('button', { name: 'Session on a' })).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Project assignment unavailable group' })).toBeTruthy()
    expect(api.listProjects).not.toHaveBeenCalled()
  })

  it('clears a deep-linked selection when changing source and hides stale projection while loading', async () => {
    const api = client()
    const selection = { machineId: 'a', sessionId: 'same' }
    const view = mount(<WorkspaceView scope={scope} section="sessions" mode="real" client={typed(api)} selection={selection} />)
    expect(await screen.findByText('Machine A · a')).toBeTruthy()
    view.rerender(<WorkspaceView scope={scope} section="sessions" mode="real" client={typed(api)} selection={selection} projectProjection={{ contextKey: 'p:t:o', loading: true, projects: [{ projectId: 'stale', name: 'Stale projection', locations: [{ hostId: 'a', path: '/repo' }] }] }} />)
    expect(screen.queryByText('Machine A · a')).toBeNull()
    expect(screen.queryByText(/Stale projection/)).toBeNull()
    expect(await screen.findByRole('button', { name: 'Project assignment unavailable group' })).toBeTruthy()
  })

  it('clears owner session selection across verified account and tenant changes even without projection', async () => {
    const api = client()
    const selection = { machineId: 'a', sessionId: 'same' }, onContextChange = vi.fn()
    const view = mount(<WorkspaceView scope={scope} section="sessions" mode="real" client={typed(api)} accountContextKey="principal-one:tenant-one" onContextChange={onContextChange} selection={selection} />)
    expect(await screen.findByText('Machine A · a')).toBeTruthy()
    view.rerender(<WorkspaceView scope={scope} section="sessions" mode="real" client={typed(api)} accountContextKey="principal-one:tenant-one" onContextChange={onContextChange} selection={{ ...selection }} />)
    expect(screen.getByText('Machine A · a')).toBeTruthy()
    expect(onContextChange).not.toHaveBeenCalled()
    view.rerender(<WorkspaceView scope={scope} section="sessions" mode="real" client={typed(api)} accountContextKey="principal-one:tenant-two" onContextChange={onContextChange} selection={selection} />)
    expect(screen.queryByText('Machine A · a')).toBeNull()
    await userEvent.click(await screen.findByRole('button', { name: 'Session on a' }))
    expect(screen.getByText('Machine A · a')).toBeTruthy()
    view.rerender(<WorkspaceView scope={scope} section="sessions" mode="real" client={typed(api)} accountContextKey="principal-two:tenant-two" onContextChange={onContextChange} selection={selection} />)
    expect(screen.queryByText('Machine A · a')).toBeNull()
    expect(api.listProjects).toHaveBeenCalled()
    expect(onContextChange).toHaveBeenCalledTimes(2)
  })

  it('shows unavailable when a selected session has no workspace path', async () => {
    const api = client()
    mount(<WorkspaceView scope={scope} section="sessions" mode="demo" client={typed(api)} />)
    await userEvent.click(await screen.findByRole('button', { name: 'Unassigned session' }))
    expect(screen.getByText('Workspace path: Unavailable')).toBeTruthy()
  })

  it('shows a readable message for unavailable provider health', async () => {
    const api = client()
    api.listMachineSessions.mockImplementation(async machineId => ({ machineId, inventoryStale: true, staleProviders: [], observation: { status: 'partial', source: 'inventory', reason: 'upstream_listing_does_not_report_provider_health' }, sessions: [{ sessionId: 'same', machineId, title: `Session on ${machineId}`, agentType: 'codex', status: 'idle', updatedAt: 'today' }] }))
    mount(<WorkspaceView scope={scope} section="sessions" mode="real" client={typed(api)} />)
    await userEvent.click(await screen.findByRole('button', { name: 'Session on a' }))
    expect(await screen.findByText('Provider health is unavailable; this list may be outdated.')).toBeTruthy()
    expect(screen.queryByText(/upstream_listing_does_not_report_provider_health/)).toBeNull()
  })

})

it('Home shows a component empty state only after a complete empty inventory', async () => {
  const api=client();api.listHosts.mockResolvedValueOnce([])
  mount(<WorkspaceView scope={scope} section="home" mode="real" client={typed(api)} />)
  const title=await screen.findByText('No sessions reported.');expect(title.closest('[data-slot="empty"]')).toBeTruthy()
  expect(screen.queryByText('Session inventory is incomplete.')).toBeNull()
})
it('Home keeps a stale empty inventory distinct from a confirmed empty result', async () => {
  const api=client();api.listMachineSessions.mockImplementation(async machineId=>({machineId,inventoryStale:true,staleProviders:[],sessions:[]}))
  mount(<WorkspaceView scope={scope} section="home" mode="real" client={typed(api)} />)
  expect(await screen.findByText('Session inventory is incomplete.')).toBeTruthy();expect(screen.queryByText('No sessions reported.')).toBeNull()
})
