// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { ProjectWarRoom } from './project-war-room'

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

const digest = 'a'.repeat(64)

function mockProjectFetch() {
  vi.spyOn(globalThis, 'fetch').mockImplementation(async input => {
    const path = typeof input === 'string' ? input : input instanceof Request ? input.url : String(input)
    if (path.endsWith('/nodes')) {
      return new Response(JSON.stringify({ nodes: [{ nodeId: 'm1', displayName: 'Work Mac', ownerPrincipalId: 'u1', presence: 'recent', lastSeenAt: 1 }] }))
    }
    if (path.endsWith('/sessions') && !path.includes('/api/v1/machines/')) {
      return new Response(JSON.stringify({ sessions: [{ sessionRef: 'shared-1', nodeId: 'm1', name: 'Shared Alpha', providerType: 'codex', projectRef: 'p1', ownerPrincipalId: 'u1', channelIds: ['c-main'], presence: 'recent', lastSeenAt: 1 }] }))
    }
    if (path.includes('/api/v1/machines/m1/sessions')) {
      return new Response(JSON.stringify({ machineId: 'm1', inventoryStale: false, staleProviders: [], snapshotId: 'snap', asOf: '2026-11-29T00:00:00Z', nextCursor: null, sourceComplete: true, sessions: [{ sessionId: 'local-1', machineId: 'm1', title: 'Local Alpha', workspacePath: '/alpha', agentType: 'codex', status: 'idle', updatedAt: '2026-11-29T00:00:00Z' }] }))
    }
    if (path.includes('/api/v1/hosts/m1/worktrees')) {
      return new Response(JSON.stringify([
        { path: '/alpha', branch: 'main', commit: 'abcdef1234567890', linked: true, repositoryRoot: '/repo/alpha' },
        { path: '/alpha-wt', branch: 'feat', commit: '1234567890abcdef', baseCommit: 'abcdef1234567890', linked: true, repositoryRoot: '/repo/alpha' },
      ]))
    }
    if (path.endsWith('/channels/c-main/tasks')) {
      return new Response(JSON.stringify({
        tasks: [{
          threadId: 'thread-1',
          objective: 'Ship war room',
          state: 'awaiting_review',
          revision: 1,
          result: 'done',
          resultDigest: digest,
          reviewPolicy: 'required',
        }],
      }))
    }
    if (path.includes('/human-board/native') && path.includes('channelId=c-main')) {
      return new Response(JSON.stringify({
        partial: true,
        items: [{
          channelId: 'c-main',
          nodeId: 'm1',
          sessionRef: 'shared-1',
          grantId: 'g1',
          grantRevision: 1,
          kind: 'approval',
          interactionId: 'native-1',
          revision: 1,
          fingerprint: 'fp',
          observedAt: 1,
          quality: 'recent',
        }],
      }))
    }
    if (path.endsWith('/channels/c-main/human-requests')) {
      return new Response(JSON.stringify({
        requests: [{
          id: 'req-1',
          channelId: 'c-main',
          threadId: 'thread-2',
          kind: 'clarification',
          question: 'Which branch?',
          options: [],
          eligible: 'members',
          expiresAt: null,
          revision: 1,
          state: 'pending',
          delivery: null,
          sourceKind: 'thread',
          sourceId: 's1',
          sourceRevision: '1',
          sourceHash: 'h1',
        }],
      }))
    }
    return new Response('{}', { status: 404 })
  })
}

function mount() {
  const openThread = vi.fn()
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <ProjectWarRoom
        scope={{ principalId: 'u1', tenantId: 't1' }}
        project={{ projectId: 'p1', name: 'Alpha', locations: [{ hostId: 'm1', path: '/alpha' }] }}
        allProjects={[{ projectId: 'p1', name: 'Alpha', locations: [{ hostId: 'm1', path: '/alpha' }] }]}
        tenantId="t1"
        principalId="u1"
        revision={1}
        owner={{ source: 'node-owner', endpoint: 'https://owner.example.test', principalId: 'u1', hostId: 'm1', authorizationRevision: '1', bearerToken: 'secret' }}
        ownerScope="scope"
        onOpenThread={openThread}
      />
    </QueryClientProvider>,
  )
  return openThread
}

it('overview shows approvals and channel aggregates', async () => {
  mockProjectFetch()
  const openThread = mount()

  expect(await screen.findByText('Ship war room')).toBeTruthy()
  expect(screen.getByText('native-1')).toBeTruthy()
  expect(screen.getByText('Which branch?')).toBeTruthy()
  expect(screen.getByText('c-main')).toBeTruthy()
  expect(screen.queryByText('Backend gap')).toBeNull()
  expect(screen.queryByText(/Hosts that carry/)).toBeNull()
  fireEvent.click(screen.getAllByRole('button', { name: 'Open' })[0])
  expect(openThread).toHaveBeenCalledWith('c-main', 'thread-1')
})

it('sessions shows hosted and local sessions with agent icons', async () => {
  mockProjectFetch()
  mount()

  fireEvent.click(screen.getByRole('tab', { name: 'Sessions' }))
  expect(await screen.findByText('Shared Alpha')).toBeTruthy()
  expect(await screen.findByText('Local Alpha')).toBeTruthy()
  expect(document.querySelectorAll('img[src*="/provider-icons/codex-color.svg"]').length).toBeGreaterThanOrEqual(2)
})

it('git lists worktrees on machine lanes and settings attaches candidates', async () => {
  mockProjectFetch()
  mount()

  fireEvent.click(screen.getByRole('tab', { name: 'Git' }))
  expect(await screen.findByText('Attached')).toBeTruthy()
  expect(await screen.findByText('Candidate')).toBeTruthy()
  expect(await screen.findByText('base abcdef12')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Attach' }))
  expect(await screen.findByRole('dialog', { name: 'Add Source' })).toBeTruthy()
  expect((screen.getByLabelText('Machine ID') as HTMLInputElement).value).toBe('m1')
  expect((screen.getByLabelText('Path') as HTMLInputElement).value).toBe('/alpha-wt')
})
