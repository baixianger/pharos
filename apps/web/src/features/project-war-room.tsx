import { useMemo, useState } from 'react'
import { useQueries, useQuery } from '@tanstack/react-query'
import { Plus } from 'lucide-react'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { Field, FieldGroup, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Separator } from '@/components/ui/separator'
import { Skeleton } from '@/components/ui/skeleton'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import {
  Trace,
  TraceCollapsible,
  TraceCollapsibleContent,
  TraceCollapsibleTrigger,
  TraceDescription,
  TraceIcon,
  TraceLine,
  TraceTitle,
} from '@/components/ui/trace'
import { createHostedClient } from '@/data/hosted-collaboration'
import { createHostedDirectoryClient } from '@/data/hosted-directory'
import { createHostWorktreeClient } from '@/data/host-worktrees'
import { reviewableTasks } from '@/data/human-board'
import { createHumanRequestsClient } from '@/data/human-requests'
import { createOwnerMachineReader, readAllOwnerSessions, type OwnerConnection } from '@/data/machine-read'
import { createNativeHumanClient } from '@/data/native-human'
import type { ProjectRecovery } from '@/features/project-registration'
import { ProjectRegistration } from '@/features/project-registration'
import { ProviderIcon } from '@/features/provider-icon'
import type { TenantProject } from '@/data/project-registry'

const fetchNow: typeof fetch = (input, init) => globalThis.fetch(input, init)
const hostedDirectoryClient = createHostedDirectoryClient(fetchNow)
const hostWorktreeClient = createHostWorktreeClient(fetchNow)
const hostedClient = createHostedClient(fetchNow)
const nativeHumanClient = createNativeHumanClient(fetchNow)
const humanRequestsClient = createHumanRequestsClient(fetchNow)

function matchesProjectLocation(project: TenantProject, machineId: string, workspacePath?: string): boolean {
  if (!workspacePath) return false
  return project.locations.some(location => location.hostId === machineId && location.path === workspacePath)
}

function shortCommit(value?: string) {
  return value?.slice(0, 8)
}

type View = 'overview' | 'sessions' | 'git'

export function ProjectWarRoom({
  scope,
  project,
  allProjects,
  tenantId,
  principalId,
  revision,
  owner,
  ownerScope,
  recovery,
  onRecoveryChange,
  onIntentChange,
  onAccessLost,
  onProjectsChanged,
  onOpenThread,
}: {
  scope: { principalId: string; tenantId: string }
  project?: TenantProject
  allProjects: TenantProject[]
  tenantId: string
  principalId: string
  revision: number | string
  owner?: OwnerConnection
  ownerScope?: string
  recovery?: ProjectRecovery
  onRecoveryChange?: (value: ProjectRecovery | null) => void
  onIntentChange?: (locked: boolean) => void
  onAccessLost?: (kind: 'unauthorized' | 'forbidden') => void
  onProjectsChanged?: () => void
  onOpenThread?: (channelId: string, threadId: string) => void
}) {
  const [view, setView] = useState<View>('overview')
  const [settingsOpen, setSettingsOpen] = useState(false)
  const [prefillAttach, setPrefillAttach] = useState<{ hostId: string; path: string } | null>(null)
  const [remoteDraft, setRemoteDraft] = useState('')
  const [remoteError, setRemoteError] = useState<string | null>(null)

  const ownerReader = useMemo(() => (owner ? createOwnerMachineReader(owner) : null), [owner])
  const nodes = useQuery({
    queryKey: ['project-war-room-nodes', principalId, tenantId, revision],
    enabled: Boolean(project),
    retry: false,
    queryFn: ({ signal }) => hostedDirectoryClient.nodes(tenantId, signal),
  })
  const sessions = useQuery({
    queryKey: ['project-war-room-sessions', principalId, tenantId, revision],
    enabled: Boolean(project),
    retry: false,
    queryFn: ({ signal }) => hostedDirectoryClient.sessions(tenantId, signal),
  })
  const localSessions = useQuery({
    queryKey: ['project-war-room-local-sessions', ownerScope, ownerReader?.scopeKey],
    enabled: Boolean(project && ownerReader && ownerScope),
    retry: false,
    queryFn: ({ signal }) => readAllOwnerSessions(ownerReader!, signal),
  })

  const matchedHostedSessions = !project || !sessions.data
    ? []
    : sessions.data.filter(session => session.projectRef === project.projectId)
  const relatedChannelIds = [...new Set(matchedHostedSessions.flatMap(session => session.channelIds))].sort()

  const ownerLocations = !project || !owner
    ? []
    : project.locations.filter(location => location.hostId === owner.hostId)
  const worktreeQueries = useQueries({
    queries: ownerLocations.map(location => ({
      queryKey: ['project-war-room-worktrees', owner?.endpoint, owner?.hostId, owner?.authorizationRevision, location.path],
      enabled: Boolean(project && owner),
      retry: false,
      queryFn: ({ signal }: { signal: AbortSignal }) => hostWorktreeClient.list(owner!, signal, location.path),
    })),
  })

  const taskQueries = useQueries({
    queries: relatedChannelIds.map(channelId => ({
      queryKey: ['project-war-room-tasks', principalId, tenantId, revision, channelId],
      enabled: Boolean(project),
      retry: false,
      queryFn: ({ signal }: { signal: AbortSignal }) => hostedClient.tasks(tenantId, channelId, signal),
    })),
  })
  const nativeQueries = useQueries({
    queries: relatedChannelIds.map(channelId => ({
      queryKey: ['project-war-room-native', principalId, tenantId, revision, channelId],
      enabled: Boolean(project),
      retry: false,
      queryFn: ({ signal }: { signal: AbortSignal }) => nativeHumanClient.list(tenantId, channelId, signal),
    })),
  })
  const requestQueries = useQueries({
    queries: relatedChannelIds.map(channelId => ({
      queryKey: ['project-war-room-human-requests', principalId, tenantId, revision, channelId],
      enabled: Boolean(project),
      retry: false,
      queryFn: ({ signal }: { signal: AbortSignal }) => humanRequestsClient.list(tenantId, channelId, undefined, signal),
    })),
  })

  if (!project) {
    return (
      <div className="flex max-w-4xl flex-col gap-4 text-sm">
        <Empty>
          <EmptyHeader>
            <EmptyTitle>Select a project</EmptyTitle>
          </EmptyHeader>
        </Empty>
        <ProjectRegistration
          showHeading={false}
          scope={scope}
          recovery={recovery}
          onRecoveryChange={onRecoveryChange}
          onIntentChange={onIntentChange}
          onAccessLost={onAccessLost}
          onProjectsChanged={onProjectsChanged}
        />
      </div>
    )
  }

  const matchedLocalSessions = !localSessions.data
    ? []
    : localSessions.data.sessions.filter(session => matchesProjectLocation(project, session.machineId, session.workspacePath))
  const machineById = new Map((nodes.data ?? []).map(node => [node.nodeId, node]))
  const machineIds = [...new Set([
    ...project.locations.map(location => location.hostId),
    ...matchedHostedSessions.map(session => session.nodeId),
    ...matchedLocalSessions.map(session => session.machineId),
  ])]

  const discoveredWorktrees = new Map<string, { machineId: string; path: string; branch?: string; commit?: string; baseCommit?: string; repositoryRoot?: string; status: 'attached' | 'claimed' | 'candidate'; claimedBy?: string }>()
  worktreeQueries.forEach(query => {
    for (const worktree of query.data ?? []) {
      if (discoveredWorktrees.has(worktree.path)) continue
      const attachedProject = allProjects.find(item =>
        item.locations.some(location => location.hostId === owner?.hostId && location.path === worktree.path),
      )
      const status = attachedProject?.projectId === project.projectId
        ? 'attached'
        : attachedProject
          ? 'claimed'
          : 'candidate'
      discoveredWorktrees.set(worktree.path, {
        machineId: owner?.hostId ?? 'owner',
        path: worktree.path,
        branch: worktree.branch,
        commit: worktree.commit,
        baseCommit: worktree.baseCommit,
        repositoryRoot: worktree.repositoryRoot,
        status,
        claimedBy: attachedProject?.name,
      })
    }
  })
  const projectWorktrees = [...discoveredWorktrees.values()]
  const worktreesLoading = worktreeQueries.some(query => query.isLoading)
  const worktreesFailed = worktreeQueries.some(query => query.isError)
  const machines = machineIds.map(machineId => {
    const hostedCount = matchedHostedSessions.filter(session => session.nodeId === machineId).length
    const localCount = matchedLocalSessions.filter(session => session.machineId === machineId).length
    const locationCount = project.locations.filter(location => location.hostId === machineId).length
    return {
      machineId,
      displayName: machineById.get(machineId)?.displayName ?? machineId,
      presence: machineById.get(machineId)?.presence ?? (machineId === owner?.hostId ? 'owner' : 'unknown'),
      hostedCount,
      localCount,
      locationCount,
    }
  })

  const approvalItems = relatedChannelIds.flatMap((channelId, index) => {
    const tasks = taskQueries[index]
    const natives = nativeQueries[index]
    const requests = requestQueries[index]
    const taskItems = tasks?.isSuccess
      ? reviewableTasks(tasks.data).map(task => ({
          key: JSON.stringify(['task', channelId, task.threadId, task.revision]),
          channelId,
          kind: 'Review',
          title: task.objective,
          threadId: task.threadId as string | undefined,
        }))
      : []
    const nativeItems = natives?.isSuccess
      ? natives.data.map(item => ({
          key: JSON.stringify(['native', channelId, item.kind, item.interactionId, item.revision]),
          channelId,
          kind: item.kind === 'approval' ? 'Native' : 'Question',
          title: item.interactionId,
          threadId: undefined as string | undefined,
        }))
      : []
    const requestItems = requests?.isSuccess
      ? requests.data
          .filter(item => item.state === 'pending')
          .map(item => ({
            key: JSON.stringify(['request', channelId, item.id, item.revision]),
            channelId,
            kind: item.kind === 'approval' ? 'Approval' : item.kind === 'choice' ? 'Choice' : 'Ask',
            title: item.question,
            threadId: item.threadId as string | undefined,
          }))
      : []
    return [...taskItems, ...nativeItems, ...requestItems]
  })
  const approvalsLoading = relatedChannelIds.some((_, index) =>
    taskQueries[index]?.isLoading || nativeQueries[index]?.isLoading || requestQueries[index]?.isLoading,
  )

  const attachKey = JSON.stringify([project.projectId, prefillAttach?.hostId, prefillAttach?.path])
  const gitRows = machineIds.flatMap(machineId => {
    const locationPaths = project.locations
      .filter(location => location.hostId === machineId)
      .map(location => location.path)
    if (machineId === owner?.hostId && projectWorktrees.length) {
      return projectWorktrees.map(row => ({ ...row, machineId }))
    }
    return locationPaths.map(path => ({
      machineId,
      path,
      branch: undefined as string | undefined,
      commit: undefined as string | undefined,
      baseCommit: undefined as string | undefined,
      repositoryRoot: undefined as string | undefined,
      status: 'attached' as const,
      claimedBy: undefined as string | undefined,
    }))
  })
  const commitGroups = new Map<string, string[]>()
  for (const row of gitRows) {
    if (!row.commit) continue
    const key = row.baseCommit && row.baseCommit !== row.commit
      ? `${row.baseCommit}->${row.commit}`
      : row.commit
    commitGroups.set(key, [...(commitGroups.get(key) ?? []), row.machineId])
  }

  function openAttach(hostId: string, path: string) {
    setPrefillAttach({ hostId, path })
    setSettingsOpen(true)
  }

  function addRemote() {
    const value = remoteDraft.trim()
    if (!value) return
    setRemoteError('Unavailable')
  }

  return (
    <div className="flex max-w-5xl flex-col gap-4 text-sm">
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <h1 className="font-heading text-base font-medium truncate">{project.name}</h1>
        </div>
        <Button
          size="sm"
          variant="outline"
          aria-label="Add Source"
          onClick={() => setSettingsOpen(true)}
          className="gap-1.5"
        >
          <Plus />
          Add Source
        </Button>
      </div>

      <Tabs value={view} onValueChange={value => {
        if (value === 'overview' || value === 'sessions' || value === 'git') setView(value)
      }} className="gap-3">
        <TabsList variant="line" aria-label="Project view">
          <TabsTrigger value="overview">Overview</TabsTrigger>
          <TabsTrigger value="sessions">Sessions</TabsTrigger>
          <TabsTrigger value="git">Git</TabsTrigger>
        </TabsList>
      </Tabs>

      {view === 'overview' ? (
        <div className="flex flex-col gap-5">
          <section className="flex flex-col gap-2">
            <h2 className="font-heading text-sm font-medium">Approvals</h2>
            {approvalsLoading ? <Skeleton className="h-10 w-full" /> : null}
            {!approvalsLoading && !approvalItems.length ? (
              <Empty>
                <EmptyHeader>
                  <EmptyTitle>None</EmptyTitle>
                </EmptyHeader>
              </Empty>
            ) : null}
            {approvalItems.map(item => (
              <div key={item.key} className="flex items-center justify-between gap-2 py-1.5">
                <div className="min-w-0">
                  <p className="truncate font-medium">{item.title}</p>
                  <p className="text-xs text-muted-foreground">{item.kind} · {item.channelId}</p>
                </div>
                {item.threadId && onOpenThread ? (
                  <Button size="sm" variant="outline" onClick={() => onOpenThread(item.channelId, item.threadId!)}>
                    Open
                  </Button>
                ) : (
                  <Badge variant="outline">{item.kind}</Badge>
                )}
              </div>
            ))}
          </section>

          <Separator />
          <section className="flex flex-col gap-2">
            <h2 className="font-heading text-sm font-medium">Machines</h2>
            {!machines.length ? (
              <Empty>
                <EmptyHeader>
                  <EmptyTitle>None</EmptyTitle>
                </EmptyHeader>
              </Empty>
            ) : null}
            {machines.map(machine => (
              <div key={machine.machineId} className="flex items-center justify-between gap-2 py-1.5">
                <div className="min-w-0">
                  <p className="truncate font-medium">{machine.displayName}</p>
                  <p className="text-xs text-muted-foreground">
                    {[machine.locationCount && `${machine.locationCount} path`, (machine.hostedCount + machine.localCount) && `${machine.hostedCount + machine.localCount} session`].filter(Boolean).join(' · ') || '—'}
                  </p>
                </div>
                <Badge variant="outline">{machine.presence}</Badge>
              </div>
            ))}
          </section>

          <Separator />
          <section className="flex flex-col gap-2">
            <h2 className="font-heading text-sm font-medium">Channel</h2>
            {relatedChannelIds.length ? (
              <div className="flex flex-wrap gap-1.5">
                {relatedChannelIds.map(channelId => (
                  <Badge key={channelId} variant="secondary">{channelId}</Badge>
                ))}
              </div>
            ) : (
              <Empty>
                <EmptyHeader>
                  <EmptyTitle>None</EmptyTitle>
                </EmptyHeader>
              </Empty>
            )}
          </section>
        </div>
      ) : view === 'sessions' ? (
        <section className="flex flex-col gap-2">
          <h2 className="font-heading text-sm font-medium">Sessions</h2>
          {sessions.isLoading || localSessions.isLoading ? <Skeleton className="h-10 w-full" /> : null}
          {!sessions.isLoading && !localSessions.isLoading && !matchedHostedSessions.length && !matchedLocalSessions.length ? (
            <Empty>
              <EmptyHeader>
                <EmptyTitle>None</EmptyTitle>
              </EmptyHeader>
            </Empty>
          ) : null}
          {matchedHostedSessions.map(session => (
            <div key={JSON.stringify(['hosted', session.nodeId, session.sessionRef])} className="flex items-center justify-between gap-2 py-1.5">
              <div className="flex min-w-0 items-center gap-2">
                <ProviderIcon provider={session.providerType} />
                <div className="min-w-0">
                  <p className="truncate font-medium">{session.name}</p>
                  <p className="text-xs text-muted-foreground">{machineById.get(session.nodeId)?.displayName ?? session.nodeId}</p>
                </div>
              </div>
              <Badge variant="outline">{session.presence}</Badge>
            </div>
          ))}
          {matchedLocalSessions.map(session => (
            <div key={JSON.stringify(['local', session.machineId, session.sessionId])} className="flex items-center justify-between gap-2 py-1.5">
              <div className="flex min-w-0 items-center gap-2">
                <ProviderIcon provider={session.agentType} />
                <div className="min-w-0">
                  <p className="truncate font-medium">{session.title || session.sessionId}</p>
                  <p className="text-xs text-muted-foreground">{session.machineId}</p>
                </div>
              </div>
              <Badge variant="outline">{session.status}</Badge>
            </div>
          ))}
        </section>
      ) : (
        <div className="flex flex-col gap-3">
          {owner && worktreesLoading ? <Skeleton className="h-16 w-full" /> : null}
          {owner && worktreesFailed ? (
            <Empty>
              <EmptyHeader>
                <EmptyTitle>Unavailable</EmptyTitle>
              </EmptyHeader>
            </Empty>
          ) : null}
          {owner && !worktreesLoading && !machineIds.length && !projectWorktrees.length ? (
            <Empty>
              <EmptyHeader>
                <EmptyTitle>None</EmptyTitle>
              </EmptyHeader>
            </Empty>
          ) : null}
          {commitGroups.size ? (
            <div className="flex flex-wrap gap-1.5">
              {[...commitGroups.entries()].map(([commitKey, machines]) => (
                <Badge key={commitKey} variant="outline">
                  {machines.length} · {commitKey.replace('->', ' / ')}
                </Badge>
              ))}
            </div>
          ) : null}
          <Trace>
            {machineIds.map(machineId => {
              const node = machineById.get(machineId)
              const laneRows = gitRows.filter(row => row.machineId === machineId)
              const laneLabel = machineId === owner?.hostId ? 'owner' : 'peer'
              return (
                <TraceCollapsible key={machineId} defaultOpen>
                  <TraceCollapsibleTrigger>
                    <TraceLine>
                      <TraceTitle>{node?.displayName ?? machineId}</TraceTitle>
                      <TraceDescription>{laneRows.length} · {laneLabel}</TraceDescription>
                    </TraceLine>
                  </TraceCollapsibleTrigger>
                  <TraceCollapsibleContent>
                    {!laneRows.length ? <p className="text-xs text-muted-foreground">—</p> : null}
                    {laneRows.map(row => (
                      <div key={row.path} className="flex items-start justify-between gap-2 py-1">
                        <TraceLine>
                          <TraceIcon />
                          <div className="min-w-0">
                            <TraceTitle className="break-all">{row.path}</TraceTitle>
                            <p className="text-xs text-muted-foreground">
                              {[row.branch, shortCommit(row.commit)].filter(Boolean).join(' · ') || '—'}
                            </p>
                            {row.baseCommit && row.baseCommit !== row.commit ? (
                              <p className="text-xs text-muted-foreground">base {shortCommit(row.baseCommit)}</p>
                            ) : null}
                          </div>
                        </TraceLine>
                        <div className="flex shrink-0 flex-col items-end gap-1">
                          <Badge variant={row.status === 'attached' ? 'default' : 'outline'}>
                            {row.status === 'attached' ? 'Attached' : row.status === 'claimed' ? row.claimedBy ?? 'Claimed' : 'Candidate'}
                          </Badge>
                          {row.status === 'candidate' && owner ? (
                            <Button size="sm" variant="outline" onClick={() => openAttach(owner.hostId, row.path)}>
                              Attach
                            </Button>
                          ) : null}
                        </div>
                      </div>
                    ))}
                  </TraceCollapsibleContent>
                </TraceCollapsible>
              )
            })}
          </Trace>
        </div>
      )}

      <Dialog open={settingsOpen} onOpenChange={open => {
        setSettingsOpen(open)
        if (!open) setPrefillAttach(null)
      }}>
        <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>Add Source</DialogTitle>
            <DialogDescription className="sr-only">Project sources</DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-5 text-sm">
            <section className="flex flex-col gap-2">
              <h3 className="font-heading text-sm font-medium">Machine</h3>
              {owner ? (
                <p className="text-xs text-muted-foreground">{owner.hostId}</p>
              ) : (
                <p className="text-xs text-muted-foreground">None</p>
              )}
            </section>
            <Separator />
            <section className="flex flex-col gap-2">
              <h3 className="font-heading text-sm font-medium">Directory</h3>
              <ProjectRegistration
                key={attachKey}
                showHeading={false}
                scope={scope}
                recovery={recovery}
                onRecoveryChange={onRecoveryChange}
                onIntentChange={onIntentChange}
                onAccessLost={onAccessLost}
                onProjectsChanged={onProjectsChanged}
                prefill={prefillAttach
                  ? { kind: 'attach', projectId: project.projectId, hostId: prefillAttach.hostId, path: prefillAttach.path }
                  : { kind: 'attach', projectId: project.projectId }}
              />
            </section>
            <Separator />
            <section className="flex flex-col gap-2">
              <h3 className="font-heading text-sm font-medium">Resource</h3>
              <FieldGroup className="gap-2">
                <Field>
                  <FieldLabel htmlFor="project-remote-url">URL</FieldLabel>
                  <Input
                    id="project-remote-url"
                    value={remoteDraft}
                    onChange={event => {
                      setRemoteDraft(event.target.value)
                      setRemoteError(null)
                    }}
                    placeholder="git@host:org/repo.git"
                  />
                </Field>
                <Button size="sm" variant="outline" className="self-start" onClick={addRemote}>
                  Add
                </Button>
              </FieldGroup>
              {remoteError ? <p className="text-xs text-destructive">{remoteError}</p> : null}
            </section>
          </div>
        </DialogContent>
      </Dialog>
    </div>
  )
}
