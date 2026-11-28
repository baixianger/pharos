import { describe, expect, it } from 'vitest'
import { assignmentKey, sessionEntries } from './session-tree'
import type { Host, MachineSessions, Project } from '@/data/client'
const hosts: Host[] = ['a', 'b'].map(hostId => ({ hostId, displayName: hostId, reachable: true, isThisHost: false, agents: [] }))
const project = (projectId: string | undefined, hostId: string, path: string): Project => ({ projectId, name: 'Same name', projectPath: path, locations: [{ hostId, path }], trackedDevices: [], activeSessionsCount: 0 })
const inventory = (machineId: string, paths: (string | undefined)[]): MachineSessions => ({ machineId, inventoryStale: false, staleProviders: [], sessions: paths.map((workspacePath, i) => ({ sessionId: i === 0 ? 'same' : `id-${i}`, machineId, workspacePath, title: '', agentType: 'codex', status: 'idle', updatedAt: '' })) })
describe('session project assignment', () => {
  it('matches exact owner and path, preserves same session IDs and keeps same-named project IDs distinct', () => {
    const entries = sessionEntries(hosts, [inventory('a', ['/one', '/two', '/ONE', undefined]), inventory('b', ['/other'])], [project('p1', 'a', '/one'), project('p1', 'b', '/other'), project('p2', 'a', '/two')])
    expect(entries.map(assignmentKey)).toEqual(['project:p1', 'project:p2', 'unassigned', 'unknown', 'project:p1'])
    expect(entries[0].session.sessionId).toBe('same')
    expect(entries[4].session.sessionId).toBe('same')
    expect(entries[0].session.machineId).not.toBe(entries[4].session.machineId)
  })
  it('only declares ambiguity for distinct stable IDs and preserves unknown on project failure', () => {
    const inventories = [inventory('a', ['/one', '/two', '', undefined])]
    const entries = sessionEntries(hosts, inventories, [project('p1', 'a', '/one'), project('p2', 'a', '/one'), project(undefined, 'a', '/two')])
    expect(entries.map(assignmentKey)).toEqual(['ambiguous', 'unassigned', 'unknown', 'unknown'])
    expect(sessionEntries(hosts, inventories, undefined).map(assignmentKey)).toEqual(['unknown', 'unknown', 'unknown', 'unknown'])
  })
})
