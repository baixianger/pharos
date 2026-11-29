/** Fixed Hosted API responses for Vite DEV. Not a real Server. */

export type HostedFixtureId = 'empty' | 'populated'

export const HOSTED_FIXTURE_OPTIONS = [
  { id: 'empty' as const, label: 'Empty (just signed in)' },
  { id: 'populated' as const, label: 'Populated workspace' },
]

const principal = 'user-ada'
const tenant = 'tenant-personal'
const org = 'org-personal'
const channelId = 'ch-engineering'
const threadId = 'th-context-meter'
const nodeId = 'node-macbook'
const sessionRef = 'sess-codex-1'
const agentId = 'agent-codex'

const user = { kind: 'user' as const, actorId: principal, ownerPrincipalId: principal, sessionRef: null }
const agent = { kind: 'agent' as const, actorId: agentId, ownerPrincipalId: principal, sessionRef }

const statusWorking = {
  displayState: 'working',
  state: 'working',
  observedAtMs: Date.now(),
  sessionId: sessionRef,
  contextUsedTokens: 92_000,
  contextWindowTokens: 200_000,
  contextPercent: 46,
}

const statusIdle = {
  displayState: 'idle',
  state: 'idle',
  observedAtMs: Date.now(),
  sessionId: 'sess-claude-2',
  contextUsedTokens: 12_000,
  contextWindowTokens: 200_000,
  contextPercent: 6,
}

export type HostedFixtureResponse = { status: number; body: unknown }

function ok(body: unknown): HostedFixtureResponse {
  return { status: 200, body }
}

function identityRoutes(method: string, pathname: string): HostedFixtureResponse | null {
  if (pathname === '/auth/get-session' && method === 'GET') {
    return ok({ user: { id: principal, name: 'Ada Lovelace', email: 'ada@example.test' } })
  }
  if (pathname === '/auth/organization/list' && method === 'GET') {
    return ok([{ id: org, name: 'Personal', slug: 'personal' }])
  }
  if (pathname === '/auth/sign-in/email' && method === 'POST') return ok({})
  if (pathname === '/auth/sign-out' && method === 'POST') return ok({})
  if (pathname === '/api/v1/me' && method === 'GET') return ok({ id: principal })
  if (pathname === '/api/v1/tenants' && method === 'GET') {
    return ok({ tenants: [{ tenantId: tenant, orgId: org }] })
  }
  if (pathname === `/api/v1/tenants/${tenant}` && method === 'GET') {
    return ok({ tenantId: tenant, orgId: org })
  }
  return null
}

function emptyRoutes(method: string, pathname: string): HostedFixtureResponse | null {
  const identity = identityRoutes(method, pathname)
  if (identity) return identity
  if (pathname === `/api/v1/tenants/${tenant}/projects` && method === 'GET') return ok({ projects: [] })
  if (pathname === `/api/v1/tenants/${tenant}/channels` && method === 'GET') return ok({ channels: [] })
  if (pathname === `/api/v1/tenants/${tenant}/nodes` && method === 'GET') return ok({ nodes: [] })
  if (pathname === `/api/v1/tenants/${tenant}/sessions` && method === 'GET') return ok({ sessions: [] })
  if (method === 'GET' && (pathname.startsWith('/api/') || pathname.startsWith('/auth/'))) return ok({})
  return null
}

function populatedRoutes(method: string, pathname: string): HostedFixtureResponse | null {
  const identity = identityRoutes(method, pathname)
  if (identity) return identity
  if (pathname === `/api/v1/tenants/${tenant}/projects` && method === 'GET') {
    return ok({
      projects: [{ projectId: 'proj-alpha', name: 'Alpha', locations: [{ nodeId: nodeId, path: '/Users/ada/alpha' }] }],
    })
  }
  if (pathname === `/api/v1/tenants/${tenant}/channels` && method === 'GET') {
    return ok({ channels: [{ id: channelId, name: 'engineering' }] })
  }
  if (pathname === `/api/v1/tenants/${tenant}/channels/${channelId}/members` && method === 'GET') {
    return ok({ members: [{ ...user, role: 'owner' }, { ...agent, role: 'member' }] })
  }
  if (pathname === `/api/v1/tenants/${tenant}/channels/${channelId}/threads` && method === 'GET') {
    return ok({ threads: [{ id: threadId, channelId, title: 'Context meter review' }] })
  }
  if (pathname === `/api/v1/tenants/${tenant}/channels/${channelId}/tasks` && method === 'GET') {
    return ok({
      tasks: [{
        threadId,
        objective: 'Wire context rings into Sessions',
        state: 'working',
        revision: 2,
        result: null,
        resultDigest: null,
        reviewPolicy: 'required',
      }],
    })
  }
  if (pathname === `/api/v1/tenants/${tenant}/channels/${channelId}/execution-targets` && method === 'GET') {
    return ok({
      targets: [{
        nodeId,
        grantId: 'grant-1',
        sessionRef,
        projectRef: 'proj-alpha',
        revision: 1,
        expiresAt: Math.floor(Date.now() / 1000) + 3600,
      }],
    })
  }
  if (pathname.startsWith(`/api/v1/tenants/${tenant}/channels/${channelId}/messages`) && method === 'GET') {
    return ok({
      messages: [
        {
          id: 'msg-1',
          channelId,
          author: user,
          body: 'Can we show status dots and a context ring on the Sessions list?',
          replyToMessageId: null,
        },
        {
          id: 'msg-2',
          channelId,
          author: agent,
          body: 'Yes — HostedAgentStatusDot + SessionContextRing on each session row. Opening a member avatar opens a Sheet with ContextMeter.',
          replyToMessageId: null,
        },
        {
          id: 'msg-3',
          channelId,
          author: user,
          body: 'Also keep Thread as a temporary split with Close, not a third column.',
          replyToMessageId: null,
        },
        {
          id: 'msg-2r',
          channelId,
          author: agent,
          body: 'Ack — Thread panel only while a thread is open.',
          replyToMessageId: 'msg-2',
        },
      ],
      previousCursor: null,
    })
  }
  if (pathname === `/api/v1/tenants/${tenant}/threads/${threadId}/messages` && method === 'GET') {
    return ok({
      messages: [
        { id: 'tm-1', threadId, author: user, body: 'Please confirm the Close button returns to single chat.' },
        { id: 'tm-2', threadId, author: agent, body: 'Confirmed. Close clears threadId and restores the last Chat view.' },
      ],
    })
  }
  if (pathname === `/api/v1/tenants/${tenant}/threads/${threadId}/task` && method === 'GET') {
    return { status: 404, body: {} }
  }
  if (pathname === `/api/v1/tenants/${tenant}/nodes` && method === 'GET') {
    return ok({
      nodes: [{
        nodeId,
        displayName: 'Ada MacBook',
        ownerPrincipalId: principal,
        presence: 'recent',
        lastSeenAt: Math.floor(Date.now() / 1000),
      }],
    })
  }
  if (pathname === `/api/v1/tenants/${tenant}/sessions` && method === 'GET') {
    return ok({
      sessions: [
        {
          sessionRef,
          nodeId,
          name: 'Codex · context rings',
          providerType: 'codex',
          projectRef: 'proj-alpha',
          ownerPrincipalId: principal,
          channelIds: [channelId],
          presence: 'recent',
          lastSeenAt: Math.floor(Date.now() / 1000),
        },
        {
          sessionRef: 'sess-claude-2',
          nodeId,
          name: 'Claude · idle review',
          providerType: 'claude',
          projectRef: 'proj-alpha',
          ownerPrincipalId: principal,
          channelIds: [channelId],
          presence: 'recent',
          lastSeenAt: Math.floor(Date.now() / 1000),
        },
      ],
    })
  }
  if (pathname === `/api/v1/tenants/${tenant}/nodes/${nodeId}/sessions/${sessionRef}/status` && method === 'GET') {
    return ok(statusWorking)
  }
  if (pathname === `/api/v1/tenants/${tenant}/nodes/${nodeId}/sessions/sess-claude-2/status` && method === 'GET') {
    return ok(statusIdle)
  }
  if (pathname === `/api/v1/tenants/${tenant}/nodes/${nodeId}/usage` && method === 'GET') {
    return ok({
      machineId: nodeId,
      displayName: 'Ada MacBook',
      reachable: true,
      updatedAt: new Date().toISOString().replace(/\.\d{3}Z$/, 'Z'),
      providers: [{
        id: 'codex',
        name: 'Codex',
        provider: 'codex',
        installed: true,
        loggedIn: true,
        status: 'connected',
        plan: 'Plus',
        windows: [{ label: '5h', usedPercent: 42 }],
      }],
      systemMetrics: {
        cpuPercent: 18,
        gpuPercent: 0,
        memoryUsedBytes: 12 * 1024 ** 3,
        memoryTotalBytes: 32 * 1024 ** 3,
        diskPercent: 61,
        sampledAt: new Date().toISOString().replace(/\.\d{3}Z$/, 'Z'),
        observation: { status: 'partial', source: 'fixture', sampledAt: new Date().toISOString().replace(/\.\d{3}Z$/, 'Z') },
      },
      observation: { status: 'partial', source: 'fixture' },
    })
  }
  if (pathname === `/api/v1/tenants/${tenant}/nodes/${nodeId}/inventory` && method === 'GET') {
    return ok({
      machineId: nodeId,
      inventoryStale: false,
      staleProviders: [],
      sessions: [
        {
          sessionId: sessionRef,
          machineId: nodeId,
          title: 'Codex · context rings',
          agentType: 'codex',
          status: 'working',
          updatedAt: new Date().toISOString().replace(/\.\d{3}Z$/, 'Z'),
          workspacePath: '/Users/ada/pharos',
        },
        {
          sessionId: 'sess-claude-2',
          machineId: nodeId,
          title: 'Claude · idle review',
          agentType: 'claude',
          status: 'idle',
          updatedAt: new Date().toISOString().replace(/\.\d{3}Z$/, 'Z'),
          workspacePath: '/Users/ada/pharos',
        },
      ],
      observation: { status: 'partial', source: 'fixture' },
    })
  }
  if (method === 'GET' && (pathname.startsWith('/api/') || pathname.startsWith('/auth/'))) return ok({})
  return null
}

export function matchHostedFixture(
  fixture: HostedFixtureId,
  method: string,
  pathname: string,
): HostedFixtureResponse | null {
  const path = pathname.split('?')[0] ?? pathname
  return fixture === 'empty' ? emptyRoutes(method, path) : populatedRoutes(method, path)
}
