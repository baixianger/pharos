// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import { MachinePane } from './machine-pane'

afterEach(() => { cleanup(); vi.restoreAllMocks() })

const node = {
  nodeId: 'n1',
  displayName: 'Desk',
  ownerPrincipalId: 'u1',
  presence: 'recent' as const,
  lastSeenAt: 1,
}

it('shows None when no machine is selected', () => {
  render(<MachinePane node={null} principalId="u1" />)
  expect(screen.getByText('None')).toBeTruthy()
})

it('loads mirrored usage for an owned machine', async () => {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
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
    if (path.endsWith('/inventory')) {
      return Response.json({
        machineId: 'n1',
        inventoryStale: false,
        staleProviders: [],
        sessions: [{
          sessionId: 's1',
          machineId: 'n1',
          title: 'Work',
          agentType: 'codex',
          status: 'idle',
          updatedAt: '2026-11-29T00:00:00Z',
          workspacePath: '/work',
        }],
      })
    }
    return new Response('{}', { status: 404 })
  })
  render(<MachinePane node={node} principalId="u1" tenantId="t1" />)
  expect(screen.queryByText('n1')).toBeNull()
  expect(await screen.findByText('Host')).toBeTruthy()
  expect(await screen.findByRole('tab', { name: 'Usage' })).toBeTruthy()
  fireEventClickSessions()
  await waitFor(() => expect(screen.getByRole('button', { name: 'Work' })).toBeTruthy())
})

function fireEventClickSessions() {
  screen.getByRole('tab', { name: 'Sessions' }).click()
}

it('marks foreign machines Unavailable without mounting details', () => {
  render(<MachinePane node={node} principalId="other" tenantId="t1" />)
  expect(screen.getByText(/Unavailable/)).toBeTruthy()
  expect(screen.queryByRole('tab', { name: 'Usage' })).toBeNull()
  expect(screen.queryByText('n1')).toBeNull()
})
