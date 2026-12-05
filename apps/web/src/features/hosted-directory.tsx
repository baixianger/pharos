import { Alert, AlertDescription, AlertAction } from '@/components/ui/alert'
import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { ChevronRightIcon, FolderKanban, Monitor, RefreshCw } from 'lucide-react'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import {
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarMenuSub,
} from '@/components/ui/sidebar'
import { useQueries, useQuery } from '@tanstack/react-query'
import { ProviderIcon } from '@/features/provider-icon'
import { AgentStatusDot } from '@/features/agent-status-dot'
import { toAgentDisplayState } from '@/data/agent-status'
import { Button } from '@/components/ui/button'
import { toast } from '@/components/ui/sonner'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import {
  createHostedMachineReader,
  createOwnerMachineReader,
  readAllOwnerSessions,
  type OwnerConnection,
} from '@/data/machine-read'
import { createHostedDirectoryClient, type DirectoryNode, type DirectorySession } from '@/data/hosted-directory'
import { projectGroupKey, projectGroupLabel, remoteIndex, type DiscoveredByNode } from '@/data/project-discovery'
import { hostedRecentSessions, readRecentProjectSessions, SIDEBAR_SESSION_LIMIT } from '@/data/hosted-session-navigation'

function recentSessions(sessions: Row[]): Row[] {
  return [...sessions]
    .sort((a, b) => {
      return b.updatedAt - a.updatedAt || a.key.localeCompare(b.key)
    })
    .slice(0, SIDEBAR_SESSION_LIMIT)
}

const client = createHostedDirectoryClient((input, init) => globalThis.fetch(input, init))

type Project = { projectId: string; name: string; locations?: { nodeId: string; path: string }[] }
type DirectoryGroup = 'machine' | 'project'
type Props = {
  tenant: string
  principal: string
  revision: number
  projects: Project[]
  mode: 'sessions' | 'machines'
  dense?: boolean
  owner?: OwnerConnection
  ownerScope?: string
  group?: DirectoryGroup
  onGroupChange?: (group: DirectoryGroup) => void
  showGroupingControls?: boolean
  /** When false, omit Refresh control (parent owns the toolbar icon). */
  showRefresh?: boolean
  onRefreshReady?: (refresh: () => void) => void
  onSelectLocal?: (sessionId: string) => void
  onSelectNode?: (node: DirectoryNode) => void
  onSelectSession?: (session: DirectorySession) => void
  onMoreSessions?: (node: DirectoryNode, projectFilters?: string[]) => void
  selectedSession?: { nodeId: string; sessionId: string }
}
type Row = {
  key: string
  name: string
  provider: string | null
  machineKey: string
  machineLabel: string
  projectId: string | null
  select: () => void
  nodeId?: string
  sessionId?: string
  updatedAt: number
  status?: string
  workspacePath?: string
}

/**
 * File-tree folder — same composition as shadcn sidebar-11 / sidebar-file-tree:
 * Collapsible + ChevronRight + Folder inside SidebarMenuButton; children in SidebarMenuSub.
 */
function TreeFolder({
  name,
  title,
  icon,
  defaultOpen = true,
  open,
  onOpenChange,
  children,
}: {
  name: string
  title?: string
  icon: ReactNode
  defaultOpen?: boolean
  open?: boolean
  onOpenChange?: (open: boolean) => void
  children: ReactNode
}) {
  return (
    <SidebarMenuItem>
      <Collapsible
        defaultOpen={defaultOpen}
        open={open}
        onOpenChange={onOpenChange}
        className="group/collapsible w-full [&[data-open]>button>svg:first-child]:rotate-90"
      >
        <SidebarMenuButton
          render={<CollapsibleTrigger />}
          size="sm"
          tooltip={title ?? name}
          title={title ?? name}
          className="font-normal"
        >
          <ChevronRightIcon className="transition-transform" />
          {icon}
          <span className="truncate">{name}</span>
        </SidebarMenuButton>
        <CollapsibleContent>
          <SidebarMenuSub>{children}</SidebarMenuSub>
        </CollapsibleContent>
      </Collapsible>
    </SidebarMenuItem>
  )
}

export function HostedDirectory({
  tenant,
  principal,
  revision,
  projects,
  mode,
  dense = false,
  owner,
  ownerScope,
  group: groupProp,
  onGroupChange,
  showGroupingControls = true,
  showRefresh = true,
  onRefreshReady,
  onSelectLocal,
  onSelectNode,
  onSelectSession,
  onMoreSessions,
  selectedSession,
}: Props) {
  const [uncontrolledGroup, setUncontrolledGroup] = useState<DirectoryGroup>('machine')
  const group = groupProp ?? uncontrolledGroup
  const setGroup = (next: DirectoryGroup) => {
    if (groupProp === undefined) setUncontrolledGroup(next)
    onGroupChange?.(next)
  }
  const [expandedProjects, setExpandedProjects] = useState<Set<string>>(() => new Set())
  const expansionKey = (project: string | null) => JSON.stringify([tenant, principal, project])
  const reader = useMemo(() => (owner ? createOwnerMachineReader(owner) : null), [owner])
  const local = useQuery({
    queryKey: ['owner-session-navigation', ownerScope, reader?.scopeKey],
    enabled: mode === 'sessions' && !!reader,
    queryFn: ({ signal }) => readAllOwnerSessions(reader!, signal),
    retry: false,
  })
  const nodes = useQuery({
    queryKey: ['directory-nodes', principal, tenant, revision],
    queryFn: ({ signal }) => client.nodes(tenant, signal),
    retry: false,
    staleTime: 30_000,
  })
  const sessions = useQuery({
    queryKey: ['directory-sessions', principal, tenant, revision],
    enabled: mode === 'sessions',
    queryFn: ({ signal }) => client.sessions(tenant, signal),
    retry: false,
  })
  const ns = nodes.error ? [] : nodes.data ?? []
  // Server mirrors are readable only by the enrolling principal; skip other owners' nodes.
  const ownNodes = ns.filter(node => node.ownerPrincipalId === principal)
  const hosted = useQueries({
    queries: ownNodes.map(node => ({
      ...hostedRecentSessions(tenant, principal, node.nodeId, revision),
      enabled: mode === 'sessions' && group === 'machine',
    })),
  })
  const discoveredQueries = useQueries({
    queries: ownNodes.map(node => ({
      queryKey: ['hosted-discovered-projects', tenant, principal, node.nodeId, revision],
      enabled: mode === 'sessions',
      queryFn: ({ signal }: { signal: AbortSignal }) =>
        createHostedMachineReader(tenant, node.nodeId).projects!(signal),
      retry: false as const,
    })),
  })
  const discovered: DiscoveredByNode = new Map(
    discoveredQueries.flatMap(query => (query.isSuccess ? [[query.data.nodeId, query.data.projects] as const] : [])),
  )
  const remotes = remoteIndex(projects, discovered)
  const ss = mode === 'sessions' && !sessions.error ? sessions.data ?? [] : []
  const localInventory = mode === 'sessions' && !local.error ? local.data?.sessions ?? [] : []
  const localRows = localInventory.filter(s => !s.archived)
  const assignProject = (nodeId: string, workspacePath?: string, projectRef?: string | null): string | null =>
    projectRef ?? projectGroupKey(projects, discovered, remotes, nodeId, workspacePath)
  // Catalog metadata names the folders without loading every folder's Sessions.
  const locations = new Map<string, { nodeId: string; path: string; project: string | null }>()
  for (const project of projects) {
    for (const location of project.locations ?? []) locations.set(JSON.stringify([location.nodeId, location.path]), { ...location, project: assignProject(location.nodeId, location.path) })
  }
  for (const [nodeId, entries] of discovered) {
    for (const entry of entries) locations.set(JSON.stringify([nodeId, entry.path]), { nodeId, path: entry.path, project: assignProject(nodeId, entry.path) })
  }
  const projection = JSON.stringify([projects, [...discovered].filter(([, entries]) => entries.length > 0)])
  const ownIds = new Set(ownNodes.map(node => node.nodeId))
  const requestedLocations = group === 'project'
    ? [...locations.values()].filter(location => ownIds.has(location.nodeId) && expandedProjects.has(expansionKey(location.project)))
    : []
  const projectSessions = useQueries({
    queries: requestedLocations.map(location => ({
      queryKey: ['hosted-project-recent', tenant, principal, revision, location.nodeId, location.path, location.project, projection],
      enabled: mode === 'sessions',
      queryFn: ({ signal }: { signal: AbortSignal }) => readRecentProjectSessions(
        createHostedMachineReader(tenant, location.nodeId), location.path,
        session => assignProject(session.nodeId, session.workspacePath) === location.project, signal,
      ),
      retry: false as const,
      staleTime: 30_000,
    })),
  })
  const activeHosted = group === 'machine' ? hosted : projectSessions
  const rawHostedRows = mode === 'sessions'
    ? activeHosted.flatMap(query => (query.isSuccess ? query.data.sessions : []))
    : []
  const hostedRows = [...new Map(rawHostedRows.map(row => [JSON.stringify([row.nodeId, row.sessionId]), row])).values()]
  const projectName = (id: string | null) => projectGroupLabel(projects, id)
  const machineName = (id: string) => ns.find(n => n.nodeId === id)?.displayName ?? 'Unknown machine'
  // Session IDs are only unique per machine.
  const seenSessionIds = new Set<string>()
  const seen = (nodeId: string, sessionId: string) => JSON.stringify([nodeId, sessionId])
  const metadata = new Map([...hostedRows, ...localInventory].map(row => [seen(row.nodeId, row.sessionId), row]))
  const localIds = new Set(localInventory.map(row => seen(row.nodeId, row.sessionId)))
  const rows: Row[] = [
    ...ss.filter(s => !ownIds.has(s.nodeId) && !localIds.has(seen(s.nodeId, s.sessionRef)) && !metadata.get(seen(s.nodeId, s.sessionRef))?.archived).map(s => {
      seenSessionIds.add(seen(s.nodeId, s.sessionRef))
      const source = metadata.get(seen(s.nodeId, s.sessionRef))
      return {
        key: JSON.stringify(['shared', s.nodeId, s.sessionRef]),
        name: s.name,
        provider: s.providerType,
        machineKey: JSON.stringify(['shared', s.nodeId]),
        machineLabel: machineName(s.nodeId),
        projectId: assignProject(s.nodeId, source?.workspacePath, s.projectRef),
        select: () => onSelectSession?.(s),
        nodeId: s.nodeId,
        sessionId: s.sessionRef,
        updatedAt: Date.parse(source?.updatedAt ?? '') || s.lastSeenAt || 0,
        status: source?.status,
        workspacePath: source?.workspacePath,
      }
    }),
    ...localRows.map(s => {
      seenSessionIds.add(seen(s.nodeId, s.sessionId))
      return {
        key: JSON.stringify(['local', s.nodeId, s.sessionId]),
        name: s.title || 'Untitled session',
        provider: s.agentType,
        machineKey: JSON.stringify(['shared', s.nodeId]),
        machineLabel: machineName(s.nodeId) !== 'Unknown machine' ? machineName(s.nodeId) : s.nodeId,
        projectId: assignProject(s.nodeId, s.workspacePath),
        select: () => onSelectLocal?.(s.sessionId),
        nodeId: s.nodeId,
        sessionId: s.sessionId,
        updatedAt: Date.parse(s.updatedAt) || 0,
        status: s.status,
        workspacePath: s.workspacePath,
      }
    }),
    ...hostedRows.filter(s => !localIds.has(seen(s.nodeId, s.sessionId)) && !s.archived && !seenSessionIds.has(seen(s.nodeId, s.sessionId))).map(s => {
      seenSessionIds.add(seen(s.nodeId, s.sessionId))
      const directorySession: DirectorySession = {
        sessionRef: s.sessionId,
        nodeId: s.nodeId,
        name: s.title || 'Untitled session',
        providerType: s.agentType,
        projectRef: assignProject(s.nodeId, s.workspacePath),
        ownerPrincipalId: principal,
        channelIds: [],
        presence: 'unknown',
        lastSeenAt: null,
      }
      return {
        key: JSON.stringify(['hosted', s.nodeId, s.sessionId]),
        name: directorySession.name,
        provider: s.agentType,
        machineKey: JSON.stringify(['shared', s.nodeId]),
        machineLabel: machineName(s.nodeId),
        projectId: directorySession.projectRef,
        select: () => onSelectSession?.(directorySession),
        nodeId: s.nodeId,
        sessionId: s.sessionId,
        updatedAt: Date.parse(s.updatedAt) || 0,
        status: s.status,
        workspacePath: s.workspacePath,
      }
    }),
  ]
  const nodeKeys = [...new Set([...ns.map(n => JSON.stringify(['shared', n.nodeId])), ...rows.map(r => r.machineKey)])]
  const projectKeys = [...new Set([...locations.values()].map(location => location.project).concat(rows.map(r => r.projectId)))]
  const discoveryLoading = mode === 'sessions' && group === 'project' && discoveredQueries.some(query => query.isLoading)
  const hostedLoading = mode === 'sessions' && (activeHosted.some(query => query.isLoading) || discoveryLoading)
  const hostedPartial = mode === 'sessions' && (
    [...hosted, ...projectSessions].some(query => query.isSuccess && (query.data.inventoryStale || query.data.sourceComplete === false))
    || (group === 'project' && discoveredQueries.some(query => query.isSuccess && query.data.observation?.status !== 'available'))
  )
  const hostedError = mode === 'sessions' && (activeHosted.some(query => query.isError) || (group === 'project' && discoveredQueries.some(query => query.isError)))

  function machineLabel(key: string) {
    const row = rows.find(r => r.machineKey === key)
    if (row) return row.machineLabel
    const node = ns.find(n => JSON.stringify(['shared', n.nodeId]) === key)
    return node?.displayName ?? 'Unknown machine'
  }

  function sessionLeaf(row: Row) {
    return (
      <SidebarMenuItem key={row.key}>
        <SidebarMenuButton size="sm" tooltip={row.name} title={row.name} className="font-normal" isActive={selectedSession?.nodeId === row.nodeId && selectedSession?.sessionId === row.sessionId} onClick={row.select}>
          <ProviderIcon provider={row.provider} />
          <span className="truncate">{row.name}</span>
        </SidebarMenuButton>
        {row.status ? (
          <span className="pointer-events-none absolute top-1.5 right-1 flex items-center gap-1 group-data-[collapsible=icon]:hidden">
            <AgentStatusDot state={toAgentDisplayState(row.status)} title={`Last reported: ${toAgentDisplayState(row.status)}`} />
          </span>
        ) : null}
      </SidebarMenuItem>
    )
  }

  function projectFolder(project: string | null, list: Row[]) {
    return (
      <TreeFolder
        key={JSON.stringify(project)}
        name={projectName(project)}
        title={projectName(project)}
        icon={<FolderKanban />}
      >
        {list.map(sessionLeaf)}
      </TreeFolder>
    )
  }

  function machineFolder(key: string, children: ReactNode) {
    const label = machineLabel(key)
    return (
      <TreeFolder key={key} name={label} title={label} icon={<Monitor />}>
        {children}
      </TreeFolder>
    )
  }

  function machineFirstTree(key: string) {
    const all = rows.filter(r => r.machineKey === key)
    const list = recentSessions(all)
    const projectsInMachine = [...new Set(list.map(r => r.projectId))]
    return machineFolder(
      key,
      <>{projectsInMachine.map(project => projectFolder(project, list.filter(r => r.projectId === project)))}{moreSessions([{ nodeId: JSON.parse(key)[1] as string }])}</>,
    )
  }

  function projectFirstTree(project: string | null) {
    const all = rows.filter(r => r.projectId === project)
    const list = recentSessions(all)
    const machinesInProject = [...new Set(list.map(r => r.machineKey))]
    const expanded = expandedProjects.has(expansionKey(project))
    const projectLocations = [...locations.values()].filter(location => location.project === project)
    return (
      <TreeFolder
        key={expansionKey(project)}
        name={projectName(project)}
        title={projectName(project)}
        icon={<FolderKanban />}
        defaultOpen={false}
        open={expanded}
        onOpenChange={open => setExpandedProjects(previous => { const next = new Set(previous); if (open) next.add(expansionKey(project)); else next.delete(expansionKey(project)); return next })}
      >
        {expanded ? <>{machinesInProject.map(key =>
          machineFolder(
            key,
            list.filter(r => r.machineKey === key).map(sessionLeaf),
          ),
        )}
        {moreSessions(projectLocations.length ? projectLocations.map(location => ({ nodeId: location.nodeId, workspacePath: location.path, projectId: project })) : all, true)}
        </> : null}
      </TreeFolder>
    )
  }

  function moreSessions(list: (Pick<Row, 'nodeId'> & Partial<Pick<Row, 'workspacePath' | 'projectId'>>)[], project = false) {
    if (!onMoreSessions) return null
    const ids = [...new Set(list.flatMap(row => row.nodeId ? [row.nodeId] : []))]
    return ids.map(nodeId => {
      const node = ns.find(item => item.nodeId === nodeId)
      if (!node) return null
      return (
      <SidebarMenuItem key={`more:${nodeId}`}>
        <SidebarMenuButton size="sm" className="font-normal text-muted-foreground" aria-label={`More sessions on ${machineName(nodeId)}${project ? ` in ${projectName(list[0]?.projectId ?? null)}` : ''}`} onClick={() => onMoreSessions(node, project ? [...new Set(list.filter(row => row.nodeId === nodeId).map(row => row.workspacePath ?? projects.find(p => p.projectId === row.projectId)?.name ?? '—'))] : undefined)}>
          <span className="truncate">{project && ids.length > 1 ? `More · ${machineName(nodeId)}` : 'More'}</span>
          <ChevronRightIcon />
        </SidebarMenuButton>
      </SidebarMenuItem>
      )
    })
  }

  const heading = mode === 'sessions' ? 'Sessions' : 'Machines'
  const refreshing = useRef(false)
  const mounted = useRef(false)
  useEffect(() => { mounted.current = true; return () => { mounted.current = false } }, [])
  const refresh = async () => {
    if (refreshing.current) return
    refreshing.current = true
    const reads: Promise<{ isError: boolean }>[] = [nodes.refetch()]
    if (mode === 'sessions') {
      reads.push(sessions.refetch())
      if (reader) reads.push(local.refetch())
      for (const query of activeHosted) reads.push(query.refetch())
      for (const query of discoveredQueries) reads.push(query.refetch())
    }
    try { const results = await Promise.all(reads); if (mounted.current && !results.some(result => result.isError)) toast.success('Refreshed', { id: 'directory-refresh' }) }
    finally { refreshing.current = false }
  }
  const refreshRef = useRef(refresh)
  useEffect(() => { refreshRef.current = refresh })
  useEffect(() => {
    onRefreshReady?.(() => refreshRef.current())
  }, [onRefreshReady])

  const refreshButton = showRefresh ? (
    <Button variant="ghost" size="icon-xs" className="ms-auto" aria-label="Refresh" title="Refresh" onClick={refresh}>
      <RefreshCw />
    </Button>
  ) : null

  return (
    <section aria-label="Shared directory" className={dense ? 'flex min-w-0 flex-col gap-2 text-xs' : 'flex min-w-0 flex-col gap-2 text-sm'}>
      {!dense && (
        <div className="flex items-center gap-2">
          <h2 className="text-sm font-medium">{heading}</h2>
          {!showGroupingControls ? refreshButton : null}
        </div>
      )}
      {mode === 'sessions' && showGroupingControls && (
        <div className="flex items-center gap-1">
          <ToggleGroup
            type="single"
            size="sm"
            spacing={0}
            aria-label="Group shared directory"
            value={group}
            onValueChange={v => {
              if (v === 'machine' || v === 'project') setGroup(v)
            }}
          >
            <ToggleGroupItem value="machine" className="h-7 px-2 text-xs">Machine</ToggleGroupItem>
            <ToggleGroupItem value="project" className="h-7 px-2 text-xs">Project</ToggleGroupItem>
          </ToggleGroup>
          {refreshButton}
        </div>
      )}
      {(nodes.isLoading || (mode === 'sessions' && (sessions.isLoading || local.isLoading || hostedLoading))) && (
        <p role="status" className="px-2 text-xs text-muted-foreground">Loading…</p>
      )}
      {(nodes.error || (mode === 'sessions' && sessions.error)) && (
        <Alert variant="destructive">
          <AlertDescription>Shared directory unavailable.</AlertDescription>
          <AlertAction>
            <Button variant="outline" size="sm" className="h-7" onClick={() => { void nodes.refetch(); if (mode === 'sessions') void sessions.refetch() }}>Retry</Button>
          </AlertAction>
        </Alert>
      )}
      {mode === 'sessions' && local.error && (
        <Alert variant="destructive">
          <AlertDescription>Local sessions unavailable.</AlertDescription>
          <AlertAction>
            <Button variant="outline" size="sm" className="h-7" onClick={() => void local.refetch()}>Retry local</Button>
          </AlertAction>
        </Alert>
      )}
      {mode === 'sessions' && hostedError && (
        <Alert variant="destructive">
          <AlertDescription>Discovered sessions unavailable.</AlertDescription>
          <AlertAction>
            <Button variant="outline" size="sm" className="h-7" onClick={() => { for (const query of activeHosted) void query.refetch(); if (group === 'project') for (const query of discoveredQueries) void query.refetch() }}>Retry</Button>
          </AlertAction>
        </Alert>
      )}
      {mode === 'sessions' && ((local.data && !local.error && (local.data.inventoryStale || local.data.sourceComplete === false)) || hostedPartial) && (
        <p className="px-2 text-xs text-muted-foreground">Partial inventory</p>
      )}
      {mode === 'machines' && !nodes.error && !nodes.isLoading && !ns.length && (
        <Empty className="border-0 p-2">
          <EmptyHeader>
            <EmptyTitle className="text-sm">No machines.</EmptyTitle>
          </EmptyHeader>
        </Empty>
      )}
      {mode === 'sessions' && !nodes.error && !sessions.error && !nodes.isLoading && !sessions.isLoading && !hostedLoading && !hostedError && !local.error && (!reader || (local.isSuccess && !local.data.inventoryStale && local.data.sourceComplete === true)) && !hostedPartial && !rows.length && (group !== 'project' || (!projectKeys.length && !ownNodes.length)) && (
        <Empty className="border-0 p-2">
          <EmptyHeader>
            <EmptyTitle className="text-sm">No sessions.</EmptyTitle>
          </EmptyHeader>
        </Empty>
      )}
      {mode === 'machines' ? (
        <SidebarMenu>
          {ns.map(node => (
            <SidebarMenuItem key={node.nodeId}>
              <SidebarMenuButton
                size="sm"
                tooltip={node.displayName}
                title={node.displayName}
                aria-label={node.displayName}
                className="font-normal"
                onClick={() => onSelectNode?.(node)}
              >
                <Monitor />
                <span className="min-w-0 flex-1 truncate">{node.displayName}</span>
                {node.presence === 'recent' || node.presence === 'stale' ? (
                  <span className="shrink-0 text-[0.6875rem] text-muted-foreground">
                    {node.presence === 'recent' ? 'Recent' : 'Stale'}
                  </span>
                ) : null}
              </SidebarMenuButton>
            </SidebarMenuItem>
          ))}
        </SidebarMenu>
      ) : (
        <SidebarMenu>
          {group === 'machine' ? nodeKeys.map(machineFirstTree) : projectKeys.map(projectFirstTree)}
          {group === 'project' && onMoreSessions ? ownNodes.map(node => (
            <SidebarMenuItem key={`all:${node.nodeId}`}>
              <SidebarMenuButton size="sm" className="font-normal text-muted-foreground" aria-label={`All sessions on ${node.displayName}`} onClick={() => onMoreSessions(node)}>
                <Monitor />
                <span className="truncate">All sessions · {node.displayName}</span>
                <ChevronRightIcon />
              </SidebarMenuButton>
            </SidebarMenuItem>
          )) : null}
        </SidebarMenu>
      )}
    </section>
  )
}
