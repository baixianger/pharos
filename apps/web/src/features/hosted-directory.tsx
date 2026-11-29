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
import { HostedAgentStatusDot } from '@/features/agent-status-dot'
import { SessionContextRing } from '@/features/session-context-ring'
import { Button } from '@/components/ui/button'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import {
  createHostedMachineReader,
  createOwnerMachineReader,
  readAllOwnerSessions,
  type LocalSession,
  type OwnerConnection,
} from '@/data/machine-read'
import { createHostedDirectoryClient, type DirectoryNode, type DirectorySession } from '@/data/hosted-directory'
import { projectGroupKey, projectGroupLabel, remoteIndex, type DiscoveredByNode } from '@/data/project-discovery'

const SIDEBAR_SESSION_LIMIT = 200

function recentSessions(sessions: LocalSession[], limit = SIDEBAR_SESSION_LIMIT): LocalSession[] {
  return [...sessions]
    .sort((a, b) => {
      const left = Date.parse(a.updatedAt)
      const right = Date.parse(b.updatedAt)
      return (Number.isFinite(right) ? right : 0) - (Number.isFinite(left) ? left : 0)
    })
    .slice(0, limit)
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
  children,
}: {
  name: string
  title?: string
  icon: ReactNode
  defaultOpen?: boolean
  children: ReactNode
}) {
  return (
    <SidebarMenuItem>
      <Collapsible
        defaultOpen={defaultOpen}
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
}: Props) {
  const [uncontrolledGroup, setUncontrolledGroup] = useState<DirectoryGroup>('machine')
  const group = groupProp ?? uncontrolledGroup
  const setGroup = (next: DirectoryGroup) => {
    if (groupProp === undefined) setUncontrolledGroup(next)
    onGroupChange?.(next)
  }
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
      queryKey: ['hosted-session-navigation', tenant, node.nodeId, revision],
      enabled: mode === 'sessions',
      queryFn: ({ signal }: { signal: AbortSignal }) =>
        readAllOwnerSessions(createHostedMachineReader(tenant, node.nodeId), signal),
      retry: false as const,
    })),
  })
  const discoveredQueries = useQueries({
    queries: ownNodes.map(node => ({
      queryKey: ['hosted-discovered-projects', tenant, node.nodeId, revision],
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
  const localRows = mode === 'sessions' && !local.error ? local.data?.sessions ?? [] : []
  const hostedRows = mode === 'sessions'
    ? hosted.flatMap(query => (query.isSuccess ? query.data.sessions : []))
    : []
  const assignProject = (nodeId: string, workspacePath?: string, projectRef?: string | null): string | null =>
    projectRef ?? projectGroupKey(projects, discovered, remotes, nodeId, workspacePath)
  const projectName = (id: string | null) => projectGroupLabel(projects, id)
  const machineName = (id: string) => ns.find(n => n.nodeId === id)?.displayName ?? 'Unknown machine'
  // Session IDs are only unique per machine.
  const seenSessionIds = new Set<string>()
  const seen = (nodeId: string, sessionId: string) => JSON.stringify([nodeId, sessionId])
  const rows: Row[] = [
    ...ss.map(s => {
      seenSessionIds.add(seen(s.nodeId, s.sessionRef))
      return {
        key: JSON.stringify(['shared', s.nodeId, s.sessionRef]),
        name: s.name,
        provider: s.providerType,
        machineKey: JSON.stringify(['shared', s.nodeId]),
        machineLabel: machineName(s.nodeId),
        projectId: assignProject(s.nodeId, undefined, s.projectRef),
        select: () => onSelectSession?.(s),
        nodeId: s.nodeId,
        sessionId: s.sessionRef,
      }
    }),
    ...localRows.map(s => {
      seenSessionIds.add(seen(s.nodeId, s.sessionId))
      return {
        key: JSON.stringify(['local', s.nodeId, s.sessionId]),
        name: s.title || 'Untitled session',
        provider: s.agentType,
        machineKey: JSON.stringify(['local', s.nodeId]),
        machineLabel: machineName(s.nodeId) !== 'Unknown machine' ? machineName(s.nodeId) : s.nodeId,
        projectId: assignProject(s.nodeId, s.workspacePath),
        select: () => onSelectLocal?.(s.sessionId),
        nodeId: s.nodeId,
        sessionId: s.sessionId,
      }
    }),
    ...recentSessions(hostedRows.filter(s => !seenSessionIds.has(seen(s.nodeId, s.sessionId)))).map(s => {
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
      }
    }),
  ]
  const nodeKeys = [...new Set([...ns.map(n => JSON.stringify(['shared', n.nodeId])), ...rows.map(r => r.machineKey)])]
  const projectKeys = [...new Set(rows.map(r => r.projectId))]
  const hostedLoading = mode === 'sessions' && hosted.some(query => query.isLoading)
  const hostedPartial = mode === 'sessions' && hosted.some(query =>
    query.isSuccess && (query.data.inventoryStale || query.data.sourceComplete === false),
  )
  const hostedError = mode === 'sessions' && hosted.some(query => query.isError)

  function machineLabel(key: string) {
    const row = rows.find(r => r.machineKey === key)
    if (row) return row.machineLabel
    const node = ns.find(n => JSON.stringify(['shared', n.nodeId]) === key)
    return node?.displayName ?? 'Unknown machine'
  }

  function sessionLeaf(row: Row) {
    return (
      <SidebarMenuItem key={row.key}>
        <SidebarMenuButton size="sm" tooltip={row.name} title={row.name} className="font-normal" onClick={row.select}>
          <ProviderIcon provider={row.provider} />
          <span className="truncate">{row.name}</span>
        </SidebarMenuButton>
        {mode === 'sessions' && row.nodeId && row.sessionId ? (
          <span className="pointer-events-none absolute top-1.5 right-1 flex items-center gap-1 group-data-[collapsible=icon]:hidden">
            <HostedAgentStatusDot tenant={tenant} nodeId={row.nodeId} sessionId={row.sessionId} />
            <SessionContextRing tenant={tenant} nodeId={row.nodeId} sessionId={row.sessionId} />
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
    const list = rows.filter(r => r.machineKey === key)
    const projectsInMachine = [...new Set(list.map(r => r.projectId))]
    return machineFolder(
      key,
      projectsInMachine.map(project => projectFolder(project, list.filter(r => r.projectId === project))),
    )
  }

  function projectFirstTree(project: string | null) {
    const list = rows.filter(r => r.projectId === project)
    const machinesInProject = [...new Set(list.map(r => r.machineKey))]
    return (
      <TreeFolder
        key={JSON.stringify(project)}
        name={projectName(project)}
        title={projectName(project)}
        icon={<FolderKanban />}
      >
        {machinesInProject.map(key =>
          machineFolder(
            key,
            list.filter(r => r.machineKey === key).map(sessionLeaf),
          ),
        )}
      </TreeFolder>
    )
  }

  const heading = mode === 'sessions' ? 'Sessions' : 'Machines'
  const refresh = () => {
    void nodes.refetch()
    if (mode === 'sessions') {
      void sessions.refetch()
      if (reader) void local.refetch()
      for (const query of hosted) void query.refetch()
    }
  }
  const refreshRef = useRef(refresh)
  refreshRef.current = refresh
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
            <Button variant="outline" size="sm" className="h-7" onClick={() => { for (const query of hosted) void query.refetch() }}>Retry</Button>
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
      {mode === 'sessions' && !nodes.error && !sessions.error && !nodes.isLoading && !sessions.isLoading && !hostedLoading && !hostedError && !local.error && (!reader || (local.isSuccess && !local.data.inventoryStale && local.data.sourceComplete === true)) && !hostedPartial && !rows.length && (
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
        </SidebarMenu>
      )}
    </section>
  )
}
