import { describe, expect, it } from 'vitest'
import type { DiscoveredProject } from '@/data/machine-read'
import {
  discoveredFor,
  planRegistration,
  projectGroupKey,
  projectGroupLabel,
  remoteIndex,
  repoName,
} from './project-discovery'

const pharos: DiscoveredProject = {
  path: '/Users/me/personal/pharos',
  name: 'pharos',
  remoteKey: 'github.com/pai/pharos',
  remoteUrl: 'https://github.com/Pai/pharos.git',
  branch: 'main',
  kind: 'git',
  sessionCount: 2,
  agentTypes: ['codex', 'cursor-acp'],
}
const notes: DiscoveredProject = {
  path: '/Users/me/notes',
  name: 'notes',
  kind: 'folder',
  sessionCount: 1,
  agentTypes: ['codex'],
}
const airPharos: DiscoveredProject = {
  path: '/Users/air/pharos',
  name: 'pharos',
  remoteKey: 'github.com/pai/pharos',
  remoteUrl: 'https://github.com/Pai/pharos.git',
  kind: 'git',
  sessionCount: 1,
  agentTypes: ['claude'],
}

describe('project discovery projection', () => {
  it('indexes a remote only when one registered project owns it', () => {
    const registry = [
      { projectId: 'p1', name: 'Pharos', locations: [{ nodeId: 'mac', path: pharos.path }] },
      { projectId: 'p2', name: 'Other', locations: [{ nodeId: 'mac', path: '/other' }] },
    ]
    const discovered = new Map([['mac', [pharos]], ['air', [airPharos]]])
    expect(remoteIndex(registry, discovered).get('github.com/pai/pharos')).toBe('p1')
  })

  it('does not merge on name and ignores ambiguous remotes', () => {
    const registry = [
      { projectId: 'a', name: 'Pharos', locations: [{ nodeId: 'mac', path: pharos.path }] },
      { projectId: 'b', name: 'Pharos', locations: [{ nodeId: 'air', path: airPharos.path }] },
    ]
    const discovered = new Map([['mac', [pharos]], ['air', [airPharos]]])
    expect(remoteIndex(registry, discovered).has('github.com/pai/pharos')).toBe(false)
  })

  it('plans create, attach, or registered for one discovered location', () => {
    const registry = [
      { projectId: 'p1', name: 'Pharos', locations: [{ nodeId: 'mac', path: pharos.path }] },
    ]
    const index = new Map([['github.com/pai/pharos', 'p1']])
    expect(planRegistration(registry, index, 'mac', pharos)).toEqual({ kind: 'registered', project: registry[0] })
    expect(planRegistration(registry, index, 'air', airPharos)).toEqual({ kind: 'attach', project: registry[0] })
    expect(planRegistration(registry, index, 'mac', notes)).toEqual({ kind: 'create', name: 'notes' })
    expect(repoName(pharos)).toBe('pharos')
  })

  it('groups sessions by registered location, shared remote, or folder', () => {
    const registry = [
      { projectId: 'p1', name: 'Pharos', locations: [{ nodeId: 'mac', path: pharos.path }] },
    ]
    const discovered = new Map([['mac', [pharos, notes]], ['air', [airPharos]]])
    const index = remoteIndex(registry, discovered)
    expect(projectGroupKey(registry, discovered, index, 'mac', `${pharos.path}/rust`)).toBe('p1')
    expect(projectGroupKey(registry, discovered, index, 'air', airPharos.path)).toBe('p1')
    expect(projectGroupKey(registry, discovered, index, 'mac', notes.path)).toBe(
      `loc:${JSON.stringify(['mac', notes.path])}`,
    )
    expect(projectGroupLabel(registry, 'p1')).toBe('Pharos')
    expect(projectGroupLabel(registry, 'remote:github.com/pai/other')).toBe('other')
    expect(discoveredFor(discovered, 'mac', `${pharos.path}/apps/web`)?.path).toBe(pharos.path)
  })
})
