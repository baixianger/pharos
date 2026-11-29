/**
 * Client-side projection of Node-discovered project locations onto the tenant
 * registry (ADR-0003): locations with the same normalized Git remote are one
 * Project. Registered locations win; a remote already registered elsewhere
 * pulls new locations into that Project; names and folder names never merge.
 */
import type { DiscoveredProject } from '@/data/machine-read'

type Location = { nodeId: string; path: string }
type RegistryProject = { projectId: string; name: string; locations?: Location[] }
export type DiscoveredByNode = ReadonlyMap<string, readonly DiscoveredProject[]>

const AMBIGUOUS = Symbol('ambiguous')

/** Registered project for an exact (nodeId, path) location; null when absent or ambiguous. */
export function registeredProjectAt<P extends RegistryProject>(registry: readonly P[], nodeId: string, path: string): P | null {
  const hits = registry.filter(p => p.locations?.some(l => l.nodeId === nodeId && l.path === path))
  return hits.length === 1 ? hits[0] : null
}

/** remoteKey → the one registered projectId whose known locations carry it. */
export function remoteIndex(registry: readonly RegistryProject[], discovered: DiscoveredByNode): Map<string, string> {
  const index = new Map<string, string | typeof AMBIGUOUS>()
  for (const [nodeId, projects] of discovered) {
    for (const d of projects) {
      if (!d.remoteKey) continue
      const owner = registeredProjectAt(registry, nodeId, d.path)
      if (!owner) continue
      const prev = index.get(d.remoteKey)
      index.set(d.remoteKey, prev === undefined || prev === owner.projectId ? owner.projectId : AMBIGUOUS)
    }
  }
  const out = new Map<string, string>()
  for (const [key, value] of index) if (value !== AMBIGUOUS) out.set(key, value)
  return out
}

/** Innermost discovered location on `nodeId` that contains `workspacePath`. */
export function discoveredFor(discovered: DiscoveredByNode, nodeId: string, workspacePath: string): DiscoveredProject | null {
  let best: DiscoveredProject | null = null
  for (const d of discovered.get(nodeId) ?? []) {
    if (workspacePath === d.path || workspacePath.startsWith(d.path.endsWith('/') ? d.path : `${d.path}/`)) {
      if (!best || d.path.length > best.path.length) best = d
    }
  }
  return best
}

export type RegistrationPlan<P extends RegistryProject = RegistryProject> =
  | { kind: 'registered'; project: P }
  | { kind: 'attach'; project: P }
  | { kind: 'create'; name: string }

/** What adding one discovered location should do to the tenant registry. */
export function planRegistration<P extends RegistryProject>(registry: readonly P[], index: ReadonlyMap<string, string>, nodeId: string, d: DiscoveredProject): RegistrationPlan<P> {
  const here = registeredProjectAt(registry, nodeId, d.path)
  if (here) return { kind: 'registered', project: here }
  const remoteOwner = d.remoteKey ? index.get(d.remoteKey) : undefined
  const project = remoteOwner ? registry.find(p => p.projectId === remoteOwner) : undefined
  if (project) return { kind: 'attach', project }
  return { kind: 'create', name: repoName(d) }
}

/** Display name: repository name from the remote, else the folder name. */
export function repoName(d: Pick<DiscoveredProject, 'remoteKey' | 'name'>): string {
  const tail = d.remoteKey?.split('/').filter(Boolean).pop()
  return tail || d.name
}

/**
 * Sidebar grouping key for a session. Registered location → projectId;
 * otherwise a discovered remote already registered → that projectId; other
 * remotes group across machines as `remote:<key>`; no remote stays per
 * location `loc:[nodeId,path]`. Unknown workspace → null.
 */
export function projectGroupKey(registry: readonly RegistryProject[], discovered: DiscoveredByNode, index: ReadonlyMap<string, string>, nodeId: string, workspacePath?: string): string | null {
  if (!workspacePath) return null
  const exact = registry.filter(p => p.locations?.some(l => l.nodeId === nodeId && l.path === workspacePath))
  if (exact.length === 1) return exact[0].projectId
  if (exact.length > 1) return null
  const d = discoveredFor(discovered, nodeId, workspacePath)
  if (d) {
    const atRoot = registeredProjectAt(registry, nodeId, d.path)
    if (atRoot) return atRoot.projectId
    if (d.remoteKey) return index.get(d.remoteKey) ?? `remote:${d.remoteKey}`
    return `loc:${JSON.stringify([nodeId, d.path])}`
  }
  return `loc:${JSON.stringify([nodeId, workspacePath])}`
}

/** Label for a key produced by projectGroupKey. */
export function projectGroupLabel(registry: readonly RegistryProject[], key: string | null): string {
  if (key === null) return 'Unknown project'
  const registered = registry.find(p => p.projectId === key)
  if (registered) return registered.name
  if (key.startsWith('remote:')) return repoName({ remoteKey: key.slice('remote:'.length), name: key })
  if (key.startsWith('loc:')) {
    try {
      const [, path] = JSON.parse(key.slice('loc:'.length)) as [string, string]
      return path.split('/').filter(Boolean).pop() || path
    } catch { return 'Unknown project' }
  }
  return 'Unknown project'
}
