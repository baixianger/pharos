// @vitest-environment jsdom
import { useState } from 'react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
vi.mock('@/data/hosted-collaboration', async importOriginal => { const actual = await importOriginal<typeof import('@/data/hosted-collaboration')>(); return { ...actual, createHostedClient: () => actual.createHostedClient((...args) => globalThis.fetch(...args)) } })
import { HostedWorkspace, type HostedIntent } from './hosted-workspace'
if (!HTMLElement.prototype.scrollTo) Object.defineProperty(HTMLElement.prototype, 'scrollTo', { configurable: true, value(options: ScrollToOptions) { if (typeof options.top === 'number') this.scrollTop = options.top; if (typeof options.left === 'number') this.scrollLeft = options.left } })
afterEach(() => { cleanup(); vi.restoreAllMocks() })
function Wrapper() { const [intent, setIntent] = useState<HostedIntent | null>(null); return <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}><HostedWorkspace tenant="t" principal="u" intent={intent} setIntent={setIntent} onUnauthorized={() => {}} /></QueryClientProvider> }
describe('hosted workspace recovery', () => {
  it('retries a lost create response with the same key and payload', async () => {
    const fetcher = vi.spyOn(globalThis, 'fetch').mockImplementation(async (_input, init) => {
      if (init?.method === 'GET') return new Response(JSON.stringify({ channels: [] }))
      if (fetcher.mock.calls.filter(call => call[1]?.method === 'POST').length === 1) throw new TypeError('lost')
      return new Response(JSON.stringify({ id: 'c', name: 'A' }))
    })
    render(<Wrapper />)
    fireEvent.change(screen.getByLabelText('New channel'), { target: { value: 'A' } })
    fireEvent.click(screen.getByRole('button', { name: 'Create channel' }))
    fireEvent.click(await screen.findByRole('button', { name: 'Retry same request' }))
    await waitFor(() => expect(fetcher.mock.calls.filter(call => call[1]?.method === 'POST')).toHaveLength(2))
    const calls = fetcher.mock.calls.filter(call => call[1]?.method === 'POST')
    expect(calls[0][1]?.body).toEqual(calls[1][1]?.body)
    expect((calls[0][1]?.headers as Record<string, string>)['Idempotency-Key']).toEqual((calls[1][1]?.headers as Record<string, string>)['Idempotency-Key'])
  })
})
it('ignores an old account response after a new account begins a request', async () => {
  let finishOld!: (response: Response) => void
  let finishNew!: (response: Response) => void
  const fetcher = vi.spyOn(globalThis, 'fetch').mockImplementation(async (_url, init) => {
    if (init?.method === 'GET') return new Response(JSON.stringify({ channels: [] }))
    const name = JSON.parse(String(init?.body)).name
    return new Promise(resolve => { if (name === 'old') finishOld = resolve; else finishNew = resolve })
  })
  function Accounts() {
    const [principal, setPrincipal] = useState('old'); const [intent, setIntent] = useState<HostedIntent | null>(null)
    return <QueryClientProvider client={new QueryClient()}><button onClick={() => { setPrincipal('new'); setIntent(null) }}>Switch account</button><HostedWorkspace key={principal} tenant="t" principal={principal} intent={intent} setIntent={setIntent} onUnauthorized={() => {}} /></QueryClientProvider>
  }
  render(<Accounts />)
  fireEvent.change(screen.getByLabelText('New channel'), { target: { value: 'old' } })
  fireEvent.click(screen.getByRole('button', { name: 'Create channel' }))
  fireEvent.click(screen.getByRole('button', { name: 'Switch account' }))
  fireEvent.change(screen.getByLabelText('New channel'), { target: { value: 'new' } })
  fireEvent.click(screen.getByRole('button', { name: 'Create channel' }))
  finishOld(new Response(JSON.stringify({ id: 'old', name: 'old' })))
  await waitFor(() => expect(screen.getByText('Request awaiting confirmation')).toBeTruthy())
  expect((screen.getByRole('button', { name: 'Create channel' }) as HTMLButtonElement).disabled).toBe(true)
  finishNew(new Response(JSON.stringify({ id: 'new', name: 'new' })))
  await waitFor(() => expect(screen.queryByText('Request awaiting confirmation')).toBeNull())
  expect(fetcher.mock.calls.filter(call => call[1]?.method === 'POST')).toHaveLength(2)
})

it('refreshes the changed result after a review conflict and waits for a new decision', async () => {
  const digestA = 'a'.repeat(64); const digestB = 'b'.repeat(64); let taskReads = 0
  const fetcher = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
    const path = String(input)
    if (path.endsWith('/review')) return new Response('{}', { status: 409 })
    if (path.endsWith('/channels')) return new Response(JSON.stringify({ channels: [{ id: 'c', name: 'Channel A' }] }))
    if (path.endsWith('/threads')) return new Response(JSON.stringify({ threads: [{ id: 'th', channelId: 'c', title: 'Thread A' }] }))
    if (path.endsWith('/channels/c/tasks')) return new Response(JSON.stringify({ tasks: [] }))
    if (path.endsWith('/members')) return new Response(JSON.stringify({ members: [{ kind: 'user', actorId: 'u', ownerPrincipalId: 'u', sessionRef: null, role: 'reviewer' }] }))
    if (path.endsWith('/messages')) return new Response(JSON.stringify({ messages: [] }))
    if (path.endsWith('/execution-targets')) return new Response(JSON.stringify({ targets: [] }))
    if (path.endsWith('/tasks/th')) { taskReads++; return new Response(JSON.stringify({ threadId: 'th', objective: 'Work', state: 'awaiting_review', revision: taskReads === 1 ? 3 : 4, result: taskReads === 1 ? 'Old result' : 'New result', resultDigest: taskReads === 1 ? digestA : digestB, reviewPolicy: 'required' })) }
    throw new Error(`Unexpected request ${path} ${init?.method}`)
  })
  render(<Wrapper />)
  fireEvent.click(await screen.findByRole('button', { name: 'Channel A' }))
  fireEvent.click(await screen.findByRole('button', { name: 'Thread A' }))
  expect(await screen.findByText('Old result')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Approve' }))
  expect(await screen.findByText('New result')).toBeTruthy()
  expect(screen.getByText('The result changed. Review the refreshed result before deciding.')).toBeTruthy()
  const reviews = fetcher.mock.calls.filter(([url]) => String(url).endsWith('/review'))
  expect(reviews).toHaveLength(1)
  expect(JSON.parse(String(reviews[0][1]?.body))).toEqual({ revision: 3, resultDigest: digestA, approve: true })
  expect((screen.getByRole('button', { name: 'Approve' }) as HTMLButtonElement).disabled).toBe(false)
  fireEvent.click(screen.getByRole('button', { name: 'Approve' }))
  await waitFor(() => expect(fetcher.mock.calls.filter(([url]) => String(url).endsWith('/review'))).toHaveLength(2))
  const next = fetcher.mock.calls.filter(([url]) => String(url).endsWith('/review'))[1]
  expect(JSON.parse(String(next[1]?.body))).toEqual({ revision: 4, resultDigest: digestB, approve: true })
})

it('does not dispatch a selected target after its grant changes or expires', async () => {
  let targetReads = 0
  const now = Math.floor(Date.now() / 1000)
  const fetcher = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
    const path = String(input)
    if (path.endsWith('/channels')) return new Response(JSON.stringify({ channels: [{ id: 'c', name: 'Channel A' }] }))
    if (path.endsWith('/threads')) return new Response(JSON.stringify({ threads: [{ id: 'th', channelId: 'c', title: 'Thread A' }] }))
    if (path.endsWith('/channels/c/tasks')) return new Response(JSON.stringify({ tasks: [] }))
    if (path.endsWith('/members')) return new Response(JSON.stringify({ members: [{ kind: 'user', actorId: 'u', ownerPrincipalId: 'u', sessionRef: null, role: 'reviewer' }] }))
    if (path.endsWith('/messages')) return new Response(JSON.stringify({ messages: [] }))
    if (path.endsWith('/tasks/th')) return new Response(JSON.stringify({ threadId: 'th', objective: 'Work', state: 'ready', revision: 1, result: null, resultDigest: null, reviewPolicy: 'required' }))
    if (path.endsWith('/execution-targets')) { targetReads++; return new Response(JSON.stringify({ targets: [{ nodeId: 'node', grantId: targetReads === 1 ? 'old' : 'new', sessionRef: targetReads === 1 ? 'Old session' : 'New session', projectRef: null, revision: targetReads === 1 ? 1 : 2, expiresAt: targetReads < 3 ? now + 3600 : now - 1 }] })) }
    throw new Error(`Unexpected request ${path}`)
  })
  render(<Wrapper />)
  fireEvent.click(await screen.findByRole('button', { name: 'Channel A' }))
  fireEvent.click(await screen.findByRole('button', { name: 'Thread A' }))
  fireEvent.click(await screen.findByRole('button', { name: /Old session/ }))
  expect((screen.getByRole('button', { name: 'Dispatch' }) as HTMLButtonElement).disabled).toBe(false)
  fireEvent.click(screen.getByRole('button', { name: 'Refresh workspace' }))
  const replacement = await screen.findByRole('button', { name: /New session/ })
  expect((screen.getByRole('button', { name: 'Dispatch' }) as HTMLButtonElement).disabled).toBe(true)
  fireEvent.click(screen.getByRole('button', { name: 'Dispatch' }))
  expect(fetcher.mock.calls.filter(([url]) => String(url).endsWith('/dispatch'))).toHaveLength(0)
  fireEvent.click(replacement)
  // Re-selecting the replacement permits it while current; a later refresh expires it.
  expect((screen.getByRole('button', { name: 'Dispatch' }) as HTMLButtonElement).disabled).toBe(false)
  fireEvent.click(screen.getByRole('button', { name: 'Refresh workspace' }))
  await waitFor(() => expect(targetReads).toBeGreaterThanOrEqual(3))
  await waitFor(() => expect((screen.getByRole('button', { name: 'Dispatch' }) as HTMLButtonElement).disabled).toBe(true))
  fireEvent.click(screen.getByRole('button', { name: 'Dispatch' }))
  expect(fetcher.mock.calls.filter(([url]) => String(url).endsWith('/dispatch'))).toHaveLength(0)
})

it('renders user, agent owner and session as distinct identities', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path = String(input)
    if (path.endsWith('/channels')) return new Response(JSON.stringify({ channels: [{ id: 'c', name: 'Channel A' }] }))
    if (path.endsWith('/threads')) return new Response(JSON.stringify({ threads: [{ id: 'th', channelId: 'c', title: 'Thread A' }] }))
    if (path.endsWith('/channels/c/tasks')) return new Response(JSON.stringify({ tasks: [] }))
    if (path.endsWith('/members')) return new Response(JSON.stringify({ members: [{ kind: 'user', actorId: 'u', ownerPrincipalId: 'u', sessionRef: null, role: 'reviewer' }] }))
    if (path.includes('/threads/th/messages?')) return new Response(JSON.stringify({ previousCursor: null, messages: [{ id: 'm1', threadId: 'th', author: { kind: 'user', actorId: 'human-id', ownerPrincipalId: 'human-id', sessionRef: null }, body: 'Hello' }, { id: 'm2', threadId: 'th', author: { kind: 'agent', actorId: 'agent-id', ownerPrincipalId: 'human-id', sessionRef: 'session-id', membership_instance: 'internal-secret' }, body: 'Working' }] }))
    if (path.endsWith('/execution-targets')) return new Response(JSON.stringify({ targets: [] }))
    if (path.endsWith('/tasks/th')) return new Response('{}', { status: 404 })
    throw new Error(`Unexpected request ${path}`)
  })
  render(<Wrapper />)
  fireEvent.click(await screen.findByRole('button', { name: 'Channel A' }))
  fireEvent.click(await screen.findByRole('button', { name: 'Thread A' }))
  expect(await screen.findByText('User · human-id')).toBeTruthy()
  expect(screen.getByText('Agent · agent-id')).toBeTruthy()
  const toggle = screen.getByRole('button', { name: 'Agent · agent-id' })
  const user = userEvent.setup()
  expect(toggle.getAttribute('aria-expanded')).toBe('false')
  expect(screen.queryByText(/Actor agent-id · Owner human-id/)).toBeNull()
  toggle.focus(); await user.keyboard('{Enter}')
  expect(toggle.getAttribute('aria-expanded')).toBe('true')
  expect(screen.getByText(/Actor agent-id · Owner human-id/).textContent).toContain('Session session-id')
  expect(screen.queryByText(/internal-secret/)).toBeNull()
  await user.keyboard(' ')
  expect(toggle.getAttribute('aria-expanded')).toBe('false')
  expect(screen.queryByText(/Actor agent-id · Owner human-id/)).toBeNull()
  expect(screen.getByText('Working')).toBeTruthy()
})

describe('review membership authorization', () => {
  const makeActor = (kind: 'user' | 'agent', role: string) => ({ kind, actorId: 'u', ownerPrincipalId: 'u', sessionRef: null, role })
  it.each([
    ['member', [makeActor('user', 'member')], false],
    ['unknown role', [makeActor('user', 'future')], false],
    ['agent reviewer', [makeActor('agent', 'reviewer')], false],
    ['user reviewer', [makeActor('user', 'reviewer')], true],
    ['user owner', [makeActor('user', 'owner')], true],
  ])('%s controls only human review', async (_label, memberRows, allowed) => {
    vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
      const path = String(input)
      if (path.endsWith('/channels')) return new Response(JSON.stringify({ channels: [{ id: 'c', name: 'Channel A' }] }))
      if (path.endsWith('/channels/c/tasks')) return new Response(JSON.stringify({ tasks: [] }))
    if (path.endsWith('/members')) return new Response(JSON.stringify({ members: memberRows }))
      if (path.endsWith('/threads')) return new Response(JSON.stringify({ threads: [{ id: 'th', channelId: 'c', title: 'Thread A' }] }))
      if (path.endsWith('/messages')) return new Response(JSON.stringify({ messages: [] }))
      if (path.endsWith('/execution-targets')) return new Response(JSON.stringify({ targets: [] }))
      if (path.endsWith('/tasks/th')) return new Response(JSON.stringify({ threadId: 'th', objective: 'Work', state: 'awaiting_review', revision: 1, result: 'Result', resultDigest: 'a'.repeat(64), reviewPolicy: 'required' }))
      throw new Error(`Unexpected ${path}`)
    })
    render(<Wrapper />)
    fireEvent.click(await screen.findByRole('button', { name: 'Channel A' }))
    fireEvent.click(await screen.findByRole('button', { name: 'Thread A' }))
    await screen.findByText('Result')
    await waitFor(() => expect(Boolean(screen.queryByRole('button', { name: 'Approve' }))).toBe(allowed))
  })
  it('clears previously authorized members when refresh fails', async () => {
    let memberReads = 0
    vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
      const path = String(input)
      if (path.endsWith('/channels')) return new Response(JSON.stringify({ channels: [{ id: 'c', name: 'Channel A' }] }))
      if (path.endsWith('/channels/c/tasks')) return new Response(JSON.stringify({ tasks: [] }))
    if (path.endsWith('/members')) { memberReads++; return memberReads === 1 ? new Response(JSON.stringify({ members: [makeActor('user', 'reviewer')] })) : new Response('{}', { status: 503 }) }
      if (path.endsWith('/threads')) return new Response(JSON.stringify({ threads: [{ id: 'th', channelId: 'c', title: 'Thread A' }] }))
      if (path.endsWith('/messages')) return new Response(JSON.stringify({ messages: [] }))
      if (path.endsWith('/execution-targets')) return new Response(JSON.stringify({ targets: [] }))
      if (path.endsWith('/tasks/th')) return new Response(JSON.stringify({ threadId: 'th', objective: 'Work', state: 'awaiting_review', revision: 1, result: 'Result', resultDigest: 'a'.repeat(64), reviewPolicy: 'required' }))
      throw new Error(`Unexpected ${path}`)
    })
    render(<Wrapper />)
    fireEvent.click(await screen.findByRole('button', { name: 'Channel A' }))
    fireEvent.click(await screen.findByRole('button', { name: 'Thread A' }))
    expect(await screen.findByRole('button', { name: 'Approve' })).toBeTruthy()
    await userEvent.click(screen.getByRole('button', { name: 'Channel members for Channel A' }))
    const reviewer = await screen.findByRole('menuitem', { name: /User · u/ })
    expect(reviewer.textContent).toMatch(/· reviewer/)
    await userEvent.keyboard('{Escape}')
    fireEvent.click(screen.getByRole('button', { name: 'Refresh workspace' }))
    expect(await screen.findByText('Members unavailable')).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Approve' })).toBeNull()
    expect(screen.queryByRole('menuitem', { name: /User · u/ })).toBeNull()
  })
})

describe('channel review queue', () => {
  const reviewTask = { threadId: 'queued-thread', objective: 'Review this result', state: 'awaiting_review', revision: 3, result: 'Ready for review', resultDigest: 'a'.repeat(64), reviewPolicy: 'required' }
  function mockQueue(failRefresh = false) {
    let queueReads = 0
    return vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      const path = String(input)
      if (path.endsWith('/channels')) return new Response(JSON.stringify({ channels: [{ id: 'c', name: 'Channel A' }] }))
      if (path.endsWith('/channels/c/tasks')) { queueReads++; return failRefresh && queueReads > 1 ? new Response('{}', { status: 403 }) : new Response(JSON.stringify({ tasks: [reviewTask, { ...reviewTask, threadId: 'ready', objective: 'Not awaiting review', state: 'ready', result: null, resultDigest: null }] })) }
      if (path.endsWith('/members')) return new Response(JSON.stringify({ members: [{ kind: 'user', actorId: 'u', ownerPrincipalId: 'u', sessionRef: null, role: 'reviewer' }] }))
      if (path.endsWith('/threads')) return new Response(JSON.stringify({ threads: [{ id: 'queued-thread', channelId: 'c', title: 'Review discussion' }] }))
      if (path.endsWith('/messages')) return new Response(JSON.stringify({ messages: [] }))
      if (path.endsWith('/execution-targets')) return new Response(JSON.stringify({ targets: [] }))
      if (path.endsWith('/tasks/queued-thread')) return new Response(JSON.stringify(reviewTask))
      throw new Error(`Unexpected request ${path} ${init?.method}`)
    })
  }
  it('finds awaiting review before opening a thread', async () => {
    const fetcher = mockQueue()
    render(<Wrapper />)
    fireEvent.click(await screen.findByRole('button', { name: 'Channel A' }))
    expect(await screen.findByRole('button', { name: 'Review this result' })).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Not awaiting review' })).toBeNull()
    expect(fetcher.mock.calls.some(([url]) => String(url).endsWith('/tasks/queued-thread'))).toBe(false)
    expect(fetcher.mock.calls.some(([, init]) => init?.method === 'POST')).toBe(false)
  })
  it('opens the authorized task thread and preserves the review gate', async () => {
    const fetcher = mockQueue()
    render(<Wrapper />)
    fireEvent.click(await screen.findByRole('button', { name: 'Channel A' }))
    const review = await screen.findByRole('button', { name: 'Review this result' })
    await waitFor(() => expect((review as HTMLButtonElement).disabled).toBe(false))
    fireEvent.click(review)
    expect(await screen.findByText('Ready for review')).toBeTruthy()
    expect(await screen.findByRole('button', { name: 'Approve' })).toBeTruthy()
    expect(fetcher.mock.calls.some(([url]) => String(url).endsWith('/tasks/queued-thread'))).toBe(true)
    expect(fetcher.mock.calls.some(([, init]) => init?.method === 'POST')).toBe(false)
  })
  it('hides the previous queue when refresh returns forbidden', async () => {
    mockQueue(true)
    render(<Wrapper />)
    fireEvent.click(await screen.findByRole('button', { name: 'Channel A' }))
    expect(await screen.findByRole('button', { name: 'Review this result' })).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Refresh workspace' }))
    expect(await screen.findByText('Access unavailable')).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Review this result' })).toBeNull()
  })
})
it('does not carry a late review queue into another tenant', async () => {
  let finishOld!: (response: Response) => void
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path = String(input)
    if (path.endsWith('/channels')) return new Response(JSON.stringify({ channels: [{ id: 'c', name: 'Channel A' }] }))
    if (path.endsWith('/channels/c/tasks')) return path.includes('/old/') ? new Promise(resolve => { finishOld = resolve }) : new Response(JSON.stringify({ tasks: [] }))
    if (path.endsWith('/members')) return new Response(JSON.stringify({ members: [] }))
    if (path.endsWith('/threads')) return new Response(JSON.stringify({ threads: [{ id: 'queued-thread', channelId: 'c', title: 'Review discussion' }] }))
    if (path.endsWith('/execution-targets')) return new Response(JSON.stringify({ targets: [] }))
    throw new Error(`Unexpected ${path}`)
  })
  function Tenants() {
    const [tenant, setTenant] = useState('old'); const [intent, setIntent] = useState<HostedIntent | null>(null)
    return <QueryClientProvider client={new QueryClient()}><button onClick={() => setTenant('new')}>Switch tenant</button><HostedWorkspace key={tenant} tenant={tenant} principal="u" intent={intent} setIntent={setIntent} onUnauthorized={() => {}} /></QueryClientProvider>
  }
  render(<Tenants />)
  fireEvent.click(await screen.findByRole('button', { name: 'Channel A' }))
  await waitFor(() => expect(finishOld).toBeTypeOf('function'))
  fireEvent.click(screen.getByRole('button', { name: 'Switch tenant' }))
  fireEvent.click(await screen.findByRole('button', { name: 'Channel A' }))
  await waitFor(() => expect(screen.queryByText('Loading tasks…')).toBeNull())
  finishOld(new Response(JSON.stringify({ tasks: [{ threadId: 'th', objective: 'Old tenant task', state: 'awaiting_review', revision: 1, result: 'x', resultDigest: 'a'.repeat(64), reviewPolicy: 'required' }] })))
  await waitFor(() => expect(screen.queryByText('Old tenant task')).toBeNull())
})
describe('opening a scoped thread', () => {
  it.each([['authorized', 'th', true], ['not listed', 'other', false]])('%s requires the thread in the authorized channel list', async (_label, requested, allowed) => {
    const fetcher = vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
      const path = String(input)
      if (path.endsWith('/channels')) return new Response(JSON.stringify({ channels: [{ id: 'c', name: 'Channel A' }] }))
      if (path.endsWith('/members')) return new Response(JSON.stringify({ members: [] }))
      if (path.endsWith('/channels/c/tasks')) return new Response(JSON.stringify({ tasks: [] }))
      if (path.endsWith('/threads')) return new Response(JSON.stringify({ threads: [{ id: 'th', channelId: 'c', title: 'Thread A' }] }))
      if (path.endsWith('/execution-targets')) return new Response(JSON.stringify({ targets: [] }))
      if (path.endsWith('/messages')) return new Response(JSON.stringify({ messages: [] }))
      if (path.endsWith('/tasks/th')) return new Response('{}', { status: 404 })
      throw new Error(`Unexpected ${path}`)
    })
    function Selected() { const [intent, setIntent] = useState<HostedIntent | null>(null); return <QueryClientProvider client={new QueryClient()}><HostedWorkspace tenant="t" principal="u" intent={intent} setIntent={setIntent} onUnauthorized={() => {}} initialSelection={{ channelId: 'c', threadId: requested }} /></QueryClientProvider> }
    render(<Selected />)
    await screen.findByRole('button', { name: 'Thread A' })
    if (allowed) await screen.findByLabelText('Message')
    else await waitFor(() => expect(screen.queryByLabelText('Message')).toBeNull())
    expect(fetcher.mock.calls.some(([url]) => String(url).includes('/threads/other/messages'))).toBe(false)
  })
})
it('keeps channel chat mounted while a thread split opens and closes without a persistent details column', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path = String(input)
    if (path.endsWith('/channels')) return new Response(JSON.stringify({ channels: [{ id: 'c', name: 'Channel A' }] }))
    if (path.endsWith('/channels/c/tasks')) return new Response(JSON.stringify({ tasks: [] }))
    if (path.endsWith('/members')) return new Response(JSON.stringify({ members: [{ kind: 'agent', actorId: 'bot', ownerPrincipalId: 'u', sessionRef: 's1', role: 'member' }, { kind: 'user', actorId: 'u', ownerPrincipalId: 'u', sessionRef: null, role: 'owner' }] }))
    if (path.endsWith('/threads')) return new Response(JSON.stringify({ threads: [{ id: 'th', channelId: 'c', title: 'Thread A' }] }))
    if (path.includes('/messages')) return new Response(JSON.stringify({ messages: [], previousCursor: null }))
    if (path.endsWith('/execution-targets')) return new Response(JSON.stringify({ targets: [{ nodeId: 'n1', grantId: 'g', sessionRef: 's1', projectRef: null, revision: 1, expiresAt: 9_999_999_999 }] }))
    if (path.includes('/sessions/') && path.endsWith('/status')) return Response.json({ displayState: 'working', state: 'working', observedAtMs: 1, sessionId: 's1' })
    if (path.endsWith('/tasks/th')) return new Response('{}', { status: 404 })
    throw new Error(`Unexpected ${path}`)
  })
  render(<Wrapper />)
  fireEvent.click(await screen.findByRole('button', { name: 'Channel A' }))
  expect(screen.queryByRole('complementary', { name: 'Channel details' })).toBeNull()
  expect(screen.getByRole('tab', { name: 'Chat' })).toBeTruthy()
  expect(screen.getByRole('tab', { name: 'Super Agent' })).toBeTruthy()
  expect(screen.getByRole('tab', { name: 'Files' })).toBeTruthy()
  expect(screen.getByRole('tab', { name: 'Tasks' })).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Members' })).toBeNull()
  await userEvent.click(screen.getByRole('button', { name: 'Channel members for Channel A' }))
  const agentItem = await screen.findByRole('menuitem', { name: /Agent · bot/ })
  expect(agentItem.textContent).toMatch(/· member/)
  const userItem = screen.getByRole('menuitem', { name: /User · u/ })
  expect(userItem.textContent).toMatch(/· owner/)
  await userEvent.keyboard('{Escape}')
  const panel = screen.getByRole('region', { name: 'Channel' })
  panel.scrollTop = 73
  fireEvent.click(await screen.findByRole('button', { name: 'Thread A' }))
  expect(await screen.findByRole('complementary', { name: 'Thread' })).toBeTruthy()
  expect(screen.queryByRole('complementary', { name: 'Channel details' })).toBeNull()
  expect(screen.getByRole('region', { name: 'Channel' })).toBe(panel)
  expect(panel.scrollTop).toBe(73)
  fireEvent.click(screen.getByRole('button', { name: 'Close' }))
  expect(screen.queryByRole('complementary', { name: 'Thread' })).toBeNull()
  expect(screen.queryByRole('complementary', { name: 'Channel details' })).toBeNull()
  expect(screen.getByRole('region', { name: 'Channel' })).toBe(panel)
  expect(panel.scrollTop).toBe(73)
  await userEvent.click(screen.getByRole('tab', { name: 'Files' }))
  expect(await screen.findByText('No files yet')).toBeTruthy()
  expect(screen.queryByRole('complementary', { name: 'Channel details' })).toBeNull()
  await userEvent.click(screen.getByRole('tab', { name: 'Tasks' }))
  expect(await screen.findByText('Pending approvals')).toBeTruthy()
  await userEvent.click(screen.getByRole('button', { name: 'Channel members for Channel A' }))
  await userEvent.click(await screen.findByRole('menuitem', { name: /Agent · bot/ }))
  expect(await screen.findByRole('heading', { name: /Agent · bot/ })).toBeTruthy()
  expect(screen.getByRole('meter', { name: 'Context window usage' })).toBeTruthy()
  expect(screen.queryByRole('complementary', { name: 'Session details' })).toBeNull()
  await userEvent.click(await screen.findByRole('button', { name: 'Back' }))
  expect(screen.queryByRole('complementary', { name: 'Channel details' })).toBeNull()
})
it('keeps channel draft and retries an uncertain send with the same key while Thread opens', async () => {
  let writes = 0
  const fetcher = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
    const path = String(input)
    if (path.endsWith('/channels')) return new Response(JSON.stringify({ channels: [{ id: 'c', name: 'Channel A' }] }))
    if (path.includes('/channels/c/messages') && init?.method === 'POST') { writes++; if (writes === 1) throw new TypeError('lost'); return new Response(JSON.stringify({ id: 'm', channelId: 'c', author: { kind: 'user', actorId: 'u', ownerPrincipalId: 'u', sessionRef: null }, body: 'channel draft', replyToMessageId: null })) }
    if (path.includes('/channels/c/messages')) return new Response(JSON.stringify({ messages: [], previousCursor: null }))
    if (path.endsWith('/channels/c/tasks')) return new Response(JSON.stringify({ tasks: [] }))
    if (path.endsWith('/members')) return new Response(JSON.stringify({ members: [] }))
    if (path.endsWith('/threads')) return new Response(JSON.stringify({ threads: [{ id: 'th', channelId: 'c', title: 'Thread A' }] }))
    if (path.endsWith('/execution-targets')) return new Response(JSON.stringify({ targets: [] }))
    if (path.endsWith('/messages')) return new Response(JSON.stringify({ messages: [] }))
    if (path.endsWith('/tasks/th')) return new Response('{}', { status: 404 })
    throw new Error(`Unexpected ${path}`)
  })
  render(<Wrapper />)
  fireEvent.click(await screen.findByRole('button', { name: 'Channel A' }))
  const draft = await screen.findByLabelText('Message channel')
  fireEvent.change(draft, { target: { value: 'channel draft' } })
  fireEvent.click(await screen.findByRole('button', { name: 'Thread A' }))
  expect((screen.getByLabelText('Message channel') as HTMLInputElement).value).toBe('channel draft')
  fireEvent.click(screen.getByRole('button', { name: 'Close' }))
  expect((screen.getByLabelText('Message channel') as HTMLInputElement).value).toBe('channel draft')
  fireEvent.click(screen.getByRole('button', { name: 'Send to channel' }))
  fireEvent.click(await screen.findByRole('button', { name: 'Retry same request' }))
  await waitFor(() => expect(writes).toBe(2))
  const calls = fetcher.mock.calls.filter(([url, init]) => String(url).includes('/channels/c/messages') && init?.method === 'POST')
  expect(calls[0][1]?.body).toBe(calls[1][1]?.body)
  expect((calls[0][1]?.headers as Record<string, string>)['Idempotency-Key']).toBe((calls[1][1]?.headers as Record<string, string>)['Idempotency-Key'])
})
it('exposes Ask only in an authorized selected thread',async()=>{
 vi.spyOn(globalThis,'fetch').mockImplementation(async input=>{const p=String(input);if(p.endsWith('/channels'))return new Response(JSON.stringify({channels:[{id:'c',name:'Channel A'}]}));if(p.endsWith('/members'))return new Response(JSON.stringify({members:[{kind:'user',actorId:'u',ownerPrincipalId:'u',sessionRef:null,role:'member'}]}));if(p.endsWith('/threads'))return new Response(JSON.stringify({threads:[{id:'th',channelId:'c',title:'Thread A'}]}));if(p.includes('/human-requests'))return new Response(JSON.stringify({requests:[]}));if(p.includes('/messages?'))return new Response(JSON.stringify({messages:[],previousCursor:null}));if(p.endsWith('/messages'))return new Response(JSON.stringify({messages:[]}));if(p.endsWith('/tasks'))return new Response(JSON.stringify({tasks:[]}));if(p.endsWith('/execution-targets'))return new Response(JSON.stringify({targets:[]}));return new Response('{}',{status:404})})
 render(<Wrapper/>);fireEvent.click(await screen.findByRole('button',{name:'Channel A'}));expect(screen.queryByRole('button',{name:'Ask'})).toBeNull();fireEvent.click(await screen.findByRole('button',{name:'Thread A'}));expect(await screen.findByRole('button',{name:'Ask'})).toBeTruthy()
})

it('navigates to a newly created Thread only after it appears in the authorized list', async () => {
  let created = false
  vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
    const path = String(input)
    if (path.endsWith('/channels')) return Response.json({channels:[{id:'new-c',name:'New channel'}]})
    if (path.endsWith('/threads') && init?.method === 'POST') { created = true; return Response.json({id:'new-th',channelId:'new-c',title:'Created'}) }
    if (path.endsWith('/threads')) return Response.json({threads:created ? [{id:'new-th',channelId:'new-c',title:'Created'}] : []})
    if (path.endsWith('/members')) return Response.json({members:[]})
    if (path.endsWith('/tasks')) return Response.json({tasks:[]})
    if (path.endsWith('/execution-targets')) return Response.json({targets:[]})
    if (path.includes('/messages?')) return Response.json({messages:[],previousCursor:null})
    if (path.endsWith('/messages')) return Response.json({messages:[]})
    return new Response('{}',{status:404})
  })
  const change = vi.fn()
  function View() { const [intent,setIntent]=useState<HostedIntent|null>(null); return <QueryClientProvider client={new QueryClient({defaultOptions:{queries:{retry:false}}})}><HostedWorkspace tenant="t" principal="u" intent={intent} setIntent={setIntent} onUnauthorized={()=>{}} initialSelection={{channelId:'new-c'}} externalNavigation onThreadChange={change}/></QueryClientProvider> }
  render(<View />)
  await screen.findByLabelText('Message channel')
  fireEvent.click(screen.getByRole('button',{name:'New thread'}))
  fireEvent.change(await screen.findByLabelText('Thread title'),{target:{value:'Created'}})
  fireEvent.click(screen.getByRole('button',{name:'Create thread'}))
  await waitFor(()=>expect(change).toHaveBeenCalledWith('new-c','new-th'))
})

it('ignores a late prior tenant Channel list with the same ID', async () => {
  let finishOld!: (r:Response)=>void
  const fetcher=vi.spyOn(globalThis,'fetch').mockImplementation(async input=>{
    const path=String(input)
    if(path.includes('/tenants/old/channels')&&path.endsWith('/channels')) return new Promise(resolve=>{finishOld=resolve})
    if(path.endsWith('/channels')) return Response.json({channels:[{id:'shared-id',name:'New tenant channel'}]})
    if(path.endsWith('/members')) return Response.json({members:[]})
    if(path.endsWith('/threads')) return Response.json({threads:[]})
    if(path.endsWith('/tasks')) return Response.json({tasks:[]})
    if(path.endsWith('/execution-targets')) return Response.json({targets:[]})
    if(path.includes('/messages?')) return Response.json({messages:[],previousCursor:null})
    return new Response('{}',{status:404})
  })
  const qc=new QueryClient({defaultOptions:{queries:{retry:false}}})
  function View(){const [tenant,setTenant]=useState('old');const [intent,setIntent]=useState<HostedIntent|null>(null);return <QueryClientProvider client={qc}><button onClick={()=>setTenant('new')}>Switch scope</button><HostedWorkspace key={tenant} tenant={tenant} principal="u" intent={intent} setIntent={setIntent} onUnauthorized={()=>{}} initialSelection={{channelId:'shared-id'}} externalNavigation/></QueryClientProvider>}
  render(<View />)
  await waitFor(()=>expect(finishOld).toBeDefined())
  fireEvent.click(screen.getByText('Switch scope'))
  await screen.findByLabelText('Message channel')
  finishOld(Response.json({channels:[{id:'shared-id',name:'Old tenant channel'}]}))
  await waitFor(()=>expect(screen.queryByText('Old tenant channel')).toBeNull())
  expect(fetcher.mock.calls.some(([url])=>String(url).includes('/tenants/old/channels/shared-id/messages'))).toBe(false)
})
it('routes an awaiting-review task only when its Thread is in the current Channel list', async () => {
 const change=vi.fn()
 vi.spyOn(globalThis,'fetch').mockImplementation(async input=>{const path=String(input);if(path.endsWith('/channels'))return Response.json({channels:[{id:'queue-c',name:'Queue'}]});if(path.endsWith('/members'))return Response.json({members:[]});if(path.endsWith('/threads'))return Response.json({threads:[{id:'allowed-th',channelId:'queue-c',title:'Allowed'}]});if(path.endsWith('/tasks'))return Response.json({tasks:[{threadId:'allowed-th',objective:'Allowed review',state:'awaiting_review',revision:1,result:'ok',resultDigest:'a'.repeat(64),reviewPolicy:'required'},{threadId:'foreign-th',objective:'Foreign review',state:'awaiting_review',revision:1,result:'ok',resultDigest:'b'.repeat(64),reviewPolicy:'required'}]});if(path.endsWith('/execution-targets'))return Response.json({targets:[]});if(path.includes('/messages?'))return Response.json({messages:[],previousCursor:null});return new Response('{}',{status:404})})
 function View(){const [intent,setIntent]=useState<HostedIntent|null>(null);return <QueryClientProvider client={new QueryClient({defaultOptions:{queries:{retry:false}}})}><HostedWorkspace tenant="t" principal="u" intent={intent} setIntent={setIntent} onUnauthorized={()=>{}} initialSelection={{channelId:'queue-c'}} externalNavigation onThreadChange={change}/></QueryClientProvider>}
 render(<View/>);const allowed=await screen.findByRole('button',{name:'Allowed review'});await waitFor(()=>expect((allowed as HTMLButtonElement).disabled).toBe(false));expect((screen.getByRole('button',{name:'Foreign review'}) as HTMLButtonElement).disabled).toBe(true);fireEvent.click(allowed);expect(change).toHaveBeenCalledWith('queue-c','allowed-th');expect(change).toHaveBeenCalledTimes(1)
})
it('does not navigate to a created Thread after the route changes during the request', async () => {
 let finish!: (r:Response)=>void
 const change=vi.fn()
 vi.spyOn(globalThis,'fetch').mockImplementation(async (input,init)=>{const path=String(input);if(path.endsWith('/channels'))return Response.json({channels:[{id:'first',name:'First'},{id:'second',name:'Second'}]});if(path.endsWith('/threads')&&init?.method==='POST')return new Promise(resolve=>{finish=resolve});if(path.endsWith('/threads'))return Response.json({threads:[{id:'made',channelId:path.includes('/channels/first/')?'first':'second',title:'Made'}]});if(path.endsWith('/members'))return Response.json({members:[]});if(path.endsWith('/tasks'))return Response.json({tasks:[]});if(path.endsWith('/execution-targets'))return Response.json({targets:[]});if(path.includes('/messages?'))return Response.json({messages:[],previousCursor:null});return new Response('{}',{status:404})})
 const qc=new QueryClient({defaultOptions:{queries:{retry:false}}})
 function View(){const [channel,setChannel]=useState('first');const [intent,setIntent]=useState<HostedIntent|null>(null);return <QueryClientProvider client={qc}><button onClick={()=>setChannel('second')}>Change route</button><HostedWorkspace tenant="t" principal="u" intent={intent} setIntent={setIntent} onUnauthorized={()=>{}} initialSelection={{channelId:channel}} externalNavigation onThreadChange={change}/></QueryClientProvider>}
 render(<View/>);await screen.findByLabelText('Message channel');fireEvent.click(screen.getByRole('button',{name:'New thread'}));fireEvent.change(await screen.findByLabelText('Thread title'),{target:{value:'Made'}});fireEvent.click(screen.getByRole('button',{name:'Create thread'}));await waitFor(()=>expect(finish).toBeDefined());fireEvent.click(screen.getByText('Change route'));finish(Response.json({id:'made',channelId:'first',title:'Made'}));await waitFor(()=>expect(screen.queryByText('Request awaiting confirmation')).toBeNull());expect(change).not.toHaveBeenCalled()
})

it('keeps Thread message identities and ordering scoped when switching threads', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path=String(input)
    if(path.endsWith('/channels')) return Response.json({channels:[{id:'c',name:'Channel A'}]})
    if(path.endsWith('/members')) return Response.json({members:[]})
    if(path.endsWith('/threads')) return Response.json({threads:[{id:'th1',channelId:'c',title:'Thread one'},{id:'th2',channelId:'c',title:'Thread two'}]})
    if(path.includes('/human-requests')) return Response.json({requests:[]})
    if(path.includes('/channels/c/messages')) return Response.json({messages:[],previousCursor:null})
    if(path.includes('/threads/th1/messages?')) return Response.json({previousCursor:null,messages:[{id:'same-id',threadId:'th1',author:{kind:'user',actorId:'u',ownerPrincipalId:'u',sessionRef:null},body:'First'}, {id:'m2',threadId:'th1',author:{kind:'user',actorId:'u',ownerPrincipalId:'u',sessionRef:null},body:'Second'}]})
    if(path.includes('/threads/th2/messages?')) return Response.json({previousCursor:null,messages:[{id:'same-id',threadId:'th2',author:{kind:'user',actorId:'u',ownerPrincipalId:'u',sessionRef:null},body:'Other thread'}]})
    if(path.endsWith('/tasks')) return Response.json({tasks:[]})
    if(path.includes('/tasks/')) return new Response('{}',{status:404})
    if(path.endsWith('/execution-targets')) return Response.json({targets:[]})
    return new Response('{}',{status:404})
  })
  render(<Wrapper />);fireEvent.click(await screen.findByRole('button',{name:'Channel A'}));fireEvent.click(await screen.findByRole('button',{name:'Thread one'}))
  const first=await screen.findByText('First');const second=await screen.findByText('Second');expect(first.compareDocumentPosition(second) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  const thread=screen.getByRole('complementary',{name:'Thread'});const oldScroller=thread.querySelector('[data-slot="message-scroller"]');expect(oldScroller?.querySelectorAll('[data-slot="message-scroller-item"]')).toHaveLength(2)
  fireEvent.click(screen.getByRole('button',{name:'Thread two'}));await screen.findByText('Other thread');expect(screen.queryByText('First')).toBeNull();expect(thread.querySelector('[data-slot="message-scroller"]')).not.toBe(oldScroller);expect(thread.querySelectorAll('[data-slot="message-scroller-item"]')).toHaveLength(1)
})

it('restores channel and thread positions only after their delayed messages load and isolates tenants', async () => {
  const pending = new Map<string, (response: Response) => void>()
  let failMessages = false
  const actor = { kind: 'user', actorId: 'u', ownerPrincipalId: 'u', sessionRef: null }
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path = String(input)
    if (path.endsWith('/channels')) return Response.json({ channels: [{ id: 'a', name: 'Channel A' }, { id: 'b', name: 'Channel B' }] })
    if (path.endsWith('/threads')) return Response.json({ threads: path.includes('/channels/a/') ? [{ id: 't1', channelId: 'a', title: 'Thread one' }, { id: 't2', channelId: 'a', title: 'Thread two' }] : [] })
    if (path.endsWith('/members')) return Response.json({ members: [] })
    if (path.endsWith('/execution-targets')) return Response.json({ targets: [] })
    if (path.endsWith('/tasks')) return Response.json({ tasks: [] })
    if (path.includes('/tasks/')) return Response.json({}, { status: 404 })
    if (path.includes('/channels/a/messages') && failMessages) return Response.json({}, { status: 500 })
    if (path.includes('/messages')) return new Promise<Response>(resolve => pending.set(path, resolve))
    return Response.json({}, { status: 404 })
  })
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  function View() { const [tenant,setTenant]=useState('t');const [intent,setIntent]=useState<HostedIntent|null>(null);return <QueryClientProvider client={client}><button onClick={()=>setTenant('other')}>Change tenant</button><button onClick={()=>{failMessages=!failMessages}}>Toggle message failure</button><HostedWorkspace tenant={tenant} principal="u" intent={intent} setIntent={setIntent} onUnauthorized={()=>{}} /></QueryClientProvider> }
  const resolveMessage = async (part: string, text: string, channel: boolean) => {
    await waitFor(() => expect([...pending.keys()].some(k => k.includes(part))).toBe(true))
    const key=[...pending.keys()].find(k=>k.includes(part))!; const finish=pending.get(key)!; pending.delete(key)
    const id=channel ? key.match(/channels\/([^/]+)\/messages/)![1] : key.match(/threads\/([^/]+)\/messages/)![1]
    finish(Response.json({ messages: [{ id: text, ...(channel ? { channelId: id, replyToMessageId: null } : { threadId: id }), author: actor, body: text }], previousCursor:null }))
    await screen.findByText(text)
  }
  render(<View />);fireEvent.click(await screen.findByRole('button',{name:'Channel A'}))
  await resolveMessage('/channels/a/messages','channel-a',true)
  const channelViewport = () => screen.getByLabelText('Channel conversation').querySelector('[data-slot="message-scroller-viewport"]') as HTMLElement
  const threadViewport = () => screen.getByLabelText('Thread').querySelector('[data-slot="message-scroller-viewport"]') as HTMLElement
  channelViewport().scrollTop=73;fireEvent.scroll(channelViewport())
  fireEvent.click(await screen.findByRole('button',{name:'Thread one'}));await resolveMessage('/threads/t1/messages','thread-one',false)
  threadViewport().scrollTop=41;fireEvent.scroll(threadViewport())
  fireEvent.click(screen.getByRole('button',{name:'Thread two'}));await resolveMessage('/threads/t2/messages','thread-two',false)
  fireEvent.click(screen.getByRole('button',{name:'Thread one'}));await screen.findByText('thread-one');await waitFor(()=>expect(threadViewport().scrollTop).toBe(41))
  fireEvent.click(screen.getByRole('button',{name:'Channel B'}));await resolveMessage('/channels/b/messages','channel-b',true)
  fireEvent.click(screen.getByRole('button',{name:'Channel A'}));await screen.findByText('channel-a');await waitFor(()=>expect(channelViewport().scrollTop).toBe(73))
  fireEvent.click(screen.getByRole('button',{name:'Toggle message failure'}));fireEvent.click(screen.getByRole('button',{name:'Refresh workspace'}))
  await screen.findByText('Messages unavailable');expect(screen.queryByLabelText('Channel conversation')?.querySelector('[data-slot="message-scroller-viewport"]')).toBeNull()
  fireEvent.click(screen.getByRole('button',{name:'Toggle message failure'}));fireEvent.click(screen.getByRole('button',{name:'Refresh workspace'}))
  await resolveMessage('/tenants/t/channels/a/messages','channel-a-recovered',true);await waitFor(()=>expect(channelViewport().scrollTop).toBe(73))
  fireEvent.click(screen.getByRole('button',{name:'Change tenant'}));await resolveMessage('/tenants/other/channels/a/messages','other-channel-a',true)
  await waitFor(()=>expect(channelViewport().scrollTop).toBe(0))
})

it('submits one create request for a double click on Create thread', async () => {
  let posts = 0
  vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
    const path = String(input)
    if (path.endsWith('/channels')) return Response.json({ channels: [{ id: 'c', name: 'Channel' }] })
    if (path.endsWith('/threads') && init?.method === 'POST') { posts += 1; return Response.json({ id: 'th', channelId: 'c', title: 'T' }) }
    if (path.endsWith('/threads')) return Response.json({ threads: [] })
    if (path.endsWith('/members')) return Response.json({ members: [] })
    if (path.endsWith('/tasks')) return Response.json({ tasks: [] })
    if (path.endsWith('/execution-targets')) return Response.json({ targets: [] })
    if (path.includes('/messages?')) return Response.json({ messages: [], previousCursor: null })
    if (path.endsWith('/messages')) return Response.json({ messages: [] })
    return new Response('{}', { status: 404 })
  })
  function View() { const [intent, setIntent] = useState<HostedIntent | null>(null); return <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}><HostedWorkspace tenant="t" principal="u" intent={intent} setIntent={setIntent} onUnauthorized={() => {}} initialSelection={{ channelId: 'c' }} externalNavigation /></QueryClientProvider> }
  render(<View />)
  await screen.findByLabelText('Message channel')
  fireEvent.click(screen.getByRole('button', { name: 'New thread' }))
  fireEvent.change(await screen.findByLabelText('Thread title'), { target: { value: 'T' } })
  const button = screen.getByRole('button', { name: 'Create thread' })
  fireEvent.click(button)
  fireEvent.click(button)
  await waitFor(() => expect(posts).toBeGreaterThan(0))
  expect(posts).toBe(1)
})
