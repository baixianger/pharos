// @vitest-environment jsdom
import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { ChannelMemberDetail } from './channel-member-detail'
import type { ChannelMember, ExecutionTarget } from '@/data/hosted-collaboration'

afterEach(() => { cleanup() })

describe('ChannelMemberDetail', () => {
  it('switches between a person and an unbound agent without changing hook order or retaining the old identity', () => {
    const human: ChannelMember = { kind: 'user', actorId: 'alice', ownerPrincipalId: 'alice', sessionRef: null, role: 'owner' }
    const agent: ChannelMember = { kind: 'agent', actorId: 'bot', ownerPrincipalId: 'alice', sessionRef: null, role: 'member' }
    const view = render(<ChannelMemberDetail tenant="t" member={human} onBack={() => {}} />)
    view.rerender(<ChannelMemberDetail tenant="t" member={agent} onBack={() => {}} />)
    expect(screen.getByText('Agent · bot')).toBeTruthy()
    expect(screen.queryByText('User · alice')).toBeNull()
    view.rerender(<ChannelMemberDetail tenant="t" member={human} onBack={() => {}} />)
    expect(screen.getByText('User · alice')).toBeTruthy()
    expect(screen.queryByText('Agent · bot')).toBeNull()
  })
  it('shows a human profile with role', async () => {
    const onBack = vi.fn()
    const member: ChannelMember = { kind: 'user', actorId: 'alice', ownerPrincipalId: 'alice', sessionRef: null, role: 'owner' }
    render(<ChannelMemberDetail tenant="t" member={member} onBack={onBack} />)
    expect(screen.getByRole('region', { name: 'Member details' })).toBeTruthy()
    expect(screen.getByText('User · alice')).toBeTruthy()
    expect(screen.getByText('Role · owner')).toBeTruthy()
    await userEvent.click(screen.getByRole('button', { name: 'Back' }))
    expect(onBack).toHaveBeenCalled()
  })

  it('shows agent session details with placeholders when metadata is missing', () => {
    const member: ChannelMember = { kind: 'agent', actorId: 'bot', ownerPrincipalId: 'alice', sessionRef: 's1', role: 'member' }
    const targets: ExecutionTarget[] = [
      { nodeId: 'n1', grantId: 'g1', sessionRef: 's1', projectRef: null, revision: 2, expiresAt: 9 },
    ]
    render(<ChannelMemberDetail tenant="t" member={member} targets={targets} onBack={() => {}} />)
    expect(screen.getByRole('region', { name: 'Session details' })).toBeTruthy()
    expect(screen.getByText('Session ref · s1')).toBeTruthy()
    expect(screen.getByText('Node · n1')).toBeTruthy()
    expect(screen.getByRole('meter', { name: 'Context window usage' })).toBeTruthy()
    expect(screen.getByRole('meter').getAttribute('data-context-percent')).toBe('unknown')
    expect(screen.getByRole('button', { name: 'Open session transcript' })).toBeTruthy()
  })
})
