import { describe, expect, it } from 'vitest'
import {
  createDemoClient,
  demoAttentionFor,
  demoClient,
} from './client'

describe('demo client fixtures', () => {
  it('empty has zero hosts, channels, projects, and attention', async () => {
    const client = createDemoClient('empty')
    expect(await client.listHosts()).toEqual([])
    expect(await client.listChannels()).toEqual([])
    expect(await client.listProjects()).toEqual([])
    expect(demoAttentionFor('empty')).toEqual([])
  })

  it('empty listMachineSessions returns empty sessions with available Demo observation', async () => {
    const client = createDemoClient('empty')
    const result = await client.listMachineSessions('any-host')
    expect(result.machineId).toBe('any-host')
    expect(result.inventoryStale).toBe(false)
    expect(result.staleProviders).toEqual([])
    expect(result.observation).toEqual({ status: 'available', source: 'Demo' })
    expect(result.sessions).toEqual([])
  })

  it('populated still has demo-mac-mini and Demo project channel', async () => {
    const client = createDemoClient('populated')
    const hosts = await client.listHosts()
    expect(hosts.some(h => h.hostId === 'demo-mac-mini')).toBe(true)
    const channels = await client.listChannels()
    expect(channels.some(c => c.channelId === 'demo-project' && c.title === 'Demo project')).toBe(
      true
    )
  })

  it("createDemoClient('populated') matches prior behavior for listHosts length", async () => {
    const fromFactory = await createDemoClient('populated').listHosts()
    const fromAlias = await demoClient.listHosts()
    expect(fromFactory.length).toBe(2)
    expect(fromFactory.length).toBe(fromAlias.length)
  })
})