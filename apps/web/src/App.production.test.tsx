// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
const api = vi.hoisted(() => ({ refresh: vi.fn(), getTenant: vi.fn(), getDisplayMetadata: vi.fn(), signIn: vi.fn(), signUp: vi.fn(), signOut: vi.fn(), listProjects: vi.fn(), createProject: vi.fn(), attachLocation: vi.fn(), listHostWorktrees: vi.fn() }))
vi.mock('@/data/identity', () => ({ IdentityError: class IdentityError extends Error { kind: string; constructor(kind: string, message: string) { super(message); this.kind = kind } }, createIdentityClient: () => api }))
vi.mock('@/data/project-registry', () => ({ ProjectRegistryError: class ProjectRegistryError extends Error { kind: string; constructor(kind: string, message: string) { super(message); this.kind = kind } }, createProjectRegistryClient: () => api }))
vi.mock('@/data/host-worktrees', () => ({ HostWorktreeError: class HostWorktreeError extends Error { kind: string; constructor(kind: string, message: string) { super(message); this.kind = kind } }, createHostWorktreeClient: () => ({ list: api.listHostWorktrees }) }))
vi.mock('@/data/invitations', async importOriginal => { const actual = await importOriginal<typeof import('@/data/invitations')>(); return { ...actual, createInvitationClient: () => actual.createInvitationClient((...args) => globalThis.fetch(...args)) } })
vi.mock('@/data/hosted-collaboration', async importOriginal => { const actual = await importOriginal<typeof import('@/data/hosted-collaboration')>(); return { ...actual, createHostedClient: () => actual.createHostedClient((...args) => globalThis.fetch(...args)) } })
vi.mock('@/features/session-workspace', () => ({ SessionWorkspace: ({ selection }: { selection: { nodeId: string; sessionId: string } }) => <div>Session {selection.nodeId} {selection.sessionId}</div> }))
import App, { router } from './App'
import { IdentityError } from '@/data/identity'
const identity = { principal: { id: 'u1' }, tenants: [{ tenantId: 't1', orgId: 'o1' }, { tenantId: 't2', orgId: 'o2' }] }
const metadata = { name: 'Ada', email: 'ada@example.test', organizations: [{ id: 'o1', name: 'Personal', slug: 'personal' }, { id: 'o2', name: 'Studio', slug: 'studio' }] }
beforeEach(() => {
  sessionStorage.removeItem('pharos.active-tenant.v1')
  localStorage.removeItem('pharos.workspace-nav.v1')
  window.scrollTo = vi.fn(); window.matchMedia = vi.fn().mockImplementation(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }))
  Object.values(api).forEach(mock => mock.mockReset()); api.refresh.mockResolvedValue(identity); api.getDisplayMetadata.mockResolvedValue(metadata)
  api.getTenant.mockImplementation(async (id: string) => ({ tenantId: id, orgId: id === 't1' ? 'o1' : 'o2' }))
  api.listProjects.mockImplementation(async (id: string) => id === 't1' ? [{ projectId: 'p1', name: 'Alpha', locations: [{ nodeId: 'm1', path: '/alpha' }] }] : [])
  api.listHostWorktrees.mockResolvedValue([])
})
afterEach(() => { cleanup(); vi.restoreAllMocks() })
async function selectOrganization(name: string) {
  const trigger = (await screen.findAllByRole('button', { name: 'Switch organization' }))[0]
  fireEvent.click(trigger)
  fireEvent.click(await screen.findByRole('menuitem', { name }))
}
async function openSettings() {
  const trigger = (await screen.findAllByRole('button', { name: 'Switch organization' }))[0]
  fireEvent.click(trigger)
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Settings' }))
}
async function openAccountMenu() {
  const trigger = (await screen.findAllByRole('button', { name: 'Account menu' }))[0]
  fireEvent.click(trigger)
}
async function clickWorkspaceNav(name: 'Sessions' | 'Channels' | 'SuperAgent' | 'Projects' | 'Machines') {
  fireEvent.click((await screen.findAllByRole('button', { name }))[0])
}
describe('production workspace', () => {
  it('shows authorized organization names and real project list, and clears old projects on tenant switch', async () => {
    void router.navigate({ to: '/$section', params: { section: 'home' }, search: {} }); render(<App profile="production" />)
    await selectOrganization('Personal')
    expect((await screen.findAllByText('Alpha')).length).toBeGreaterThan(0)
    expect(within(screen.getByRole('main')).getAllByRole('heading', { name: 'Projects' })).toHaveLength(1)
    await selectOrganization('Studio')
    await waitFor(() => expect(screen.queryByText('Alpha')).toBeNull())
    expect(await screen.findByText('No projects.')).toBeTruthy()
    expect(screen.queryByText('DEMO WORKSPACE')).toBeNull()
    expect(api.listProjects.mock.calls.every(([tenant]) => tenant === 't1' || tenant === 't2')).toBe(true)
  })
  it('shows account details directly in settings and auto-selects one verified tenant', async () => {
    api.refresh.mockResolvedValue({ ...identity, tenants: [identity.tenants[0]] })
    void router.navigate({ to: '/$section', params: { section: 'home' }, search: {} }); render(<App profile="production" />)
    await waitFor(() => expect(api.getTenant).toHaveBeenCalledWith('t1', expect.any(AbortSignal)))
    expect((await screen.findAllByText('Alpha')).length).toBeGreaterThan(0)
    await openSettings()
    expect(await screen.findByText('Signed in: Ada · ada@example.test')).toBeTruthy()
    expect(within(screen.getByRole('main')).queryByRole('button', { name: 'Account' })).toBeNull()
    expect(screen.queryByText('DEMO WORKSPACE')).toBeNull()
  })
  it('prevents changing organization from Account while a write remains uncertain', async () => {
    api.createProject.mockRejectedValue(new Error('offline'))
    void router.navigate({ to: '/$section', params: { section: 'home' }, search: {} }); render(<App profile="production" />)
    await selectOrganization('Personal')
    fireEvent.change(await screen.findByLabelText('Project name'), { target: { value: 'New' } })
    fireEvent.change(screen.getByLabelText('Machine'), { target: { value: 'mac' } })
    fireEvent.change(screen.getByLabelText('Path'), { target: { value: '/new' } })
    fireEvent.click(screen.getByRole('button', { name: 'Register' }))
    await screen.findByRole('button', { name: 'Retry same request' })
    await openSettings()
    await screen.findByText('Signed in: Ada · ada@example.test')
    const other = await screen.findByRole('button', { name: 'Studio' })
    expect((other as HTMLButtonElement).disabled).toBe(true)
  })

})

it('keeps Projects usable when invitation management returns 403', async () => {
  const fetchSpy = vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response('{}', { status: 403 }))
  void router.navigate({ to: '/$section', params: { section: 'home' }, search: {} })
  render(<App profile="production" />)
  await selectOrganization('Personal')
  expect(screen.queryByRole('heading', { name: 'Invitations' })).toBeNull()
  fireEvent.click(await screen.findByRole('button', { name: 'Manage invitations' }, { timeout: 5000 }))
  await screen.findByRole('heading', { name: 'Invitations' })
  fireEvent.click(screen.getByRole('button', { name: 'Close' }))
  expect(await screen.findByText('Invitation management is unavailable for this account.')).toBeTruthy()
  expect((await screen.findAllByText('Alpha')).length).toBeGreaterThan(0)
  fireEvent.click(screen.getAllByRole('button', { name: 'Alpha' })[0])
  expect(await screen.findByRole('button', { name: 'Add Source' })).toBeTruthy()
  expect(screen.getByRole('tab', { name: 'Overview' })).toBeTruthy()
  expect(screen.getByRole('tab', { name: 'Sessions' })).toBeTruthy()
  expect(screen.getByRole('tab', { name: 'Git' })).toBeTruthy()
  fetchSpy.mockRestore()
})

it('keeps an invitation fragment in memory under StrictMode and removes it from the address', async () => {
  router.history.replace('/invite#token=secret-test-token')
  const { StrictMode } = await import('react')
  render(<StrictMode><App profile="production" /></StrictMode>)
  expect(await screen.findByRole('heading', { name: 'Accept invitation' })).toBeTruthy()
  expect(screen.queryByText('Invitation link missing')).toBeNull()
  expect(window.location.hash).toBe('')
})
it('waits for identity before choosing the invitation acceptance form', async () => {
  let resolve!: (value: typeof identity) => void
  api.refresh.mockImplementation(() => new Promise(r => { resolve = r }))
  router.history.replace('/invite#token=pending-token')
  render(<App profile="production" />)
  expect(await screen.findByText('Checking identity…')).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Accept invitation' })).toBeNull()
  resolve(identity)
  expect(await screen.findByRole('button', { name: 'Accept invitation' })).toBeTruthy()
  expect(screen.queryByLabelText('Name')).toBeNull()
})
it('keeps the invite token through sign in and does not repeat an uncertain acceptance', async () => {
  const { IdentityError } = await import('@/data/identity')
  api.refresh.mockRejectedValueOnce(new IdentityError('unauthorized', 'Authentication required'))
  api.signIn.mockResolvedValue(identity)
  const fetchSpy = vi.spyOn(globalThis, 'fetch').mockRejectedValue(new TypeError('lost response'))
  router.history.replace('/invite#token=keep-in-memory')
  window.history.replaceState(window.history.state, '', '/invite#token=keep-in-memory')
  render(<App profile="production" />)
  fireEvent.click(await screen.findByRole('button', { name: 'Sign in to an existing account' }))
  fireEvent.change(await screen.findByLabelText('Email'), { target: { value: 'a@example.test' } })
  fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'password' } })
  fireEvent.click(screen.getByRole('button', { name: 'Sign in' }))
  fireEvent.click(await screen.findByRole('button', { name: 'Accept invitation' }))
  expect(await screen.findByText(/Acceptance may have succeeded/)).toBeTruthy()
  expect(fetchSpy).toHaveBeenCalledTimes(1)
  expect(JSON.parse(String(fetchSpy.mock.calls[0][1]?.body))).toEqual({ token: 'keep-in-memory' })
  expect(window.location.href).not.toContain('keep-in-memory')
  expect((screen.getByRole('button', { name: 'Accept invitation' }) as HTMLButtonElement).disabled).toBe(true)
  fetchSpy.mockRestore()
})
it('opens real account and project sections in the settings dialog', async () => {
  api.refresh.mockResolvedValue({ ...identity, tenants: [identity.tenants[0]] })
  void router.navigate({ to: '/$section', params: { section: 'home' }, search: {} })
  render(<App profile="production" />)
  await screen.findAllByText('Alpha')
  await openSettings()
  expect(await screen.findByRole('dialog', { name: 'Settings' })).toBeTruthy()
  expect(await screen.findByText('Signed in: Ada · ada@example.test')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Projects' }))
  expect(await screen.findByLabelText('Project name')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Account' }))
  expect(await screen.findByText('Signed in: Ada · ada@example.test')).toBeTruthy()
})
it('exposes the visible workbench routes and organization switcher', async () => {
  api.refresh.mockResolvedValue({ ...identity, tenants: [identity.tenants[0]] })
  void router.navigate({ to: '/$section', params: { section: 'home' }, search: {} })
  render(<App profile="production" />)
  await screen.findAllByRole('button', { name: 'Switch organization' })
  for (const label of ['Projects', 'Sessions', 'Channels', 'Machines', 'SuperAgent'] as const) expect(screen.getByRole('button', { name: label })).toBeTruthy()
  expect(screen.getAllByRole('button', { name: 'Account menu' })[0]).toBeTruthy()
  await clickWorkspaceNav('SuperAgent')
  expect(await screen.findByText('Cross-channel overview.')).toBeTruthy()
})
it('opens a board thread only after confirming its channel and thread', async () => {
  api.refresh.mockResolvedValue({ ...identity, tenants: [identity.tenants[0]] })
  const task = { threadId: 'th', objective: 'Review work', state: 'awaiting_review', revision: 1, result: 'Done', resultDigest: 'a'.repeat(64), reviewPolicy: 'required' }
  const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path = String(input)
    if (path.endsWith('/invitations')) return new Response(JSON.stringify({ invitations: [] }))
    if (path.endsWith('/superagents')) return new Response(JSON.stringify({ superagents: [] }))
    if (path.endsWith('/channels')) return new Response(JSON.stringify({ channels: [{ id: 'c', name: 'Channel A' }] }))
    if (path.endsWith('/channels/c/tasks')) return new Response(JSON.stringify({ tasks: [task] }))
    if (path.endsWith('/members')) return new Response(JSON.stringify({ members: [{ kind: 'user', actorId: 'u1', ownerPrincipalId: 'u1', sessionRef: null, role: 'reviewer' }] }))
    if (path.endsWith('/threads')) return new Response(JSON.stringify({ threads: [{ id: 'th', channelId: 'c', title: 'Thread A' }] }))
    if (path.endsWith('/execution-targets')) return new Response(JSON.stringify({ targets: [] }))
    if (path.endsWith('/messages')) return new Response(JSON.stringify({ messages: [] }))
    if (path.endsWith('/tasks/th')) return new Response(JSON.stringify(task))
    throw new Error(`Unexpected ${path}`)
  })
  void router.navigate({ to: '/$section', params: { section: 'home' }, search: {} })
  render(<App profile="production" />)
  await screen.findAllByText('Alpha')
  await clickWorkspaceNav('SuperAgent')
  fireEvent.click(await screen.findByRole('button', { name: 'Human board' }))
  fireEvent.click(await screen.findByRole('button', { name: 'Open thread' }))
  expect(await screen.findByLabelText('Message')).toBeTruthy()
  expect(router.state.location.pathname).toBe('/channels')
  await waitFor(() => expect(fetchSpy.mock.calls.some(([url]) => String(url).endsWith('/threads/th/messages'))).toBe(true))
  fetchSpy.mockRestore()
})
it('lists Machines from the tenant directory without a pasted owner token', async () => {
  const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path = String(input)
    if (path.endsWith('/nodes')) {
      return Response.json({
        nodes: [{ nodeId: 'n1', displayName: 'Desk', ownerPrincipalId: 'u1', presence: 'recent', lastSeenAt: 1 }],
      })
    }
    if (path.endsWith('/usage')) {
      return Response.json({
        machineId: 'n1',
        displayName: 'Desk',
        reachable: true,
        updatedAt: '2026-11-29T00:00:00Z',
        providers: [],
        systemMetrics: { cpuPercent: 10, observation: { status: 'partial', source: 'test' } },
      })
    }
    if (path.endsWith('/inventory')) {
      return Response.json({ machineId: 'n1', inventoryStale: false, staleProviders: [], sessions: [] })
    }
    if (path.endsWith('/sessions')) return Response.json({ sessions: [] })
    return new Response('{}', { status: 404 })
  })
  void router.navigate({ to: '/$section', params: { section: 'home' }, search: {} })
  render(<App profile="production" />)
  await selectOrganization('Personal')
  void router.navigate({ to: '/$section', params: { section: 'machines' }, search: {} })
  expect(await screen.findByRole('button', { name: 'Desk' })).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Desk' }))
  expect(await screen.findByRole('meter', { name: 'CPU' })).toBeTruthy()
  expect(screen.getByText('10%')).toBeTruthy()
  expect(screen.queryByText('n1')).toBeNull()
  expect(screen.queryByText('Unavailable')).toBeNull()
  expect(screen.queryByRole('button', { name: 'Connect machine' })).toBeNull()
  expect(screen.queryByLabelText('Token')).toBeNull()
  await clickWorkspaceNav('Sessions')
  expect(screen.queryByRole('button', { name: 'Connect machine' })).toBeNull()
  await openSettings()
  expect(await screen.findByRole('button', { name: 'Node' })).toBeTruthy()
  fetchSpy.mockRestore()
})

it('writes the selected project into the home route search', async () => {
  api.refresh.mockResolvedValue({ ...identity, tenants: [identity.tenants[0]] })
  void router.navigate({ to: '/$section', params: { section: 'home' }, search: {} })
  render(<App profile="production" />)
  await screen.findAllByText('Alpha')
  fireEvent.click((await screen.findAllByRole('button', { name: 'Alpha' }))[0])
  await waitFor(() => expect(router.state.location.search.projectId).toBe('p1'))
})

function hostedReloadFixture() {
  return vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path = String(input)
    if (path.endsWith('/channels')) return Response.json({ channels: [{ id: 'reload-c', name: 'Reload channel' }] })
    if (path.endsWith('/members')) return Response.json({ members: [] })
    if (path.endsWith('/threads')) return Response.json({ threads: [{ id: 'reload-th', channelId: 'reload-c', title: 'Reload thread' }] })
    if (path.endsWith('/tasks')) return Response.json({ tasks: [] })
    if (path.endsWith('/execution-targets')) return Response.json({ targets: [] })
    if (path.includes('/channels/reload-c/messages?')) return Response.json({ messages: [], previousCursor: null })
    if (path.endsWith('/messages')) return Response.json({ messages: [] })
    return new Response('{}', { status: 404 })
  })
}
it('restores a scoped Channel after a reload with a fresh runtime revision', async () => {
  hostedReloadFixture(); api.refresh.mockResolvedValue({ ...identity, tenants: [identity.tenants[0]] })
  void router.navigate({ to: '/$section', params: { section: 'channels' }, search: { channelId: 'reload-c' }, state: previous => ({ ...previous, pharosHostedScope: JSON.stringify(['hosted', 'u1', 't1']) }) })
  render(<App profile="production" />)
  expect(await screen.findByLabelText('Message channel')).toBeTruthy()
})
it('places a selected Thread in the URL and removes it on close', async () => {
  hostedReloadFixture(); api.refresh.mockResolvedValue({ ...identity, tenants: [identity.tenants[0]] })
  void router.navigate({ to: '/$section', params: { section: 'channels' }, search: {} })
  render(<App profile="production" />)
  fireEvent.click(await screen.findByRole('button', { name: 'Reload channel' }))
  fireEvent.click(await screen.findByRole('button', { name: 'Reload thread' }))
  await waitFor(() => expect(router.state.location.search.threadId).toBe('reload-th'))
  fireEvent.click(await screen.findByRole('button', { name: 'Close' }))
  await waitFor(() => expect(router.state.location.search.threadId).toBeUndefined())
  router.history.back()
  await waitFor(() => expect(router.state.location.search.threadId).toBe('reload-th'))
  expect(await screen.findByRole('complementary', { name: 'Thread' })).toBeTruthy()
})


it.each([
  { label: 'unscoped', scope: undefined, legacy: undefined },
  { label: 'foreign principal', scope: JSON.stringify(['hosted','other','t1']), legacy: undefined },
  { label: 'foreign tenant', scope: JSON.stringify(['hosted','u1','t2']), legacy: undefined },
  { label: 'legacy revision-only', scope: undefined, legacy: JSON.stringify(['hosted','u1','t1',4]) },
])('does not restore $label history even if the ID is visible', async ({scope,legacy}) => {
  const fetcher=hostedReloadFixture(); api.refresh.mockResolvedValue({ ...identity, tenants: [identity.tenants[0]] })
  void router.navigate({ to: '/$section', params: { section: 'channels' }, search: { channelId: 'reload-c', threadId: 'reload-th' }, state: previous => ({ ...previous, pharosHostedScope: scope, pharosHostedSelectionKey: legacy }) })
  render(<App profile="production" />)
  await screen.findByRole('button', {name:'Reload channel'})
  await waitFor(() => expect(screen.queryByLabelText('Message channel')).toBeNull())
  expect(fetcher.mock.calls.some(([url]) => String(url).includes('/channels/reload-c/messages'))).toBe(false)
  expect(fetcher.mock.calls.some(([url]) => String(url).includes('/threads/reload-th/messages'))).toBe(false)
})
it('drops a selected Channel when changing tenants with the same Channel ID', async () => {
  const fetcher=hostedReloadFixture()
  void router.navigate({to:'/$section',params:{section:'channels'},search:{}})
  render(<App profile="production" />)
  await selectOrganization('Personal')
  fireEvent.click(await screen.findByRole('button',{name:'Reload channel'}))
  await screen.findByLabelText('Message channel')
  await selectOrganization('Studio')
  await waitFor(()=>expect(api.getTenant).toHaveBeenCalledWith('t2',expect.any(AbortSignal)))
  await waitFor(()=>expect(screen.queryByLabelText('Message channel')).toBeNull())
  expect(fetcher.mock.calls.some(([url])=>String(url).includes('/tenants/t2/channels/reload-c/messages'))).toBe(false)
})
it('restores Channel and Thread after sign-in followed by an App reload', async () => {
  hostedReloadFixture()
  const single = { ...identity, tenants: [identity.tenants[0]] }
  const { IdentityError } = await import('@/data/identity')
  api.refresh.mockRejectedValueOnce(new IdentityError('unauthorized','Authentication required'))
  api.signIn.mockResolvedValue(single)
  void router.navigate({to:'/$section',params:{section:'login'},search:{}})
  const first=render(<App profile="production" />)
  fireEvent.change(await screen.findByLabelText('Email'),{target:{value:'user@example.test'}})
  fireEvent.change(screen.getByLabelText('Password'),{target:{value:'synthetic'}})
  fireEvent.click(screen.getByRole('button',{name:'Sign in'}))
  await screen.findAllByRole('button',{name:'Channels'})
  await clickWorkspaceNav('Channels')
  fireEvent.click(await screen.findByRole('button',{name:'Reload channel'}))
  fireEvent.click(await screen.findByRole('button',{name:'Reload thread'}))
  await waitFor(()=>expect(router.state.location.search.threadId).toBe('reload-th'))
  expect((router.state.location.state as {pharosHostedScope?:string}).pharosHostedScope).toBe(JSON.stringify(['hosted','u1','t1']))
  first.unmount()
  api.refresh.mockResolvedValue(single)
  render(<App profile="production" />)
  expect(await screen.findByLabelText('Message channel')).toBeTruthy()
  expect(await screen.findByRole('complementary',{name:'Thread'})).toBeTruthy()
})
it('does not restore the previous account Channel after sign-out and another sign-in', async () => {
  const fetcher=hostedReloadFixture()
  const single={...identity,tenants:[identity.tenants[0]]}
  api.refresh.mockResolvedValue(single);api.signOut.mockResolvedValue(undefined)
  void router.navigate({to:'/$section',params:{section:'channels'},search:{}})
  render(<App profile="production" />)
  fireEvent.click(await screen.findByRole('button',{name:'Reload channel'}))
  await screen.findByLabelText('Message channel')
  const before=fetcher.mock.calls.filter(([url])=>String(url).includes('/channels/reload-c/messages')).length
  await openAccountMenu()
  fireEvent.click(await screen.findByRole('menuitem',{name:'Sign out'}))
  const email=await screen.findByLabelText('Email')
  api.signIn.mockResolvedValue({...single,principal:{id:'u2'}})
  fireEvent.change(email,{target:{value:'other@example.test'}})
  fireEvent.change(screen.getByLabelText('Password'),{target:{value:'synthetic'}})
  fireEvent.click(screen.getByRole('button',{name:'Sign in'}))
  await screen.findAllByRole('button',{name:'Channels'})
  void router.navigate({to:'/$section',params:{section:'channels'},search:{channelId:'reload-c'},state:previous=>({...previous,pharosHostedScope:JSON.stringify(['hosted','u1','t1'])})})
  await screen.findByRole('button',{name:'Reload channel'})
  await waitFor(()=>expect(screen.queryByLabelText('Message channel')).toBeNull())
  expect(fetcher.mock.calls.filter(([url])=>String(url).includes('/channels/reload-c/messages')).length).toBe(before)
})
it('keeps an unlisted Thread URL closed even with matching account provenance', async () => {
 const fetcher=hostedReloadFixture();api.refresh.mockResolvedValue({...identity,tenants:[identity.tenants[0]]})
 void router.navigate({to:'/$section',params:{section:'channels'},search:{channelId:'reload-c',threadId:'foreign-thread'},state:previous=>({...previous,pharosHostedScope:JSON.stringify(['hosted','u1','t1'])})})
 render(<App profile="production" />);await screen.findByLabelText('Message channel');await screen.findByRole('button',{name:'Reload thread'});expect(screen.queryByRole('complementary',{name:'Thread'})).toBeNull();expect(fetcher.mock.calls.some(([url])=>String(url).includes('/threads/foreign-thread/'))).toBe(false)
})

it('keeps organization and account actions inside menu groups', async () => {
  api.signOut.mockResolvedValue(undefined)
  void router.navigate({ to: '/$section', params: { section: 'home' }, search: {} })
  render(<App profile="production" />)
  fireEvent.click((await screen.findAllByRole('button', {name:'Switch organization'}))[0])
  const personal = await screen.findByRole('menuitem', {name:'Personal'})
  expect(personal.closest('[data-slot="dropdown-menu-group"]')).not.toBeNull()
  fireEvent.click(personal)
  await waitFor(() => expect(api.getTenant).toHaveBeenCalledWith('t1', expect.any(AbortSignal)))
  expect((await screen.findAllByText('Alpha')).length).toBeGreaterThan(0)
  fireEvent.click(screen.getAllByRole('button', {name:'Switch organization'})[0])
  const studio = await screen.findByRole('menuitem', {name:'Studio'})
  expect(studio.closest('[data-slot="dropdown-menu-group"]')).not.toBeNull()
  fireEvent.click(studio)
  await waitFor(() => expect(api.getTenant).toHaveBeenCalledWith('t2', expect.any(AbortSignal)))
  await waitFor(() => expect(screen.queryByText('Alpha')).toBeNull())
  await openAccountMenu()
  const signout = await screen.findByRole('menuitem', {name:'Sign out'})
  expect(signout.closest('[data-slot="dropdown-menu-group"]')).not.toBeNull()
  fireEvent.click(signout)
  await waitFor(() => expect(api.signOut).toHaveBeenCalledTimes(1))
  await screen.findByLabelText('Email')
})

it('restores the selected organization after reload only after a fresh tenant check', async () => {
  void router.navigate({to:'/$section',params:{section:'home'},search:{}})
  const view=render(<App profile="production" />)
  await selectOrganization('Personal')
  await waitFor(()=>expect(sessionStorage.getItem('pharos.active-tenant.v1')).toBe(JSON.stringify({principal:'u1',tenantId:'t1'})))
  view.unmount();api.getTenant.mockClear()
  render(<App profile="production" />)
  await waitFor(()=>expect(api.getTenant).toHaveBeenCalledWith('t1',expect.any(AbortSignal)))
  expect((await screen.findAllByText('Alpha')).length).toBeGreaterThan(0)
})
it('does not restore a different principal or a revoked membership', async () => {
  sessionStorage.setItem('pharos.active-tenant.v1',JSON.stringify({principal:'other',tenantId:'t1'}))
  void router.navigate({to:'/$section',params:{section:'home'},search:{}})
  const view=render(<App profile="production" />)
  await screen.findByText('Select an organization')
  expect(api.getTenant).not.toHaveBeenCalled();expect(sessionStorage.getItem('pharos.active-tenant.v1')).toBeNull()
  view.unmount();sessionStorage.setItem('pharos.active-tenant.v1',JSON.stringify({principal:'u1',tenantId:'t1'}))
  api.refresh.mockResolvedValue({...identity,tenants:[identity.tenants[1]]});api.getTenant.mockClear()
  render(<App profile="production" />)
  await waitFor(()=>expect(sessionStorage.getItem('pharos.active-tenant.v1')).toBeNull())
  expect(api.getTenant.mock.calls.some(([id])=>id==='t1')).toBe(false)
})
it('clears saved organization on explicit sign out', async () => {
  api.signOut.mockResolvedValue(undefined)
  void router.navigate({to:'/$section',params:{section:'home'},search:{}});render(<App profile="production" />)
  await selectOrganization('Personal');await waitFor(()=>expect(sessionStorage.getItem('pharos.active-tenant.v1')).not.toBeNull())
  await openAccountMenu();fireEvent.click(await screen.findByRole('menuitem',{name:'Sign out'}))
  await screen.findByLabelText('Email');expect(sessionStorage.getItem('pharos.active-tenant.v1')).toBeNull()
})

it('rejects a restored tenant when its current authority lookup is forbidden', async () => {
  sessionStorage.setItem('pharos.active-tenant.v1',JSON.stringify({principal:'u1',tenantId:'t1'}))
  api.getTenant.mockRejectedValue(new IdentityError('forbidden','Access denied'))
  void router.navigate({to:'/$section',params:{section:'home'},search:{}});render(<App profile="production" />)
  await waitFor(()=>expect(api.getTenant).toHaveBeenCalledWith('t1',expect.any(AbortSignal)))
  await screen.findByText('Select an organization')
  expect(sessionStorage.getItem('pharos.active-tenant.v1')).toBeNull();expect(api.listProjects).not.toHaveBeenCalled()
})
it('rejects a tenant lookup response for a different organization', async () => {
  sessionStorage.setItem('pharos.active-tenant.v1',JSON.stringify({principal:'u1',tenantId:'t1'}))
  api.getTenant.mockResolvedValue({tenantId:'t1',orgId:'foreign'})
  void router.navigate({to:'/$section',params:{section:'home'},search:{}});render(<App profile="production" />)
  await waitFor(()=>expect(sessionStorage.getItem('pharos.active-tenant.v1')).toBeNull())
  expect(api.listProjects).not.toHaveBeenCalled()
})

it('keeps the saved selection when restore is offline', async () => {
  const value=JSON.stringify({principal:'u1',tenantId:'t1'});sessionStorage.setItem('pharos.active-tenant.v1',value)
  api.getTenant.mockRejectedValue(new IdentityError('offline','Offline'))
  void router.navigate({to:'/$section',params:{section:'home'},search:{}});render(<App profile="production" />)
  await waitFor(()=>expect(api.getTenant).toHaveBeenCalled());await waitFor(()=>expect(sessionStorage.getItem('pharos.active-tenant.v1')).toBe(value))
  expect(api.listProjects).not.toHaveBeenCalled()
})
it('keeps the saved selection if sign-out fails', async () => {
  api.signOut.mockRejectedValue(new IdentityError('offline','Offline'))
  void router.navigate({to:'/$section',params:{section:'home'},search:{}});render(<App profile="production" />)
  await selectOrganization('Personal');const value=sessionStorage.getItem('pharos.active-tenant.v1');expect(value).not.toBeNull()
  await openAccountMenu();fireEvent.click(await screen.findByRole('menuitem',{name:'Sign out'}))
  await waitFor(()=>expect(api.signOut).toHaveBeenCalled());expect(sessionStorage.getItem('pharos.active-tenant.v1')).toBe(value)
})
it('ignores a late identity response from an obsolete generation', async () => {
  let resolveOld!: (value: typeof identity) => void
  api.refresh.mockImplementationOnce(() => new Promise(resolve => { resolveOld=resolve })).mockResolvedValue(identity)
  void router.navigate({to:'/$section',params:{section:'home'},search:{}})
  const old=render(<App profile="production" />);await waitFor(()=>expect(api.refresh).toHaveBeenCalledTimes(1));old.unmount()
  render(<App profile="production" />);await selectOrganization('Personal')
  const saved=JSON.stringify({principal:'u1',tenantId:'t1'});await waitFor(()=>expect(sessionStorage.getItem('pharos.active-tenant.v1')).toBe(saved))
  await act(async()=>{ resolveOld({...identity,principal:{id:'other'}}); await Promise.resolve() })
  expect(sessionStorage.getItem('pharos.active-tenant.v1')).toBe(saved)
  expect((await screen.findAllByText('Alpha')).length).toBeGreaterThan(0)
  expect(screen.getAllByRole('button',{name:'Switch organization'})[0].getAttribute('title')).toBe('Personal')
  expect(api.listProjects).toHaveBeenCalledWith('t1',expect.any(AbortSignal))
  expect(api.listProjects.mock.calls.every(([id])=>id==='t1')).toBe(true)
})

it('ignores an old delayed tenant restore after a new selection in a replacement generation', async () => {
  let resolveOld!: (value: {tenantId:string;orgId:string}) => void
  sessionStorage.setItem('pharos.active-tenant.v1',JSON.stringify({principal:'u1',tenantId:'t1'}))
  api.getTenant.mockImplementationOnce(()=>new Promise(resolve=>{resolveOld=resolve})).mockImplementation(async (id:string)=>({tenantId:id,orgId:id==='t1'?'o1':'o2'}))
  void router.navigate({to:'/$section',params:{section:'home'},search:{}})
  const old=render(<App profile="production" />);await waitFor(()=>expect(api.getTenant).toHaveBeenCalledWith('t1',expect.any(AbortSignal)));old.unmount()
  sessionStorage.removeItem('pharos.active-tenant.v1');api.listProjects.mockClear()
  render(<App profile="production" />);await selectOrganization('Studio')
  await waitFor(()=>expect(sessionStorage.getItem('pharos.active-tenant.v1')).toBe(JSON.stringify({principal:'u1',tenantId:'t2'})))
  await act(async()=>{resolveOld({tenantId:'t1',orgId:'o1'});await Promise.resolve()})
  expect(screen.getAllByRole('button',{name:'Switch organization'})[0].getAttribute('title')).toBe('Studio')
  expect(screen.queryByText('Alpha')).toBeNull()
  await waitFor(()=>expect(api.listProjects).toHaveBeenCalledWith('t2',expect.any(AbortSignal)))
  expect(api.listProjects.mock.calls.every(([id])=>id==='t2')).toBe(true)
})

it('renders the sessions fixture inside the expanded production shell without the fallback rail', async () => {
  api.refresh.mockResolvedValue({ ...identity, tenants: [identity.tenants[0]] })
  vi.spyOn(globalThis, 'fetch').mockResolvedValue(Response.json({ nodes: [], sessions: [] }))
  void router.navigate({ to: '/$section', params: { section: 'dev-sessions-table' }, search: {} })
  const { container } = render(<App profile="production" />)
  expect(await screen.findByRole('heading', { name: 'fixture-host' })).toBeTruthy()
  expect(screen.queryByRole('navigation', { name: 'Workspaces' })).toBeNull()
  expect(container.querySelector('[data-slot=sidebar][data-state=expanded]')).toBeTruthy()
  const tabs = screen.getByRole('tablist')
  expect(tabs.closest('[data-slot=card-header]')?.parentElement).toBe(tabs.closest('[data-slot=grid-card]'))
})
