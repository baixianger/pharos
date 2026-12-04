// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { AgentStatusDot, HostedAgentStatusDot, resolveAgentNodeId } from './agent-status-dot'
import type { ChannelMember, ExecutionTarget } from '@/data/hosted-collaboration'

afterEach(() => { cleanup(); vi.restoreAllMocks() })

describe('resolveAgentNodeId', () => {
  it('maps agent sessionRef to execution-target nodeId', () => {
    const member: ChannelMember = { kind: 'agent', actorId: 'a', ownerPrincipalId: 'o', sessionRef: 's1', role: 'member' }
    const targets: ExecutionTarget[] = [
      { nodeId: 'n1', grantId: 'g', sessionRef: 's1', projectRef: null, revision: 1, expiresAt: 9 },
    ]
    expect(resolveAgentNodeId(member, targets)).toBe('n1')
    expect(resolveAgentNodeId({ ...member, sessionRef: null }, targets)).toBeNull()
    expect(resolveAgentNodeId(member, [])).toBeNull()
  })
})

describe('AgentStatusDot', () => {
  it('exposes compact status without the full sentence', () => {
    render(<AgentStatusDot state="working" />)
    const status = screen.getByRole('status')
    expect(status.getAttribute('data-agent-status')).toBe('working')
    expect(status.textContent).toBe('')
    expect(status.getAttribute('aria-label')).toBe('Agent status: working')
  })
})

describe('HostedAgentStatusDot', () => {
  it('polls hosted status and stays display-only', async () => {
    const fetcher = vi.spyOn(globalThis, 'fetch').mockResolvedValue(
      Response.json({ displayState: 'idle', state: 'idle', observedAtMs: 1, sessionId: 's' }),
    )
    render(<HostedAgentStatusDot tenant="t" nodeId="n" sessionId="s" pollMs={60_000} />)
    await waitFor(() => expect(screen.getByRole('status').getAttribute('data-agent-status')).toBe('idle'))
    expect(fetcher.mock.calls[0]?.[0]).toContain('/nodes/n/sessions/s/status')
  })
  it('clears the previous tenant status while the new scope is loading', async () => {
    vi.spyOn(globalThis, 'fetch').mockImplementation(async input => String(input).includes('/tenants/first/')
      ? Response.json({ displayState: 'working', state: 'working', observedAtMs: 1, sessionId: 's' })
      : new Promise<Response>(() => {}))
    const view = render(<HostedAgentStatusDot tenant="first" nodeId="n" sessionId="s" />)
    await waitFor(() => expect(screen.getByRole('status').getAttribute('data-agent-status')).toBe('working'))
    view.rerender(<HostedAgentStatusDot tenant="second" nodeId="n" sessionId="s" />)
    expect(screen.getByRole('status').getAttribute('data-agent-status')).toBe('unknown')
  })
})
