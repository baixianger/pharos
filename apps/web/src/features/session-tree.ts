import type { Host, MachineSessions, Session } from '@/data/client'

export type ProjectLocationMeta = { nodeId?: string; hostId?: string; path: string }
export type ProjectMetadata = { projectId?: string; name: string; locations: ProjectLocationMeta[] }
export type SessionEntry = { session: Session; host: Host; inventory: MachineSessions; assignment: { kind: 'project'; projectId: string; name: string } | { kind: 'unassigned' | 'ambiguous' | 'unknown' } }

function locationNodeId(location: ProjectLocationMeta): string | undefined {
  const id = location.nodeId ?? location.hostId
  return typeof id === 'string' && id.trim() ? id : undefined
}

/** Exact host and path identity only. Project IDs are logical identities; names and session IDs are not. */
export function sessionEntries(hosts: Host[], inventories: MachineSessions[], projects: ProjectMetadata[] | undefined): SessionEntry[] {
  return inventories.flatMap(inventory => {
    const host = hosts.find(item => item.hostId === inventory.machineId)
    if (!host) return []
    return inventory.sessions.map(session => {
      if (!projects || !session.workspacePath) return { session, host, inventory, assignment: { kind: 'unknown' } }
      const matching = projects.filter(project =>
        project.locations.some(location => locationNodeId(location) === session.machineId && location.path === session.workspacePath),
      )
      const ids = [...new Set(matching.map(project => project.projectId).filter((id): id is string => Boolean(id)))]
      const assignment: SessionEntry['assignment'] = ids.length > 1
        ? { kind: 'ambiguous' }
        : ids.length === 1
          ? { kind: 'project', projectId: ids[0], name: matching.find(project => project.projectId === ids[0])!.name }
          : { kind: 'unassigned' }
      return { session, host, inventory, assignment }
    })
  })
}
export function assignmentKey(entry: SessionEntry): string { return entry.assignment.kind === 'project' ? `project:${entry.assignment.projectId}` : entry.assignment.kind }
export function assignmentLabel(entry: SessionEntry): string { return entry.assignment.kind === 'project' ? `${entry.assignment.name} · ${entry.assignment.projectId}` : ({ unassigned: 'Unassigned', ambiguous: 'Ambiguous', unknown: 'Project assignment unavailable' } as const)[entry.assignment.kind] }
