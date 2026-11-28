// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import { AgentStatusLabel } from './agent-status-label'
import type { OwnerConnection } from '@/data/machine-read'

afterEach(cleanup)

const connection: OwnerConnection = {
  source: 'node-owner',
  endpoint: 'http://127.0.0.1:18790',
  principalId: 'p',
  hostId: 'h',
  authorizationRevision: '1',
  bearerToken: 'tok',
}

describe('AgentStatusLabel', () => {
  it('renders static ADR labels including waiting_human and offline', () => {
    render(<AgentStatusLabel mode="static" displayState="waiting_human" />)
    expect(screen.getByRole('status').textContent).toBe('Agent status: waiting_human')
    expect(screen.getByRole('status').getAttribute('data-agent-status')).toBe('waiting_human')
    cleanup()
    render(<AgentStatusLabel mode="static" displayState="needs_human" />)
    expect(screen.getByRole('status').textContent).toBe('Agent status: waiting_human')
    cleanup()
    render(<AgentStatusLabel mode="static" displayState="stopped" />)
    expect(screen.getByRole('status').textContent).toBe('Agent status: offline')
  })

  it('loads Owner displayState into the label', async () => {
    const fetchMock = vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response(JSON.stringify({
      accepted: true,
      sessionId: 's1',
      state: 'working',
      displayState: 'working',
      observedAtMs: 1,
    }), { status: 200, headers: { 'Content-Type': 'application/json' } }))
    render(<AgentStatusLabel mode="owner" connection={connection} sessionId="s1" pollMs={60_000} />)
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('Agent status: working'))
    expect(fetchMock).toHaveBeenCalled()
    fetchMock.mockRestore()
  })

  it('loads hosted hub displayState into the label', async () => {
    const fetchMock = vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response(JSON.stringify({
      tenant: 't',
      nodeId: 'n',
      sessionId: 's',
      state: 'idle',
      displayState: 'idle',
      observedAtMs: 2,
    }), { status: 200, headers: { 'Content-Type': 'application/json' } }))
    render(<AgentStatusLabel mode="hosted" tenant="t" nodeId="n" sessionId="s" pollMs={60_000} />)
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('Agent status: idle'))
    expect(String(fetchMock.mock.calls[0][0])).toContain('/tenants/t/nodes/n/sessions/s/status')
    fetchMock.mockRestore()
  })

  it('falls back to unknown when Owner status is unavailable', async () => {
    const fetchMock = vi.spyOn(globalThis, 'fetch').mockRejectedValue(new TypeError('offline'))
    render(<AgentStatusLabel mode="owner" connection={connection} sessionId="s1" pollMs={60_000} />)
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('Agent status: unknown'))
    fetchMock.mockRestore()
  })
})
