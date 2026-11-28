// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { ProjectRegistration } from './project-registration'
import { ProjectRegistryError, type createProjectRegistryClient } from '@/data/project-registry'

afterEach(cleanup)
const scope = { principalId: 'principal-a', tenantId: 'tenant-a' }
const project = { projectId: 'project-a', name: 'Alpha', locations: [{ hostId: 'mac-a', path: '/work/alpha' }] }
function client() { return { listProjects: vi.fn().mockResolvedValue([]), createProject: vi.fn(), attachLocation: vi.fn() } }
function typed(value: ReturnType<typeof client>) { return value as unknown as ReturnType<typeof createProjectRegistryClient> }
async function fill() {
  expect((await screen.findByText('No projects.')).closest('[data-slot="empty"]')).toBeTruthy()
  fireEvent.change(screen.getByLabelText('Project name'), { target: { value: 'Alpha' } })
  fireEvent.change(screen.getByLabelText('Machine ID'), { target: { value: 'mac-a' } })
  fireEvent.change(screen.getByLabelText('Path'), { target: { value: '/work/alpha' } })
  fireEvent.click(screen.getByRole('button', { name: 'Register' }))
}
describe('project registration', () => {
  it('retries uncertain create with the same key and exact body, and confirms GET including later locations', async () => {
    const api = client()
    api.createProject.mockRejectedValueOnce(new ProjectRegistryError('offline', 'Offline')).mockResolvedValueOnce(project)
    api.listProjects.mockResolvedValueOnce([]).mockResolvedValueOnce([{ ...project, locations: [...project.locations, { hostId: 'mac-b', path: '/other' }] }])
    render(<ProjectRegistration scope={scope} client={typed(api)} />)
    await fill()
    fireEvent.click(await screen.findByRole('button', { name: 'Retry same request' }))
    expect(await screen.findByText('Confirmed: Alpha')).toBeTruthy()
    expect(api.createProject).toHaveBeenCalledTimes(2)
    expect(api.createProject.mock.calls[0].slice(0, 3)).toEqual(api.createProject.mock.calls[1].slice(0, 3))
    expect(api.listProjects).toHaveBeenCalledTimes(2)
  })
  it('does not report success when a write is absent from GET, and retains the request', async () => {
    const api = client(); api.createProject.mockResolvedValue(project)
    render(<ProjectRegistration scope={scope} client={typed(api)} />)
    await fill()
    expect(await screen.findByText('The project location could not be confirmed. Retry this request.')).toBeTruthy()
    expect(screen.queryByText('Confirmed: Alpha')).toBeNull()
    expect(screen.getByRole('button', { name: 'Retry same request' })).toBeTruthy()
  })
  it('blocks automatic retry on conflict until an explicit new request', async () => {
    const api = client(); api.createProject.mockRejectedValue(new ProjectRegistryError('location-conflict', 'Conflict', 409))
    render(<ProjectRegistration scope={scope} client={typed(api)} />)
    await fill()
    expect(await screen.findByText(/Conflict: this request/)).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Retry same request' })).toBeNull()
    expect(screen.getByRole('button', { name: 'Start a new request' })).toBeTruthy()
    expect(api.createProject).toHaveBeenCalledTimes(1)
  })
  it('drops prior selection and ignores a late response when scope changes', async () => {
    const api = client(); let finish!: (value: typeof project[]) => void
    api.listProjects.mockImplementationOnce(() => new Promise(resolve => { finish = resolve })).mockResolvedValueOnce([])
    const view = render(<ProjectRegistration scope={scope} client={typed(api)} />)
    view.rerender(<ProjectRegistration scope={{ principalId: 'principal-b', tenantId: 'tenant-b' }} client={typed(api)} />)
    await screen.findByText('No projects.')
    finish([project])
    await waitFor(() => expect(api.listProjects).toHaveBeenCalledTimes(2))
    expect(screen.queryByText('Alpha')).toBeNull()
    expect(api.listProjects.mock.calls[0][1].aborted).toBe(true)
  })
  it('revokes retry and reports loss of access on a 403', async () => {
    const api = client(), lost = vi.fn(); api.createProject.mockRejectedValue(new ProjectRegistryError('forbidden', 'Access denied', 403))
    render(<ProjectRegistration scope={scope} client={typed(api)} onAccessLost={lost} />)
    await fill()
    await waitFor(() => expect(lost).toHaveBeenCalledOnce())
    expect(screen.queryByRole('button', { name: 'Retry same request' })).toBeNull()
    expect((screen.getByRole('button', { name: 'Register' }) as HTMLButtonElement).disabled).toBe(true)
  })
  it('retries an existing project location with an identical PUT and confirms readback', async () => {
    const api = client(); api.listProjects.mockResolvedValueOnce([project]).mockResolvedValueOnce([{ ...project, locations: [...project.locations, { hostId: 'mac-b', path: '/new' }] }])
    api.attachLocation.mockRejectedValueOnce(new ProjectRegistryError('offline', 'Offline')).mockResolvedValueOnce(project)
    render(<ProjectRegistration scope={scope} client={typed(api)} />)
    await screen.findByText('/work/alpha', { exact: false })
    fireEvent.click(screen.getByRole('radio', { name: 'Existing project' }))
    fireEvent.click(screen.getByRole('button', { name: 'Alpha' }))
    fireEvent.change(screen.getByLabelText('Machine ID'), { target: { value: 'mac-b' } })
    fireEvent.change(screen.getByLabelText('Path'), { target: { value: '/new' } })
    fireEvent.click(screen.getByRole('button', { name: 'Register' }))
    fireEvent.click(await screen.findByRole('button', { name: 'Retry same request' }))
    expect(await screen.findByText('Confirmed: Alpha')).toBeTruthy()
    expect(api.attachLocation.mock.calls[0].slice(0, 3)).toEqual(api.attachLocation.mock.calls[1].slice(0, 3))
  })
  it('does not allow registration if initial tenant access is denied', async () => {
    const api = client(), lost = vi.fn(); api.listProjects.mockRejectedValue(new ProjectRegistryError('forbidden', 'Access denied', 403))
    render(<ProjectRegistration scope={scope} client={typed(api)} onAccessLost={lost} />)
    expect(await screen.findByText('Access denied')).toBeTruthy()
    expect(lost).toHaveBeenCalledOnce()
    expect((screen.getByRole('button', { name: 'Register' }) as HTMLButtonElement).disabled).toBe(true)
  })

})
