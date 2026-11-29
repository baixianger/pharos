// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
const mocks = vi.hoisted(() => ({ refresh: vi.fn(), signIn: vi.fn(), signUp: vi.fn(), signOut: vi.fn(), getTenant: vi.fn(), listProjects: vi.fn() }))
vi.mock('@/data/identity', () => ({ IdentityError: class IdentityError extends Error { kind: string; constructor(kind: string, message: string) { super(message); this.kind = kind } }, createIdentityClient: () => mocks }))
vi.mock('@/data/project-registry', () => ({ ProjectRegistryError: class ProjectRegistryError extends Error {}, createProjectRegistryClient: () => mocks }))
vi.mock('@/features/workspace', () => ({ WorkspaceView: () => <main>DEMO WORKSPACE</main> }))
import App, { router } from './App'
import { IdentityError } from '@/data/identity'
const identity = { principal: { id: 'user-a' }, tenants: [] }
const ok = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
const claim = { user_code: 'ABCD-1234', status: 'pending', client_id: 'pharos-cli', scope: '' }
beforeEach(() => {
  window.scrollTo = vi.fn()
  window.matchMedia = vi.fn().mockImplementation(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() }))
  Object.values(mocks).forEach(mock => mock.mockReset())
  mocks.refresh.mockResolvedValue(identity)
  vi.stubGlobal('fetch', vi.fn())
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })
function openDevice() { void router.navigate({ to: '/$section', params: { section: 'device' }, search: { user_code: 'ABCD-1234' } }); render(<App />) }
describe('device authorization', () => {
  it('accepts the CLI code manually and approves the claimed request', async () => {
    vi.mocked(fetch).mockResolvedValueOnce(ok(claim)).mockResolvedValueOnce(ok({ success: true }))
    void router.navigate({ to: '/$section', params: { section: 'device' }, search: {} }); render(<App />)
    fireEvent.change(await screen.findByLabelText('Code from your CLI'), { target: { value: 'abcd-1234' } })
    fireEvent.click(screen.getByRole('button', { name: 'Continue' }))
    fireEvent.click(await screen.findByRole('button', { name: 'Approve' }))
    expect(await screen.findByText('Approved.')).toBeTruthy()
    expect(vi.mocked(fetch).mock.calls[0][0]).toBe('/auth/device?user_code=ABCD-1234')
  })
  it.each(['approve', 'deny'] as const)('%s requires a claimed CLI request and sends one same-origin cookie request', async action => {
    vi.mocked(fetch).mockResolvedValueOnce(ok(claim)).mockResolvedValueOnce(ok({ success: true }))
    openDevice()
    expect(await screen.findByText('Sign Pharos CLI in as user-a')).toBeTruthy()
    expect(screen.getByText('Client: pharos-cli')).toBeTruthy()
    fireEvent.click(await screen.findByRole('button', { name: action === 'approve' ? 'Approve' : 'Deny' }))
    expect(await screen.findByText(action === 'approve' ? 'Approved.' : 'Denied.')).toBeTruthy()
    expect(vi.mocked(fetch).mock.calls[1][0]).toBe(`/auth/device/${action}`)
    expect(vi.mocked(fetch).mock.calls[1][1]).toMatchObject({ method: 'POST', credentials: 'include', body: JSON.stringify({ userCode: 'ABCD-1234' }) })
  })
  it.each([{ user_code: 'ABCD-1234', status: 'pending' }, { ...claim, client_id: 'other' }, { ...claim, status: 'approved' }])('does not enable approval for unclaimed, wrong-client, or processed response', async response => {
    vi.mocked(fetch).mockResolvedValueOnce(ok(response))
    openDevice()
    expect(await screen.findByText('Cannot approve this request')).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Approve' })).toBeNull()
  })
  it('handles authorization loss at decision without claiming success or allowing another approval', async () => {
    vi.mocked(fetch).mockResolvedValueOnce(ok(claim)).mockResolvedValueOnce(ok({ error: 'unauthorized' }, 401))
    openDevice()
    fireEvent.click(await screen.findByRole('button', { name: 'Approve' }))
    expect(await screen.findByText('Sign in to continue.')).toBeTruthy()
    expect(screen.queryByText('Approved.')).toBeNull()
    expect(screen.queryByRole('button', { name: 'Approve' })).toBeNull()
  })
  it('never claims while anonymous and returns to the same code after sign in', async () => {
    mocks.refresh.mockRejectedValue(new IdentityError('unauthorized', 'Authentication required'))
    mocks.signIn.mockResolvedValue(identity)
    vi.mocked(fetch).mockResolvedValue(ok(claim))
    openDevice()
    fireEvent.click(await screen.findByRole('link', { name: 'Sign in' }))
    expect(fetch).not.toHaveBeenCalled()
    fireEvent.change(await screen.findByLabelText('Email'), { target: { value: 'synthetic@example.test' } })
    fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'synthetic' } })
    fireEvent.click(screen.getByRole('button', { name: 'Sign in' }))
    expect(await screen.findByRole('button', { name: 'Approve' })).toBeTruthy()
    expect(vi.mocked(fetch).mock.calls[0][0]).toBe('/auth/device?user_code=ABCD-1234')
  })
  it.each([[400, 'expired_token', 'This code has expired. Start again in the CLI.'], [403, 'access_denied', 'This request cannot be approved by this account.'], [403, 'INVALID_ORIGIN', 'The request origin was rejected.'], [400, 'invalid_request', 'This code is invalid or has already been processed.']] as const)('shows error %s %s without enabling approval', async (status, code, message) => {
    vi.mocked(fetch).mockResolvedValueOnce(ok({ error: code }, status))
    openDevice()
    expect(await screen.findByText(message)).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Approve' })).toBeNull()
  })
})
describe('production profile', () => {
  it('defaults to sign in, suppresses signup and never renders Demo on direct workspaces', async () => {
    mocks.refresh.mockRejectedValue(new IdentityError('unauthorized', 'Authentication required'))
    void router.navigate({ to: '/', search: {} }); render(<App profile="production" />)
    expect(await screen.findByRole('button', { name: 'Sign in' })).toBeTruthy()
    expect(screen.queryByRole('navigation', { name: 'Workspaces' })).toBeNull()
    expect(screen.queryByRole('button', { name: 'Open workspaces' })).toBeNull()
    expect(screen.queryByRole('link', { name: 'Sign up' })).toBeNull()
    for (const section of ['home', 'sessions', 'channels', 'machines', 'signup']) {
      void router.navigate({ to: '/$section', params: { section }, search: {} })
      await waitFor(() => expect(router.state.location.pathname).toBe('/login'))
      expect(screen.queryByText('DEMO WORKSPACE')).toBeNull()
      expect(screen.queryByRole('link', { name: 'Sign up' })).toBeNull()
    }
    expect(mocks.signUp).not.toHaveBeenCalled()
  })
  it('shows unimplemented tenant workspaces instead of Demo for a signed-in account', async () => {
    void router.navigate({ to: '/$section', params: { section: 'sessions' }, search: {} }); render(<App profile="production" />)
    expect(await screen.findByText('Select an authorized machine to view its sessions.')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Sessions' }).hasAttribute('data-active')).toBe(true)
    fireEvent.click(screen.getByRole('button', { name: 'Channels' }))
    await waitFor(() => expect(router.state.location.pathname).toBe('/channels'))
    expect(screen.queryByText('DEMO WORKSPACE')).toBeNull()
    expect(screen.queryByRole('link', { name: 'Sign up' })).toBeNull()
  })

})
