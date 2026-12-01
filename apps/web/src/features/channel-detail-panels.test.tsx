// @vitest-environment jsdom
import { cleanup, render, screen, within } from '@testing-library/react'
import { afterEach, expect, it } from 'vitest'
import { ChannelKanbanPanel } from './channel-detail-panels'
import type { HostedTask } from '@/data/hosted-collaboration'

afterEach(cleanup)
it('separates review and active tasks from terminal outcomes, retaining unknown states', () => {
  const states = ['ready', 'uncertain', 'cancel_requested', 'blocked', 'awaiting_review', 'completed', 'failed', 'cancelled', 'future_state']
  const tasks: HostedTask[] = states.map(state => ({ threadId: state, objective: state, state, revision: 1, result: null, resultDigest: null, reviewPolicy: 'required' }))
  render(<ChannelKanbanPanel tasks={tasks} loading={false} error={false} onOpenThread={() => {}} />)
  const panel = screen.getByRole('region', { name: 'Tasks' })
  for (const state of ['ready', 'uncertain', 'cancel_requested', 'blocked', 'awaiting_review', 'future_state']) expect(within(panel).getByRole('button', { name: `${state} · ${state}` })).toBeTruthy()
  for (const state of ['completed', 'failed', 'cancelled']) expect(within(panel).queryByRole('button', { name: `${state} · ${state}` })).toBeNull()
})
