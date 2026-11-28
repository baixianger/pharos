// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { createInvitationClient } from '@/data/invitations'
import { Invitations } from './invitations'
afterEach(cleanup)
describe('invitation creation', () => {
  it('shows a returned link only after a successful response', async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValueOnce(new Response(JSON.stringify({ invitations: [] }))).mockResolvedValueOnce(new Response(JSON.stringify({ invitation: { id: 'i', email: 'a@example.test', role: 'member', status: 'pending', expiresAt: '2026-12-01T00:00:00Z' }, acceptLink: '/invite#token=abc' }))).mockResolvedValue(new Response(JSON.stringify({ invitations: [] })))
    render(<Invitations tenantId="t" uncertain={false} onUncertain={() => {}} onSettled={() => {}} client={createInvitationClient(fetcher)} />)
    fireEvent.change(screen.getByLabelText('Email'), { target: { value: 'a@example.test' } })
    fireEvent.click(screen.getByRole('button', { name: 'Create invitation' }))
    expect(await screen.findByText('/invite#token=abc')).toBeTruthy()
  })
  it('blocks repeated creation after an unknown outcome', async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValueOnce(new Response(JSON.stringify({ invitations: [] }))).mockRejectedValue(new TypeError('offline'))
    render(<Invitations tenantId="t" uncertain={false} onUncertain={() => {}} onSettled={() => {}} client={createInvitationClient(fetcher)} />)
    expect((await screen.findByText('No invitations.')).closest('[data-slot="empty"]')).toBeTruthy()
    fireEvent.change(screen.getByLabelText('Email'), { target: { value: 'a@example.test' } })
    fireEvent.click(screen.getByRole('button', { name: 'Create invitation' }))
    await waitFor(() => expect(screen.getByText(/may have succeeded/)).toBeTruthy())
    expect(fetcher).toHaveBeenCalledTimes(2)
  })
})
it('does not display a late list from a previous tenant', async () => {
  let resolveFirst!: (response: Response) => void
  const fetcher = vi.fn<typeof fetch>().mockImplementation((url) => String(url).includes('/first/') ? new Promise(resolve => { resolveFirst = resolve }) : Promise.resolve(new Response(JSON.stringify({ invitations: [] }))))
  const client = createInvitationClient(fetcher)
  const { rerender } = render(<Invitations key="first" tenantId="first" uncertain={false} onUncertain={() => {}} onSettled={() => {}} client={client} />)
  rerender(<Invitations key="second" tenantId="second" uncertain={false} onUncertain={() => {}} onSettled={() => {}} client={client} />)
  await screen.findByText('No invitations.')
  resolveFirst(new Response(JSON.stringify({ invitations: [{ id: 'i', email: 'old@example.test', role: 'member', status: 'pending', expiresAt: '2026-12-01T00:00:00Z' }] })))
  await waitFor(() => expect(screen.queryByText(/old@example.test/)).toBeNull())
})
it('requires sign in to resume acceptance in progress and clears the password', async () => {
  const fetcher = vi.fn<typeof fetch>().mockResolvedValue(new Response(JSON.stringify({ error: { code: 'invitationAcceptanceInProgress' } }), { status: 409 }))
  const { AcceptInvitationPage } = await import('./invitations')
  render(<AcceptInvitationPage token="token" signedIn={false} uncertain={false} onUncertain={() => {}} onAccepted={() => {}} onSignIn={() => {}} client={createInvitationClient(fetcher)} />)
  fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'A' } })
  fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'password' } })
  fireEvent.click(screen.getByRole('button', { name: 'Accept invitation' }))
  expect(await screen.findByText(/Sign in with the invited email/)).toBeTruthy()
  expect((screen.getByLabelText('Password') as HTMLInputElement).value).toBe('')
  expect((screen.getByRole('button', { name: 'Accept invitation' }) as HTMLButtonElement).disabled).toBe(true)
  expect((screen.getByRole('button', { name: 'Sign in to an existing account' }) as HTMLButtonElement).disabled).toBe(false)
})

it('does not show an empty invitation state while loading or after a list failure', async () => {
  const fetcher = vi.fn<typeof fetch>().mockRejectedValue(new TypeError('offline'))
  render(<Invitations tenantId="t" uncertain={false} onUncertain={() => {}} onSettled={() => {}} client={createInvitationClient(fetcher)} />)
  expect(screen.queryByText('No invitations.')).toBeNull()
  await waitFor(() => expect(fetcher).toHaveBeenCalled())
  expect(screen.queryByText('No invitations.')).toBeNull()
})
