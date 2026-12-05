// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { MachineReadError, parseMachineInventory, type MachineReader, type MachineUsage } from '@/data/machine-read'
import { MachineDetails } from './machine-details'

const at = '2026-11-23T12:00:00Z'
const sample: MachineUsage = {
  nodeId: 'm1',
  displayName: 'Mac',
  reachable: true,
  updatedAt: at,
  providers: [],
  systemMetrics: {
    cpuPercent: 20,
    gpuPercent: 0,
    memoryUsedBytes: 4 * 1024 ** 3,
    memoryTotalBytes: 16 * 1024 ** 3,
    diskPercent: 75,
    sampledAt: at,
    observation: { status: 'partial', source: 'local', sampledAt: at },
  },
}

function reader(key: string): MachineReader {
  return {
    scopeKey: key,
    nodeId: 'm1',
    usage: vi.fn().mockResolvedValue(sample),
    sessions: vi.fn().mockResolvedValue({
      nodeId: 'm1',
      inventoryStale: false,
      staleProviders: [],
      observation: { status: 'partial', source: 'scan', reason: 'machine_session_limit_reached' },
      sessions: [{ nodeId: 'm1', sessionId: 's1', title: 'Work', agentType: 'codex', status: 'idle', updatedAt: at }],
    }),
    projects: vi.fn().mockResolvedValue({
      nodeId: 'm1',
      observation: { status: 'available', source: 'session_workspaces', sampledAt: at },
      projects: [{ path: '/work/pharos', name: 'pharos', remoteKey: 'github.com/pai/pharos', kind: 'git', sessionCount: 2, agentTypes: ['codex'] }],
    }),
  }
}

afterEach(cleanup)

it('pages a selected workspace on the Server and preserves descendant rows and cursor scope', async () => {
  const r = reader('workspace')
  r.workspaceFiltering = true
  const base = { nodeId: 'm1', inventoryStale: false, staleProviders: [], sourceComplete: false, snapshotId: 'snap', asOf: at }
  const row = { nodeId: 'm1', sessionId: 'one', title: 'Nested work', workspacePath: '/work/pharos/sub', agentType: 'codex', status: 'idle', updatedAt: at }
  r.sessions = vi.fn()
    .mockResolvedValueOnce({ ...base, nextCursor: 'next', sessions: [row] })
    .mockResolvedValueOnce({ ...base, nextCursor: null, sessions: [{ ...row, sessionId: 'two', title: 'Older nested work' }] })
  render(<MachineDetails reader={r} displayName="Mac" onSelectSession={vi.fn()} pageQuery={{ mtab: 'sessions', mproject: JSON.stringify(['/work/pharos']) }} />)
  expect(await screen.findByText('Nested work')).toBeTruthy()
  expect(r.sessions).toHaveBeenNthCalledWith(1, expect.any(AbortSignal), { archived: 'include', limit: 100, workspacePath: '/work/pharos' })
  expect(r.sessions).toHaveBeenCalledTimes(1)
  await userEvent.click(screen.getByRole('button', { name: 'Load more' }))
  expect(await screen.findByText('Older nested work')).toBeTruthy()
  expect(r.sessions).toHaveBeenNthCalledWith(2, expect.any(AbortSignal), { archived: 'include', limit: 100, workspacePath: '/work/pharos', cursor: 'next' })
})

describe('MachineDetails', () => {
  it('renders poster metrics and opens a session from the Sessions tab', async () => {
    const select = vi.fn()
    render(<MachineDetails reader={reader('one')} displayName="Mac" onSelectSession={select} />)
    expect(await screen.findByRole('heading', { name: 'Mac' })).toBeTruthy()
    expect(screen.getByRole('meter', { name: 'CPU' })).toBeTruthy()
    expect(screen.getByText('20%')).toBeTruthy()
    expect(screen.getByText('0%')).toBeTruthy()
    expect(screen.getByText(/4 GiB \/ 16 GiB/)).toBeTruthy()
    expect(screen.getByText('75%')).toBeTruthy()
    await userEvent.click(screen.getByRole('tab', { name: 'Sessions' }))
    expect(await screen.findByRole('button', { name: 'Open' })).toBeTruthy()
    const tableCard = screen.getByRole('table').closest<HTMLElement>('[data-slot="grid-card"]')!
    expect(within(tableCard).getByText('Partial')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Open' }))
    expect(select).toHaveBeenCalledWith('m1', 's1')
  })

  it('keeps title, tabs and metrics in the same hero above the flush content', async () => {
    render(<MachineDetails reader={reader('tabs-card')} displayName="Mac" onSelectSession={vi.fn()} />)
    expect(await screen.findByRole('heading', { name: 'Mac' })).toBeTruthy()
    const tablist = screen.getByRole('tablist')
    const grid = tablist.closest('[data-slot="flush-card-grid"]')
    expect(grid).toBeTruthy()
    const cards = grid!.querySelectorAll('[data-slot="grid-card"]')
    expect(cards.length).toBeGreaterThanOrEqual(1)
    expect(cards[0]!.contains(tablist)).toBe(true)
    expect(tablist.closest('[data-slot=card-hero]')?.parentElement).toBe(cards[0])
    expect(cards[0]!.getAttribute('data-variant')).toBe('crosshair')
    expect(cards[0]!.querySelector('[data-slot=flush-card-grid]')).toBeNull()
    expect(tablist.getAttribute('data-variant')).toBe('in-card')
    const hero = tablist.closest('[data-slot="card-hero"]')!
    const title = screen.getByRole('heading', { name: 'Mac' })
    expect(hero.contains(title)).toBe(true)
    expect(hero.contains(screen.getByRole('meter', { name: 'CPU' }))).toBe(true)
    expect(title.compareDocumentPosition(tablist) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(hero.querySelector('table')).toBeNull()
    await userEvent.click(screen.getByRole('tab', { name: 'Sessions' }))
    const tablistAfter = screen.getByRole('tablist')
    const firstAfter = tablistAfter.closest('[data-slot="grid-card"]')
    expect(firstAfter).toBeTruthy()
    expect(tablistAfter.closest('[data-slot="flush-card-grid"]')?.querySelector('[data-slot="grid-card"]')).toBe(firstAfter)
    expect(firstAfter!.querySelector('table')).toBeNull()
    expect(screen.getByRole('table')).toBeTruthy()
  })

  it('does not display a prior identity response after the scope changes', async () => {
    let resolve!: (v: MachineUsage) => void
    const first = reader('first')
    first.usage = vi.fn(() => new Promise<MachineUsage>(r => { resolve = r }))
    const second = reader('second')
    second.usage = vi.fn().mockRejectedValue(new MachineReadError('forbidden', 'denied'))
    const view = render(<MachineDetails reader={first} displayName="First" onSelectSession={vi.fn()} />)
    view.rerender(<MachineDetails reader={second} displayName="Second" onSelectSession={vi.fn()} />)
    expect(await screen.findByText('Access denied')).toBeTruthy()
    resolve(sample)
    await waitFor(() => expect(screen.queryByText('20%')).toBeNull())
  })

  it('does not turn an unavailable inventory into an empty result', async () => {
    const r = reader('unavailable')
    r.sessions = vi.fn().mockResolvedValue({
      nodeId: 'm1',
      inventoryStale: false,
      staleProviders: [],
      observation: { status: 'unavailable', source: 'node' },
      sessions: [],
    })
    render(<MachineDetails reader={r} displayName="Mac" onSelectSession={vi.fn()} />)
    await userEvent.click(screen.getByRole('tab', { name: 'Sessions' }))
    expect(await screen.findByText('Unavailable')).toBeTruthy()
    expect(screen.queryByText('None')).toBeNull()
  })

  it('does not present an empty partial scan as a complete inventory', async () => {
    const r = reader('partial')
    r.sessions = vi.fn().mockResolvedValue({ nodeId: 'm1', inventoryStale: true, staleProviders: ['codex'], sessions: [] })
    render(<MachineDetails reader={r} displayName="Mac" onSelectSession={vi.fn()} />)
    await userEvent.click(screen.getByRole('tab', { name: 'Sessions' }))
    expect(await screen.findByText('Stale')).toBeTruthy()
    expect(screen.queryByText('None')).toBeNull()
  })

  it('loads a stable next page and restarts when the snapshot changes', async () => {
    const r = reader('pages')
    const session = { nodeId: 'm1', sessionId: 's1', title: 'First', agentType: 'codex', status: 'idle', updatedAt: at }
    r.sessions = vi.fn()
      .mockResolvedValueOnce({ nodeId: 'm1', inventoryStale: false, staleProviders: [], sourceComplete: false, snapshotId: 'snap', asOf: at, nextCursor: 'next', sessions: [session] })
      .mockResolvedValueOnce({ nodeId: 'm1', inventoryStale: false, staleProviders: [], sourceComplete: false, snapshotId: 'snap', asOf: at, nextCursor: 'last', sessions: [{ ...session, sessionId: 's2', title: 'Second' }] })
      .mockRejectedValueOnce(new MachineReadError('snapshot-expired', 'changed'))
      .mockResolvedValueOnce({ nodeId: 'm1', inventoryStale: false, staleProviders: [], sourceComplete: false, snapshotId: 'new', asOf: at, nextCursor: null, sessions: [] })
    render(<MachineDetails reader={r} displayName="Mac" onSelectSession={vi.fn()} />)
    await userEvent.click(screen.getByRole('tab', { name: 'Sessions' }))
    expect(await screen.findByText('First')).toBeTruthy()
    await userEvent.click(screen.getByRole('button', { name: 'Load more' }))
    expect(await screen.findByText('Second')).toBeTruthy()
    await userEvent.click(screen.getByRole('button', { name: 'Load more' }))
    expect(await screen.findByText('Expired')).toBeTruthy()
    await userEvent.click(screen.getByRole('button', { name: 'Refresh' }))
    const table = await screen.findByRole('table')
    expect(within(table.closest<HTMLElement>('[data-slot="grid-card"]')!).getByText('Partial')).toBeTruthy()
    expect(screen.queryByText('None')).toBeNull()
  })

  it('switches tabs and prefills Sessions filters from More', async () => {
    const onPageQueryChange = vi.fn()
    const r = reader('more')
    r.usage = vi.fn().mockResolvedValue({
      ...sample,
      providers: [{
        id: 'codex',
        name: 'Codex',
        provider: 'codex',
        plan: 'Plus',
        installed: true,
        status: 'ok',
        windows: [{ label: '5h', usedPercent: 40, display: '40%' }],
        sessionCount: 1,
      }],
    })
    render(
      <MachineDetails
        reader={r}
        displayName="Mac"
        onSelectSession={vi.fn()}
        pageQuery={{}}
        onPageQueryChange={onPageQueryChange}
      />,
    )
    expect(await screen.findByText('Codex')).toBeTruthy()
    await userEvent.click(screen.getByRole('button', { name: 'More' }))
    expect(onPageQueryChange).toHaveBeenCalledWith(expect.objectContaining({ mtab: 'sessions', magent: 'codex' }))
  })

  it('sorts and filters the Sessions table', async () => {
    const onPageQueryChange = vi.fn()
    const r = reader('filter-sort')
    r.sessions = vi.fn().mockResolvedValue({
      nodeId: 'm1',
      inventoryStale: false,
      staleProviders: [],
      sessions: [
        { nodeId: 'm1', sessionId: 's1', title: 'Alpha', agentType: 'codex', status: 'idle', updatedAt: '2026-11-23T12:00:00Z', workspacePath: '/work/pharos' },
        { nodeId: 'm1', sessionId: 's2', title: 'Beta', agentType: 'cursor', status: 'working', updatedAt: '2026-11-23T13:00:00Z', workspacePath: '/other' },
      ],
    })
    render(
      <MachineDetails
        reader={r}
        displayName="Mac"
        onSelectSession={vi.fn()}
        pageQuery={{ mtab: 'sessions', magent: 'codex' }}
        onPageQueryChange={onPageQueryChange}
      />,
    )
    expect(await screen.findByText('Alpha')).toBeTruthy()
    expect(screen.queryByText('Beta')).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: 'Provider options' }))
    await userEvent.click(screen.getByRole('button', { name: 'Clear filters' }))
    await userEvent.keyboard('{Escape}')
    expect(onPageQueryChange).toHaveBeenCalled()
    const titleHead = screen.getByRole('button', { name: /Title/ })
    await userEvent.click(titleHead)
    await userEvent.click(screen.getByRole('button', { name: 'Ascending' }))
    expect(onPageQueryChange).toHaveBeenCalledWith(expect.objectContaining({ msort: 'title' }))
  })

  it('shows missing metrics as em dash, never fabricated', async () => {
    const r = reader('dash')
    r.usage = vi.fn().mockResolvedValue({
      nodeId: 'm1',
      displayName: 'Mac',
      reachable: true,
      updatedAt: at,
      providers: [],
      systemMetrics: { sampledAt: at, observation: { status: 'partial', source: 'local', sampledAt: at } },
    })
    render(<MachineDetails reader={r} displayName="Mac" onSelectSession={vi.fn()} />)
    await screen.findByRole('heading', { name: 'Mac' })
    const meters = screen.getAllByRole('meter')
    expect(meters).toHaveLength(4)
    expect(screen.getAllByText('—').length).toBeGreaterThanOrEqual(4)
  })
})

it('queries inventory when the Status header archive selection changes', async () => {
  const r = reader('filter')
  render(<MachineDetails reader={r} displayName="Mac" onSelectSession={vi.fn()} />)
  await userEvent.click(screen.getByRole('tab', { name: 'Sessions' }))
  expect(await screen.findByText('Work')).toBeTruthy()
  expect(screen.queryByLabelText('Archive')).toBeNull()
  await userEvent.click(screen.getByRole('button', { name: 'Status options' }))
  expect(screen.getByRole('checkbox', { name: 'idle' })).toBeTruthy()
  await userEvent.click(screen.getByRole('checkbox', { name: 'Archived' }))
  await waitFor(() => expect(r.sessions).toHaveBeenLastCalledWith(expect.any(AbortSignal), { archived: 'only', limit: 100 }))

  await userEvent.click(await screen.findByRole('button', { name: 'Status options' }))
  expect((screen.getByRole('checkbox', { name: 'Archived' }) as HTMLInputElement).checked).toBe(true)
  await userEvent.click(screen.getByRole('button', { name: 'Clear filters' }))
  await waitFor(() => expect(r.sessions).toHaveBeenLastCalledWith(expect.any(AbortSignal), { archived: 'include', limit: 100 }))

  await userEvent.click(await screen.findByRole('button', { name: 'Status options' }))
  await userEvent.click(screen.getByRole('checkbox', { name: 'Active' }))
  await waitFor(() => expect(r.sessions).toHaveBeenLastCalledWith(expect.any(AbortSignal), { archived: 'hide', limit: 100 }))
})

it('lists discovered projects on the Projects tab', async () => {
  render(<MachineDetails reader={reader('projects')} displayName="Mac" onSelectSession={vi.fn()} />)
  await userEvent.click(screen.getByRole('tab', { name: 'Projects' }))
  expect(await screen.findByText('pharos')).toBeTruthy()
  expect(screen.getByText('github.com/pai/pharos')).toBeTruthy()
  expect(screen.getByText('2')).toBeTruthy()
})

it('draws provider quota windows as meters on Usage cards', async () => {
  const r = reader('quota')
  r.usage = vi.fn().mockResolvedValue({
    ...sample,
    providers: [{
      id: 'codex',
      name: 'Codex',
      provider: 'codex',
      plan: 'Plus',
      balance: '$12',
      sessionCount: 17,
      tokensUsed: 250,
      installed: true,
      status: 'ok',
      windows: [{ label: '5h', usedPercent: 40, display: '40%' }, { label: 'Weekly', unlimited: true }],
    }, {
      id: 'stub',
      name: 'Stub',
      provider: 'stub',
      installed: true,
      status: 'ok',
      windows: [],
    }],
  })
  render(<MachineDetails reader={r} displayName="Mac" onSelectSession={vi.fn()} />)
  const codex = await screen.findByRole('heading', { name: 'Codex' })
  const card = within(codex.parentElement!.parentElement!)
  expect(card.getByText('Sessions 17')).toBeTruthy()
  expect(card.getByText('Tokens 250')).toBeTruthy()
  expect(card.getByRole('meter', { name: '5h' })).toBeTruthy()
  expect(screen.getAllByRole('heading', { name: 'Codex' })).toHaveLength(1)
  expect(screen.getByRole('meter', { name: '5h' })).toBeTruthy()
  expect(within(screen.getByRole('meter', { name: '5h' }).parentElement!).getByText('40%')).toBeTruthy()
})

it('keeps header filters accessible for empty results and supports multiple provider selections', async () => {
  const onPageQueryChange = vi.fn()
  render(<MachineDetails reader={reader('multi-empty')} displayName="Mac" onSelectSession={vi.fn()}
    pageQuery={{ mtab: 'sessions', magent: '["missing","codex"]', mq: 'no match' }} onPageQueryChange={onPageQueryChange} />)
  await screen.findByRole('table')
  await userEvent.click(screen.getByRole('button', { name: 'Provider options' }))
  expect((screen.getByLabelText('codex') as HTMLInputElement).checked).toBe(true)
  expect((screen.getByLabelText('missing') as HTMLInputElement).checked).toBe(true)
  await userEvent.click(screen.getByLabelText('codex'))
  expect(onPageQueryChange).toHaveBeenCalledWith(expect.objectContaining({ magent: '["missing"]' }))
  await userEvent.keyboard('{Escape}')
  await userEvent.click(screen.getByRole('button', { name: 'Title options' }))
  await userEvent.clear(screen.getByRole('textbox', { name: 'Search sessions' }))
  expect(onPageQueryChange).toHaveBeenCalledWith(expect.objectContaining({ mq: undefined }))
})


it('renders the observed total for a truncated Server inventory', async () => {
  const r = reader('truncated')
  r.sessions = vi.fn().mockResolvedValue(parseMachineInventory({
    machineId: 'm1',
    inventoryStale: false,
    totalSessions: 1248,
    sessions: [{ machineId: 'm1', sessionId: 's1', title: 'Recent work', agentType: 'codex', status: 'idle', updatedAt: at }],
  }, 'm1'))
  render(<MachineDetails reader={r} displayName="Mac" onSelectSession={vi.fn()} />)
  await userEvent.click(screen.getByRole('tab', { name: 'Sessions' }))
  expect(await screen.findByText('Showing 1 of 1248')).toBeTruthy()
  expect(screen.getByText('Recent work')).toBeTruthy()
})

it('shows stale inventory alongside its transport count', async () => {
  const r = reader('stale-truncated')
  r.sessions = vi.fn().mockResolvedValue(parseMachineInventory({
    machineId: 'm1',
    inventoryStale: true,
    totalSessions: 1248,
    sessions: [{ machineId: 'm1', sessionId: 's1', title: 'Recent work', agentType: 'codex', status: 'idle', updatedAt: at }],
  }, 'm1'))
  render(<MachineDetails reader={r} displayName="Mac" onSelectSession={vi.fn()} />)
  await userEvent.click(screen.getByRole('tab', { name: 'Sessions' }))
  expect(await screen.findByText('Stale · Showing 1 of 1248')).toBeTruthy()
})
