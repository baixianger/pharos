import { describe, expect, it, vi } from 'vitest'
import {
  createHostedMachineReader,
  createOwnerMachineReader,
  MachineReadError,
  parseMachineInventory,
  parseMachineProjects,
  parseMachineUsage,
} from './machine-read'
const at = '2026-11-23T12:00:00Z'
const usage = { nodeId: 'm1', displayName: 'Mac', reachable: true, updatedAt: at, providers: [], systemMetrics: { observation: { status: 'available', source: 'local', sampledAt: at }, cpuPercent: 21.5, memoryUsedBytes: 4, memoryTotalBytes: 16, diskPercent: 80, gpuPercent: 0, sampledAt: at } }
const inventory = { nodeId: 'm1', inventoryStale: false, staleProviders: [], observation: { status: 'partial', source: 'scan', reason: 'machine_session_limit_reached', sampledAt: at }, sessions: [{ nodeId: 'm1', sessionId: 's', title: 'Work', agentType: 'codex', status: 'idle', updatedAt: at }] }
const connection = { source: 'node-owner' as const, endpoint: 'http://127.0.0.1:3000', principalId: 'p', nodeId: 'm1', authorizationRevision: 'v1', bearerToken: 'secret' }
const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status, headers: { 'content-type': 'application/json' } })
describe('owner machine reads', () => {
  it('keeps quality, partial state and zero metrics; binds requests to the explicit owner', async () => {
    const fetcher = vi.fn().mockResolvedValueOnce(json(usage)).mockResolvedValueOnce(json(inventory))
    const client = createOwnerMachineReader(connection, fetcher)
    expect((await client.usage(true)).systemMetrics?.gpuPercent).toBe(0)
    expect((await client.sessions()).observation?.status).toBe('partial')
    expect(fetcher).toHaveBeenNthCalledWith(1, 'http://127.0.0.1:3000/api/v1/machines/m1/usage?refresh=1', expect.objectContaining({ credentials: 'omit', headers: { Authorization: 'Bearer secret' } }))
    expect(client.scopeKey).not.toContain('secret')
    expect(client.scopeKey).not.toBe(createOwnerMachineReader({ ...connection, principalId: 'other' }, fetcher).scopeKey)
  })
  it('rejects wrong machine, malformed metrics and malformed observation', () => {
    expect(() => parseMachineUsage({ ...usage, machineId: 'foreign' }, 'm1')).toThrow(MachineReadError)
    expect(() => parseMachineUsage({ ...usage, systemMetrics: { cpuPercent: 101 } }, 'm1')).toThrow(MachineReadError)
    expect(() => parseMachineUsage({ ...usage, systemMetrics: { diskUsedBytes: 5, diskTotalBytes: 3 } }, 'm1')).toThrow(MachineReadError)
    expect(() => parseMachineUsage({ ...usage, providers: [{ id: 'x', name: 'X', installed: true, status: 'ok', windows: 'nope' }] }, 'm1')).toThrow(MachineReadError)
    expect(() => parseMachineInventory({ ...inventory, sessions: [{ ...inventory.sessions[0], machineId: 'foreign' }] }, 'm1')).toThrow(MachineReadError)
    expect(() => parseMachineInventory({ ...inventory, observation: { status: 'good', source: 'scan' } }, 'm1')).toThrow(MachineReadError)
  })
  it('keeps Magpie quota windows', () => {
    const parsed = parseMachineUsage({
      ...usage,
      providers: [{
        id: 'codex',
        name: 'Codex',
        provider: 'codex',
        plan: 'Plus',
        balance: '$12',
        installed: true,
        loggedIn: true,
        status: 'ok',
        windows: [{ label: '5h', usedPercent: 40, usedAmount: 2, limitAmount: 5, unit: 'hours', display: '2 / 5' }],
      }],
    }, 'm1')
    expect(parsed.providers[0]?.windows[0]?.usedPercent).toBe(40)
    expect(parsed.providers[0]?.plan).toBe('Plus')
    expect(parseMachineUsage({ ...usage, providers: undefined }, 'm1').providers).toEqual([])
  })
  it('rejects unsafe connection descriptors and distinguishes auth from network failure', async () => {
    expect(() => createOwnerMachineReader({ ...connection, endpoint: 'http://user:pass@example.test' })).toThrow(MachineReadError)
    expect(() => createOwnerMachineReader({ ...connection, bearerToken: '' })).toThrow(MachineReadError)
    await expect(createOwnerMachineReader(connection, vi.fn().mockResolvedValue(json({}, 403))).sessions()).rejects.toMatchObject({ kind: 'forbidden' })
    await expect(createOwnerMachineReader(connection, vi.fn().mockRejectedValue(new Error('down'))).usage()).rejects.toMatchObject({ kind: 'offline' })
  })
  it('requests the selected snapshot page and rejects duplicate or incomplete page metadata', async () => {
    const fetcher = vi.fn().mockResolvedValue(json({ ...inventory, snapshotId: 'snap', asOf: at, nextCursor: 'cursor', sourceComplete: false }))
    const client = createOwnerMachineReader(connection, fetcher)
    const result = await client.sessions(undefined, { archived: 'only', limit: 50, cursor: 'cursor' })
    expect(result.snapshotId).toBe('snap')
    expect(fetcher.mock.calls[0][0]).toBe('http://127.0.0.1:3000/api/v1/machines/m1/sessions?archived=only&limit=50&cursor=cursor')
    expect(() => parseMachineInventory({ ...inventory, snapshotId: 'snap', sourceComplete: false }, 'm1')).toThrow(MachineReadError)
    expect(() => parseMachineInventory({ ...inventory, sessions: [inventory.sessions[0], inventory.sessions[0]] }, 'm1')).toThrow(MachineReadError)
  })
})
it('reads every page of one snapshot without treating partial provider coverage as another page',async()=>{
 const {readAllOwnerSessions}=await import('./machine-read');const page=(id:string,cursor:string|null)=>({machineId:'m1',inventoryStale:true,staleProviders:['codex'],snapshotId:'snap',asOf:'2026-01-01T00:00:00Z',nextCursor:cursor,sourceComplete:false,sessions:[{sessionId:id,machineId:'m1',title:id,agentType:'codex',status:'idle',updatedAt:'2026-01-01T00:00:00Z'}]});const sessions=vi.fn().mockResolvedValueOnce(page('a','snap:200')).mockResolvedValueOnce(page('b',null));const result=await readAllOwnerSessions({scopeKey:'x',nodeId:'m1',usage:vi.fn(),sessions},new AbortController().signal);expect(result.sessions.map(s=>s.sessionId)).toEqual(['a','b']);expect(result.sourceComplete).toBe(false);expect(sessions).toHaveBeenLastCalledWith(expect.any(AbortSignal),{archived:'hide',limit:200,cursor:'snap:200'})
})
it('refuses to combine pages from different snapshots or duplicate sessions',async()=>{
 const {readAllOwnerSessions}=await import('./machine-read');const first={machineId:'m1',inventoryStale:false,staleProviders:[],snapshotId:'one',asOf:'2026-01-01T00:00:00Z',nextCursor:'one:200',sourceComplete:true,sessions:[{sessionId:'a',machineId:'m1',title:'a',agentType:'codex',status:'idle',updatedAt:'2026-01-01T00:00:00Z'}]};for(const next of [{...first,snapshotId:'two',nextCursor:null},{...first,nextCursor:null}]){const sessions=vi.fn().mockResolvedValueOnce(first).mockResolvedValueOnce(next);await expect(readAllOwnerSessions({scopeKey:'x',nodeId:'m1',usage:vi.fn(),sessions},new AbortController().signal)).rejects.toMatchObject({kind:'invalid-response'})}
})
it('surfaces an expired snapshot instead of mixing or silently restarting',async()=>{const {readAllOwnerSessions,MachineReadError}=await import('./machine-read');const first={machineId:'m1',inventoryStale:false,staleProviders:[],snapshotId:'one',asOf:'2026-01-01T00:00:00Z',nextCursor:'one:200',sourceComplete:true,sessions:[]};const sessions=vi.fn().mockResolvedValueOnce(first).mockRejectedValueOnce(new MachineReadError('snapshot-expired','expired'));await expect(readAllOwnerSessions({scopeKey:'x',nodeId:'m1',usage:vi.fn(),sessions},new AbortController().signal)).rejects.toMatchObject({kind:'snapshot-expired'});expect(sessions).toHaveBeenCalledTimes(2)})

const projectsBody = {
  machineId: 'm1',
  observation: { status: 'available', source: 'session_workspaces', sampledAt: at },
  projects: [{
    path: '/work/pharos',
    name: 'pharos',
    remoteKey: 'github.com/pai/pharos',
    remoteUrl: 'https://github.com/Pai/pharos.git',
    branch: 'main',
    kind: 'git',
    sessionCount: 2,
    lastActiveAt: at,
    agentTypes: ['codex', 'cursor-acp'],
  }],
}

it('repeats hosted filters with the cursor and reports an expired snapshot without fallback', async () => {
  const fetcher = vi.fn().mockResolvedValueOnce(json({ ...inventory, snapshotId: 'snapshot', asOf: at, nextCursor: null, sourceComplete: false })).mockResolvedValueOnce(json({}, 409))
  const reader = createHostedMachineReader('tenant', 'm1', fetcher)
  await reader.sessions(undefined, { archived: 'hide', limit: 3, workspacePath: '/work/a & b', cursor: 'snapshot:100' })
  expect(fetcher.mock.calls[0][0]).toBe('/api/v1/tenants/tenant/nodes/m1/inventory?archived=hide&limit=3&workspacePath=%2Fwork%2Fa+%26+b&cursor=snapshot%3A100')
  await expect(reader.sessions(undefined, { archived: 'hide', limit: 100, cursor: 'expired' })).rejects.toMatchObject({ kind: 'snapshot-expired' })
  expect(fetcher).toHaveBeenCalledTimes(2)
})

it('reads one canonical mirrored Session, including archived metadata, without scanning inventory', async () => {
  const sessionId = 'discovered:codex:local:old/session'
  const body = { ...inventory, sessions: [{ ...inventory.sessions[0], sessionId, archived: true }], snapshotId: 'snapshot', asOf: at, nextCursor: null, sourceComplete: false, transportTruncated: true }
  const fetcher = vi.fn().mockResolvedValue(json(body))
  const signal = new AbortController().signal
  const reader = createHostedMachineReader('tenant', 'm1', fetcher)
  expect(await reader.session(sessionId, signal)).toMatchObject({ sessions: [{ sessionId, archived: true }], sourceComplete: false, transportTruncated: true })
  expect(fetcher).toHaveBeenCalledExactlyOnceWith('/api/v1/tenants/tenant/nodes/m1/sessions/discovered%3Acodex%3Alocal%3Aold%2Fsession', expect.objectContaining({ credentials: 'include', signal }))
})

it('rejects mismatched or paged single-Session responses and never scans after a missing row', async () => {
  const body = { ...inventory, snapshotId: 'snapshot', asOf: at, nextCursor: null, sourceComplete: true }
  for (const value of [{ ...body, sessions: [] }, { ...body, sessions: [{ ...inventory.sessions[0], sessionId: 'other' }] }, { ...body, nextCursor: 'next' }]) {
    await expect(createHostedMachineReader('t', 'm1', vi.fn().mockResolvedValue(json(value))).session('s')).rejects.toMatchObject({ kind: 'invalid-response' })
  }
  const fetcher = vi.fn().mockResolvedValue(json({}, 404))
  await expect(createHostedMachineReader('t', 'm1', fetcher).session('missing')).rejects.toMatchObject({ kind: 'http' })
  expect(fetcher).toHaveBeenCalledTimes(1)
})

describe('machine project reads', () => {
  it('parses discovered projects and rejects credentialed remotes or relative paths', () => {
    expect(parseMachineProjects(projectsBody, 'm1').projects[0]?.remoteKey).toBe('github.com/pai/pharos')
    expect(() => parseMachineProjects({
      ...projectsBody,
      projects: [{ ...projectsBody.projects[0], remoteUrl: 'https://user:token@github.com/pai/pharos.git' }],
    }, 'm1')).toThrow(MachineReadError)
    expect(() => parseMachineProjects({
      ...projectsBody,
      projects: [{ ...projectsBody.projects[0], path: 'relative' }],
    }, 'm1')).toThrow(MachineReadError)
  })

  it('reads owner /projects and hosted /discovered-projects', async () => {
    const ownerFetch = vi.fn().mockResolvedValue(json(projectsBody))
    const owner = createOwnerMachineReader(connection, ownerFetch)
    expect((await owner.projects!()).projects).toHaveLength(1)
    expect(ownerFetch.mock.calls[0][0]).toBe('http://127.0.0.1:3000/api/v1/machines/m1/projects')

    const hostedFetch = vi.fn().mockResolvedValue(json(projectsBody))
    const hosted = createHostedMachineReader('tenant-1', 'm1', hostedFetch)
    expect((await hosted.projects!()).projects[0]?.name).toBe('pharos')
    expect(hostedFetch.mock.calls[0][0]).toBe('/api/v1/tenants/tenant-1/nodes/m1/discovered-projects')
  })
})

it('keeps transport age, source quality and truncation independent', () => {
  const parsed = parseMachineInventory({ ...inventory, snapshotId: 's1', asOf: at, nextCursor: 's1.1', sourceComplete: false, transportTruncated: true, transportStale: false, snapshotRows: 10, totalSessions: 20 }, 'm1')
  expect(parsed).toMatchObject({ transportTruncated: true, transportStale: false, sourceComplete: false, snapshotRows: 10, totalSessions: 20 })
  expect(() => parseMachineInventory({ ...inventory, transportTruncated: 'yes' }, 'm1')).toThrow(MachineReadError)
  const aged = parseMachineUsage({ ...usage, transportStale: true, sourceObservation: { status: 'partial', source: 'scan' }, systemMetrics: { ...usage.systemMetrics, observation: { status: 'stale', source: 'local' }, sourceObservation: { status: 'available', source: 'local' } } }, 'm1')
  expect(aged.systemMetrics?.sourceObservation?.status).toBe('available')
  expect(aged.transportStale).toBe(true)
})
