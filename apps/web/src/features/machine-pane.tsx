import { useMemo, useState } from 'react'
import { useQueries, useQuery } from '@tanstack/react-query'
import { Button } from '@/components/ui/button'
import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { createHostedDirectoryClient, type DirectoryNode } from '@/data/hosted-directory'
import { createHostedMachineReader, readAllOwnerSessions, type DiscoveredProject, type MachineReader } from '@/data/machine-read'
import type { MachinePageQuery } from '@/data/machine-page-query'
import { createProjectRegistryClient, ProjectRegistryError, type TenantProject } from '@/data/project-registry'
import { planRegistration, remoteIndex, type DiscoveredByNode } from '@/data/project-discovery'
import { MachineDetails } from '@/features/machine-details'

const presenceLabel = { recent: 'Recent', stale: 'Stale', unknown: 'Unknown' } as const
const directoryClient = createHostedDirectoryClient((input, init) => globalThis.fetch(input, init))
const defaultRegistry = createProjectRegistryClient((input, init) => globalThis.fetch(input, init))
type RegistryClient = Pick<ReturnType<typeof createProjectRegistryClient>, 'createProject' | 'attachLocation'>

export type MachinePaneProps = {
  node: DirectoryNode | null
  principalId?: string
  tenantId?: string
  /** Tenant registry projects; enables Add/attach of discovered locations. */
  projects?: TenantProject[]
  onProjectsChanged?: () => void
  registry?: RegistryClient
  onSelectSession?: (nodeId: string, sessionId: string) => void
  onSelectProject?: (projectIdHint: string) => void
  pageQuery?: MachinePageQuery
  onPageQueryChange?: (next: MachinePageQuery) => void
}

/** Tenant directory Machine detail; own nodes load Server-mirrored usage/inventory/projects. */
export function MachinePane({
  node,
  principalId,
  tenantId,
  projects,
  onProjectsChanged,
  registry,
  onSelectSession,
  onSelectProject,
  pageQuery,
  onPageQueryChange,
}: MachinePaneProps) {
  if (!node) {
    return (
      <Empty>
        <EmptyHeader>
          <EmptyTitle>None</EmptyTitle>
        </EmptyHeader>
      </Empty>
    )
  }
  const mine = Boolean(principalId && node.ownerPrincipalId === principalId)
  if (mine && tenantId && principalId) {
    return (
      <OwnedMachinePane
        node={node}
        tenantId={tenantId}
        principalId={principalId}
        projects={projects}
        onProjectsChanged={onProjectsChanged}
        registry={registry ?? defaultRegistry}
        onSelectSession={onSelectSession}
        onSelectProject={onSelectProject}
        pageQuery={pageQuery}
        onPageQueryChange={onPageQueryChange}
      />
    )
  }
  return (
    <section className="flex min-w-0 flex-col gap-3" aria-label={node.displayName}>
      <p className="text-muted-foreground text-xs">{presenceLabel[node.presence]} · Unavailable</p>
    </section>
  )
}

function OwnedMachinePane({
  node,
  tenantId,
  principalId,
  projects,
  onProjectsChanged,
  registry,
  onSelectSession,
  onSelectProject,
  pageQuery,
  onPageQueryChange,
}: {
  node: DirectoryNode
  tenantId: string
  principalId: string
  projects?: TenantProject[]
  onProjectsChanged?: () => void
  registry: RegistryClient
  onSelectSession?: (nodeId: string, sessionId: string) => void
  onSelectProject?: (projectIdHint: string) => void
  pageQuery?: MachinePageQuery
  onPageQueryChange?: (next: MachinePageQuery) => void
}) {
  const reader = useMemo<MachineReader>(() => {
    const mirror = createHostedMachineReader(tenantId, node.nodeId)
    return {
      ...mirror,
      async sessions(signal, query) {
        if (!query || query.archived === 'include' || query.cursor) return mirror.sessions(signal, query)

        // The Server mirror accepts only cursors. Read one full snapshot so
        // archive matches beyond the first transport page are included.
        const inventory = await readAllOwnerSessions(mirror, signal ?? new AbortController().signal)
        const archived = query.archived === 'only'
        const sessions = inventory.sessions.filter(row => (row.archived === true) === archived)
        return {
          ...inventory,
          sessions,
          // The total belongs to the unfiltered snapshot, not this archive view.
          totalSessions: undefined,
          snapshotRows: undefined,
        }
      },
    }
  }, [tenantId, node.nodeId])
  // Remote → Project index spans every owned machine, so a repo registered on one
  // machine pulls the same remote on another machine into that Project.
  const nodes = useQuery({
    queryKey: ['machine-pane-nodes', principalId, tenantId],
    enabled: projects !== undefined,
    queryFn: ({ signal }) => directoryClient.nodes(tenantId, signal),
    retry: false,
  })
  const own = (nodes.data ?? [node]).filter(n => n.ownerPrincipalId === principalId)
  const discovered = useQueries({
    queries: own.map(n => ({
      queryKey: ['machine-pane-discovered', tenantId, n.nodeId],
      enabled: projects !== undefined,
      queryFn: ({ signal }: { signal: AbortSignal }) => createHostedMachineReader(tenantId, n.nodeId).projects!(signal),
      retry: false as const,
    })),
  })
  const byNode: DiscoveredByNode = new Map(discovered.flatMap(q => (q.isSuccess ? [[q.data.nodeId, q.data.projects] as const] : [])))
  const index = projects ? remoteIndex(projects, byNode) : new Map<string, string>()
  return (
    <MachineDetails
      reader={reader}
      displayName={node.displayName}
      presence={node.presence}
      live={{ tenantId, nodeId: node.nodeId }}
      pageQuery={pageQuery}
      onPageQueryChange={onPageQueryChange}
      onSelectSession={(_nodeId, sessionId) => onSelectSession?.(node.nodeId, sessionId)}
      onSelectProject={onSelectProject}
      projectAction={projects ? project => (
        <ProjectAction
          key={project.path}
          tenantId={tenantId}
          nodeId={node.nodeId}
          project={project}
          plan={planRegistration(projects, index, node.nodeId, project)}
          registry={registry}
          onDone={onProjectsChanged}
        />
      ) : undefined}
    />
  )
}

function ProjectAction({
  tenantId,
  nodeId,
  project,
  plan,
  registry,
  onDone,
}: {
  tenantId: string
  nodeId: string
  project: DiscoveredProject
  plan: ReturnType<typeof planRegistration<TenantProject>>
  registry: RegistryClient
  onDone?: () => void
}) {
  const [state, setState] = useState<'idle' | 'pending' | 'conflict' | 'failed'>('idle')
  // One key per intent so an uncertain retry replays instead of creating twice.
  const [key] = useState(() => globalThis.crypto?.randomUUID?.() ?? `${Date.now()}-${Math.random()}`)
  if (plan.kind === 'registered') {
    return <span className="text-muted-foreground text-xs" title={plan.project.projectId}>{plan.project.name}</span>
  }
  const label = plan.kind === 'attach' ? `Add to ${plan.project.name}` : 'Add'
  async function run() {
    setState('pending')
    try {
      const location = { nodeId, path: project.path }
      if (plan.kind === 'attach') await registry.attachLocation(tenantId, plan.project.projectId, location)
      else if (plan.kind === 'create') await registry.createProject(tenantId, { name: plan.name, location }, key)
      setState('idle')
      onDone?.()
    } catch (error) {
      setState(error instanceof ProjectRegistryError && (error.kind === 'location-conflict' || error.kind === 'idempotency-conflict') ? 'conflict' : 'failed')
    }
  }
  return (
    <Button variant="outline" size="sm" disabled={state === 'pending'} onClick={() => void run()} title={project.path}>
      {state === 'pending' ? 'Adding' : state === 'conflict' ? 'Conflict' : state === 'failed' ? 'Retry' : label}
    </Button>
  )
}
