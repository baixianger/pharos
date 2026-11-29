// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { MachineReadError, type MachineReader, type MachineUsage } from '@/data/machine-read'
import { MachineDetails } from './machine-details'
const at = '2026-11-23T12:00:00Z'
const sample: MachineUsage = { nodeId: 'm1', displayName: 'Mac', reachable: true, updatedAt: at, providers: [], systemMetrics: { cpuPercent: 20, gpuPercent: 0, memoryUsedBytes: 4 * 1024 ** 3, memoryTotalBytes: 16 * 1024 ** 3, diskPercent: 75, sampledAt: at, observation: { status: 'partial', source: 'local', sampledAt: at } } }
function reader(key: string): MachineReader {
  return {
    scopeKey: key,
    nodeId: 'm1',
    usage: vi.fn().mockResolvedValue(sample),
    sessions: vi.fn().mockResolvedValue({ nodeId: 'm1', inventoryStale: false, staleProviders: [], observation: { status: 'partial', source: 'scan', reason: 'machine_session_limit_reached' }, sessions: [{ nodeId: 'm1', sessionId: 's1', title: 'Work', agentType: 'codex', status: 'idle', updatedAt: at }] }),
    projects: vi.fn().mockResolvedValue({
      nodeId: 'm1',
      observation: { status: 'available', source: 'session_workspaces', sampledAt: at },
      projects: [{ path: '/work/pharos', name: 'pharos', remoteKey: 'github.com/pai/pharos', kind: 'git', sessionCount: 2, agentTypes: ['codex'] }],
    }),
  }
}
afterEach(cleanup)
describe('MachineDetails', () => {
  it('shows measured metrics and partial inventory, routing a session to its owner', async () => {
    const select = vi.fn(); render(<MachineDetails reader={reader('one')} displayName="Mac" onSelectSession={select} />)
    expect(await screen.findByText('20%')).toBeTruthy(); expect(screen.getByText('0%')).toBeTruthy(); expect(screen.getByRole('meter', { name: 'CPU' })).toBeTruthy(); expect(screen.getByRole('meter', { name: 'GPU' })).toBeTruthy(); expect(screen.getByText(/Partial/)).toBeTruthy()
    await userEvent.click(screen.getAllByRole('radio', { name: 'Table' })[0]!); expect(await screen.findByText('4 GiB / 16 GiB')).toBeTruthy()
    await userEvent.click(screen.getByRole('tab', { name: 'Sessions' })); expect(await screen.findByText('Partial')).toBeTruthy(); fireEvent.click(screen.getByRole('button', { name: 'Work' })); expect(select).toHaveBeenCalledWith('m1', 's1')
  })
  it('does not display a prior identity response after the scope changes', async () => {
    let resolve!: (v: MachineUsage) => void
    const first = reader('first'); first.usage = vi.fn(() => new Promise<MachineUsage>(r => { resolve = r }))
    const second = reader('second'); second.usage = vi.fn().mockRejectedValue(new MachineReadError('forbidden', 'denied'))
    const view = render(<MachineDetails reader={first} displayName="First" onSelectSession={vi.fn()} />)
    view.rerender(<MachineDetails reader={second} displayName="Second" onSelectSession={vi.fn()} />)
    expect(await screen.findByText('Access denied')).toBeTruthy(); resolve(sample)
    await waitFor(() => expect(screen.queryByText('20%')).toBeNull()); expect(screen.queryByText('First')).toBeNull()
  })
  it('does not turn an unavailable inventory into an empty result', async () => {
    const r = reader('unavailable'); r.sessions = vi.fn().mockResolvedValue({ nodeId: 'm1', inventoryStale: false, staleProviders: [], observation: { status: 'unavailable', source: 'node' }, sessions: [] })
    render(<MachineDetails reader={r} displayName="Mac" onSelectSession={vi.fn()} />)
    await userEvent.click(screen.getByRole('tab', { name: 'Sessions' })); expect(await screen.findByText('Unavailable')).toBeTruthy(); expect(screen.queryByText('None')).toBeNull()
  })
  it('does not present an empty partial scan as a complete inventory', async () => {
    const r = reader('partial'); r.sessions = vi.fn().mockResolvedValue({ nodeId: 'm1', inventoryStale: true, staleProviders: ['codex'], sessions: [] })
    render(<MachineDetails reader={r} displayName="Mac" onSelectSession={vi.fn()} />)
    await userEvent.click(screen.getByRole('tab', { name: 'Sessions' })); expect(await screen.findByText('Stale')).toBeTruthy(); expect(screen.queryByText('None')).toBeNull()
  })
  it('loads a stable next page and restarts when the snapshot changes', async () => {
    const r = reader('pages')
    const session = { nodeId: 'm1', sessionId: 's1', title: 'First', agentType: 'codex', status: 'idle', updatedAt: at }
    r.sessions = vi.fn().mockResolvedValueOnce({ nodeId: 'm1', inventoryStale: false, staleProviders: [], sourceComplete: false, snapshotId: 'snap', asOf: at, nextCursor: 'next', sessions: [session] }).mockResolvedValueOnce({ nodeId: 'm1', inventoryStale: false, staleProviders: [], sourceComplete: false, snapshotId: 'snap', asOf: at, nextCursor: 'last', sessions: [{ ...session, sessionId: 's2', title: 'Second' }] }).mockRejectedValueOnce(new MachineReadError('snapshot-expired', 'changed')).mockResolvedValueOnce({ nodeId: 'm1', inventoryStale: false, staleProviders: [], sourceComplete: false, snapshotId: 'new', asOf: at, nextCursor: null, sessions: [] })
    render(<MachineDetails reader={r} displayName="Mac" onSelectSession={vi.fn()} />)
    await userEvent.click(screen.getByRole('tab', { name: 'Sessions' }))
    expect(await screen.findByText('First')).toBeTruthy()
    await userEvent.click(screen.getByRole('button', { name: 'Load more' }))
    expect(await screen.findByText('Second')).toBeTruthy()
    await userEvent.click(screen.getByRole('button', { name: 'Load more' }))
    expect(await screen.findByText('Expired')).toBeTruthy()
    await userEvent.click(screen.getByRole('button', { name: 'Refresh' }))
    await waitFor(() => expect(screen.getByLabelText('Archive').parentElement?.textContent).toContain('Partial'))
    expect(screen.queryByText('None')).toBeNull()
  })
})

it('changes the archive filter without allowing an empty selection', async () => {
  const r = reader('filter'); render(<MachineDetails reader={r} displayName="Mac" onSelectSession={vi.fn()} />)
  await userEvent.click(screen.getByRole('tab', { name: 'Sessions' }))
  expect(await screen.findByText('Work')).toBeTruthy()
  await userEvent.click(screen.getByRole('radio', { name: 'Archived' }))
  await waitFor(() => expect(r.sessions).toHaveBeenLastCalledWith(expect.any(AbortSignal), { archived: 'only', limit: 100 }))
  await userEvent.click(screen.getByRole('radio', { name: 'Archived' }))
  expect(screen.getByRole('radio', { name: 'Archived' }).getAttribute('aria-checked')).toBe('true')
})

it('lists discovered projects on the Projects tab', async () => {
  render(<MachineDetails reader={reader('projects')} displayName="Mac" onSelectSession={vi.fn()} />)
  await userEvent.click(screen.getByRole('tab', { name: 'Projects' }))
  expect(await screen.findByText('pharos')).toBeTruthy()
  expect(screen.getByText('github.com/pai/pharos')).toBeTruthy()
  expect(screen.getByText('2')).toBeTruthy()
})

it('draws provider quota windows as meters', async () => {
  const r = reader('quota')
  r.usage = vi.fn().mockResolvedValue({
    ...sample,
    providers: [{
      id: 'codex',
      name: 'Codex',
      provider: 'codex',
      plan: 'Plus',
      balance: '$12',
      installed: true,
      status: 'ok',
      windows: [{ label: '5h', usedPercent: 40, display: '40%' }, { label: 'Weekly', unlimited: true }],
    }, {
      id: 'stub',
      name: 'Stub',
      provider: 'stub',
      installed: true,
      status: 'stale',
      windows: [],
    }],
  })
  render(<MachineDetails reader={r} displayName="Mac" onSelectSession={vi.fn()} />)
  expect(await screen.findByText('Plus · $12')).toBeTruthy()
  expect(screen.getByRole('meter', { name: '5h' }).getAttribute('aria-valuenow')).toBe('40')
  expect(screen.getByText('∞')).toBeTruthy()
  expect(screen.queryByText('Stub')).toBeNull()
  await userEvent.click(screen.getAllByRole('radio', { name: 'Table' })[0]!)
  expect(await screen.findByText('Name')).toBeTruthy()
})
