// @vitest-environment jsdom
import type { ReactNode } from 'react'
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, it, vi } from 'vitest'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MachinePane } from './machine-pane'

afterEach(() => { cleanup(); vi.restoreAllMocks() })

const node = {
  nodeId: 'n1',
  displayName: 'Desk',
  ownerPrincipalId: 'u1',
  presence: 'recent' as const,
  lastSeenAt: 1,
}

function mount(ui: ReactNode) {
  return render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>{ui}</QueryClientProvider>)
}

it('shows None when no machine is selected', () => {
  mount(<MachinePane node={null} principalId="u1" />)
  expect(screen.getByText('None')).toBeTruthy()
})

it('loads mirrored usage for an owned machine', async () => {
  const fetcher = vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path = String(input)
    if (path.endsWith('/usage')) {
      return Response.json({
        machineId: 'n1',
        displayName: 'Desk',
        reachable: true,
        updatedAt: '2026-11-29T00:00:00Z',
        providers: [],
        systemMetrics: {
          cpuPercent: 12,
          memoryPercent: 40,
          diskPercent: 55,
          sampledAt: '2026-11-29T00:00:00Z',
          observation: { status: 'partial', source: 'server_mirror', sampledAt: '2026-11-29T00:00:00Z' },
        },
      })
    }
    if (path.includes('/inventory?')) {
      const query = new URL(path, 'https://server.test').searchParams
      const archived = query.get('archived') === 'only'
      const last = query.has('cursor')
      return Response.json({
        machineId: 'n1',
        inventoryStale: false,
        staleProviders: [],
        snapshotId: 'snapshot',
        asOf: '2026-11-29T00:00:00Z',
        nextCursor: last || archived ? null : 'snapshot.1',
        sourceComplete: true,
        sessions: [{
          sessionId: archived ? 'archived' : last ? 's2' : 's1',
          machineId: 'n1',
          title: archived ? 'Archived work' : last ? 'Older work' : 'Work',
          archived,
          agentType: 'codex',
          status: 'idle',
          updatedAt: '2026-11-29T00:00:00Z',
          workspacePath: '/work',
        }],
      })
    }
    if (path.endsWith('/discovered-projects') || path.endsWith('/nodes')) {
      return Response.json(path.endsWith('/nodes')
        ? { nodes: [node] }
        : {
          machineId: 'n1',
          observation: { status: 'available', source: 'session_workspaces', sampledAt: '2026-11-29T00:00:00Z' },
          projects: [{
            path: '/work/pharos',
            name: 'pharos',
            remoteKey: 'github.com/pai/pharos',
            kind: 'git',
            sessionCount: 1,
            agentTypes: ['codex'],
          }],
        })
    }
    return new Response('{}', { status: 404 })
  })
  mount(<MachinePane node={node} principalId="u1" tenantId="t1" projects={[]} />)
  expect(screen.queryByText('n1')).toBeNull()
  expect(await screen.findByRole('heading', { name: 'Desk' })).toBeTruthy()
  expect(await screen.findByRole('meter', { name: 'CPU' })).toBeTruthy()
  expect(await screen.findByRole('tab', { name: 'Usage' })).toBeTruthy()
  fireEventClickSessions()
  await waitFor(() => expect(screen.getByRole('button', { name: 'Open' })).toBeTruthy())
  expect(screen.queryByText('Older work')).toBeNull()
  expect(fetcher.mock.calls.filter(([input]) => String(input).includes('/inventory'))).toHaveLength(1)
  expect(fetcher.mock.calls.some(([input]) => String(input).endsWith('/inventory?archived=include&limit=100'))).toBe(true)
  await userEvent.click(screen.getByRole('button', { name: 'Load more' }))
  expect(await screen.findByText('Older work')).toBeTruthy()
  expect(fetcher.mock.calls.some(([input]) => String(input).endsWith('/inventory?archived=include&limit=100&cursor=snapshot.1'))).toBe(true)
  await userEvent.click(screen.getByRole('button', { name: 'Status options' }))
  await userEvent.click(screen.getByRole('checkbox', { name: 'Archived' }))
  expect(await screen.findByText('Archived work')).toBeTruthy()
  expect(screen.queryByText('Older work')).toBeNull()
  expect(screen.queryByText('Work')).toBeNull()
  expect(fetcher.mock.calls.some(([input]) => String(input).endsWith('/inventory?archived=only&limit=100'))).toBe(true)
  expect(screen.queryByText('Showing 1 of 1')).toBeNull()
  screen.getByRole('tab', { name: 'Projects' }).click()
  expect(await screen.findByText('pharos')).toBeTruthy()
  expect(await screen.findByRole('button', { name: 'Add' })).toBeTruthy()
})

function fireEventClickSessions() {
  screen.getByRole('tab', { name: 'Sessions' }).click()
}

it('marks foreign machines Unavailable without mounting details', () => {
  mount(<MachinePane node={node} principalId="other" tenantId="t1" />)
  expect(screen.getByText(/Unavailable/)).toBeTruthy()
  expect(screen.queryByRole('tab', { name: 'Usage' })).toBeNull()
  expect(screen.queryByText('n1')).toBeNull()
})
