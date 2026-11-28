import { describe, expect, it, vi } from 'vitest'
import {
  formatAgentStatusLabel,
  getHostedAgentStatus,
  getOwnerAgentStatus,
  parseAgentStatusSnapshot,
  toAgentDisplayState,
  AgentStatusError,
} from './agent-status'

const ok = (value: unknown) => new Response(JSON.stringify(value), { status: 200, headers: { 'Content-Type': 'application/json' } })

describe('agent status labels', () => {
  it('maps Magpie inventory vocabulary onto ADR display states', () => {
    expect(toAgentDisplayState('idle')).toBe('idle')
    expect(toAgentDisplayState('working')).toBe('working')
    expect(toAgentDisplayState('needs_human')).toBe('waiting_human')
    expect(toAgentDisplayState('stopped')).toBe('offline')
    expect(toAgentDisplayState('waiting_human')).toBe('waiting_human')
    expect(toAgentDisplayState('offline')).toBe('offline')
    expect(toAgentDisplayState('unknown')).toBe('unknown')
    expect(toAgentDisplayState('bogus')).toBe('unknown')
    expect(formatAgentStatusLabel('waiting_human')).toBe('waiting_human')
  })

  it('parses Owner status snapshots and rejects invalid displayState', () => {
    expect(parseAgentStatusSnapshot({
      accepted: true,
      sessionId: 's1',
      state: 'working',
      displayState: 'unknown',
      observedAtMs: 1,
    })).toEqual({
      displayState: 'unknown',
      state: 'working',
      observedAtMs: 1,
      sessionId: 's1',
      contextUsedTokens: null,
      contextWindowTokens: null,
      contextPercent: null,
    })
    expect(parseAgentStatusSnapshot({
      displayState: 'idle',
      state: 'idle',
      observedAtMs: 2,
      sessionId: 's2',
      contextUsedTokens: 40_000,
      contextWindowTokens: 200_000,
      contextPercent: 20,
    }).contextPercent).toBe(20)
    expect(() => parseAgentStatusSnapshot({ displayState: 'busy' })).toThrow(AgentStatusError)
  })

  it('reads Owner GET /sessions/status with bearer auth', async () => {
    const fetcher = vi.fn().mockResolvedValue(ok({
      accepted: true,
      sessionId: 'sess',
      state: 'idle',
      displayState: 'idle',
      observedAtMs: 42,
    }))
    const snap = await getOwnerAgentStatus(
      { endpoint: 'http://127.0.0.1:18790', bearerToken: 'tok' },
      'sess',
      undefined,
      fetcher,
    )
    expect(snap.displayState).toBe('idle')
    expect(fetcher.mock.calls[0][0]).toBe('http://127.0.0.1:18790/api/v1/sessions/status?session_id=sess')
    expect(fetcher.mock.calls[0][1].headers.Authorization).toBe('Bearer tok')
    expect(fetcher.mock.calls[0][1].credentials).toBe('omit')
  })

  it('reads hosted hub status with cookie credentials', async () => {
    const fetcher = vi.fn().mockResolvedValue(ok({
      tenant: 't',
      nodeId: 'n',
      sessionId: 's',
      state: 'waiting_human',
      displayState: 'waiting_human',
      observedAtMs: 9,
    }))
    const snap = await getHostedAgentStatus('t', 'n', 's', undefined, fetcher)
    expect(snap).toEqual({
      displayState: 'waiting_human',
      state: 'waiting_human',
      observedAtMs: 9,
      sessionId: 's',
      contextUsedTokens: null,
      contextWindowTokens: null,
      contextPercent: null,
    })
    expect(fetcher.mock.calls[0][0]).toBe('/api/v1/tenants/t/nodes/n/sessions/s/status')
    expect(fetcher.mock.calls[0][1].credentials).toBe('include')
  })

  it('surfaces offline when the Owner fetch fails', async () => {
    const fetcher = vi.fn().mockRejectedValue(new TypeError('network'))
    await expect(getOwnerAgentStatus({ endpoint: 'http://127.0.0.1:9', bearerToken: 't' }, 's', undefined, fetcher))
      .rejects.toMatchObject({ kind: 'offline' })
  })
})
