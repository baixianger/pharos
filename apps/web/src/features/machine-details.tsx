import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { Cpu } from 'lucide-react'
import { useEffect, useRef, useState, type ReactNode } from 'react'
import { ChartResult } from '@/components/chart-result'
import { Alert, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { Skeleton } from '@/components/ui/skeleton'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { MachineReadError, type DiscoveredProject, type InventoryQuery, type MachineInventory, type MachineObservation, type MachineProjects, type MachineReader, type MachineUsage } from '@/data/machine-read'
import { formatAgentStatusLabel, toAgentDisplayState } from '@/data/agent-status'
import { ProviderIcon } from '@/features/provider-icon'

type Result<T> = { state: 'loading' } | { state: 'error'; error: unknown } | { state: 'ready'; value: T }
export type MachineDetailsProps = { reader: MachineReader; displayName: string; onSelectSession: (nodeId: string, sessionId: string) => void; projectAction?: (project: DiscoveredProject) => ReactNode }

/** The reader must be an explicit node connection; tenant directory data uses a separate view. */
export function MachineDetails(props: MachineDetailsProps) {
  return <MachineDetailsContent key={props.reader.scopeKey} {...props} />
}
function MachineDetailsContent({ reader, displayName, onSelectSession, projectAction }: MachineDetailsProps) {
  const [usage, setUsage] = useState<Result<MachineUsage>>({ state: 'loading' })
  const [projects, setProjects] = useState<Result<MachineProjects>>({ state: 'loading' })
  const [projectsRefresh, setProjectsRefresh] = useState(0)
  const [sessions, setSessions] = useState<Result<MachineInventory>>({ state: 'loading' })
  const [archive, setArchive] = useState<InventoryQuery['archived']>('include')
  const [refresh, setRefresh] = useState(0)
  const [loadingMore, setLoadingMore] = useState(false)
  const [pageError, setPageError] = useState<unknown>()
  const pageController = useRef<AbortController | null>(null)
  const generation = useRef(0)
  useEffect(() => {
    const controller = new AbortController(); let current = true
    reader.usage(false, controller.signal).then(value => { if (current) setUsage({ state: 'ready', value }) }, error => { if (current) setUsage({ state: 'error', error }) })
    return () => { current = false; controller.abort() }
  }, [reader])
  useEffect(() => {
    if (!reader.projects) return
    const controller = new AbortController(); let current = true
    reader.projects(controller.signal).then(value => { if (current) setProjects({ state: 'ready', value }) }, error => { if (current) setProjects({ state: 'error', error }) })
    return () => { current = false; controller.abort() }
  }, [reader, projectsRefresh])
  useEffect(() => {
    const controller = new AbortController(); let current = true; const epoch = generation.current
    reader.sessions(controller.signal, { archived: archive, limit: 100 }).then(value => { if (current && epoch === generation.current) setSessions({ state: 'ready', value }) }, error => { if (current && epoch === generation.current) setSessions({ state: 'error', error }) })
    return () => { current = false; controller.abort(); pageController.current?.abort() }
  }, [reader, archive, refresh])
  function resetInventory(nextArchive?: InventoryQuery['archived']) {
    generation.current++; pageController.current?.abort(); setSessions({ state: 'loading' }); setPageError(undefined); setLoadingMore(false)
    if (nextArchive && nextArchive !== archive) setArchive(nextArchive)
    else setRefresh(n => n + 1)
  }
  async function loadMore() {
    if (sessions.state !== 'ready' || !sessions.value.nextCursor || loadingMore) return
    const previous = sessions.value; const controller = new AbortController(); pageController.current = controller
    setLoadingMore(true); setPageError(undefined)
    try {
      const page = await reader.sessions(controller.signal, { archived: archive, limit: 100, cursor: previous.nextCursor! })
      if (controller.signal.aborted) return
      const ids = new Set(previous.sessions.map(s => s.sessionId))
      if (!page.snapshotId || page.snapshotId !== previous.snapshotId || page.asOf !== previous.asOf || page.sourceComplete !== previous.sourceComplete || page.inventoryStale !== previous.inventoryStale || JSON.stringify(page.observation) !== JSON.stringify(previous.observation) || JSON.stringify(page.staleProviders) !== JSON.stringify(previous.staleProviders) || page.nextCursor === previous.nextCursor || page.sessions.some(s => ids.has(s.sessionId))) throw new MachineReadError('invalid-response', 'Invalid inventory page')
      setSessions({ state: 'ready', value: { ...page, sessions: [...previous.sessions, ...page.sessions] } })
    } catch (error) { if (!controller.signal.aborted) setPageError(error) }
    finally { if (!controller.signal.aborted) setLoadingMore(false) }
  }
  return <section className="flex min-w-0 flex-col gap-4" aria-label={displayName}>
    <Tabs defaultValue="usage"><TabsList><TabsTrigger value="usage">Usage</TabsTrigger><TabsTrigger value="sessions">Sessions</TabsTrigger>{reader.projects ? <TabsTrigger value="projects">Projects</TabsTrigger> : null}</TabsList>
      <TabsContent value="usage"><ResultView result={usage}>{value => <Usage value={value} />}</ResultView></TabsContent>
      <TabsContent value="sessions"><ResultView result={sessions}>{value => <Sessions value={value} archive={archive} onArchiveChange={resetInventory} onRefresh={() => resetInventory()} onSelectSession={onSelectSession} onLoadMore={loadMore} loadingMore={loadingMore} pageError={pageError} />}</ResultView></TabsContent>
      {reader.projects ? <TabsContent value="projects"><ResultView result={projects}>{value => <Projects value={value} action={projectAction} onRefresh={() => { setProjects({ state: 'loading' }); setProjectsRefresh(n => n + 1) }} />}</ResultView></TabsContent> : null}
    </Tabs>
  </section>
}
function Projects({ value, action, onRefresh }: { value: MachineProjects; action?: (project: DiscoveredProject) => ReactNode; onRefresh: () => void }) {
  const q = quality(value.observation)
  const state = q === 'Unavailable' ? 'Unavailable' : q === 'Stale' ? 'Stale' : q === 'Partial' ? 'Partial' : undefined
  return (
    <div className="flex flex-col gap-3">
      <div className="flex items-center gap-2">
        {state ? <span className="text-muted-foreground text-xs">{state}</span> : null}
        <Button className="ms-auto" variant="ghost" size="sm" onClick={onRefresh}>Refresh</Button>
      </div>
      {value.projects.length ? (
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>Project</TableHead>
              <TableHead>Remote</TableHead>
              <TableHead>Branch</TableHead>
              <TableHead className="text-right">Sessions</TableHead>
              {action ? <TableHead /> : null}
            </TableRow>
          </TableHeader>
          <TableBody>
            {value.projects.map(project => (
              <TableRow key={project.path}>
                <TableCell className="max-w-64">
                  <div className="truncate font-medium" title={project.path}>{project.name}</div>
                  <div className="text-muted-foreground truncate text-xs" title={project.path}>{project.path}</div>
                </TableCell>
                <TableCell className="text-muted-foreground max-w-56 truncate text-xs" title={project.remoteUrl}>{project.remoteKey ?? '—'}</TableCell>
                <TableCell className="text-xs">{project.kind === 'worktree' ? `${project.branch ?? '—'} · worktree` : project.branch ?? '—'}</TableCell>
                <TableCell className="text-right tabular-nums">{project.sessionCount}</TableCell>
                {action ? <TableCell className="text-right">{action(project)}</TableCell> : null}
              </TableRow>
            ))}
          </TableBody>
        </Table>
      ) : state ? null : (
        <Empty>
          <EmptyHeader>
            <EmptyTitle>None</EmptyTitle>
          </EmptyHeader>
        </Empty>
      )}
    </div>
  )
}
function ResultView<T>({ result, children }: { result: Result<T>; children: (value: T) => ReactNode }) {
  if (result.state === 'loading') return <Skeleton className="h-24 w-full" aria-label="Loading" />
  if (result.state === 'error') {
    const kind = result.error instanceof MachineReadError ? result.error.kind : 'http'
    const title = ({ unauthorized: 'Sign in required', forbidden: 'Access denied', unsupported: 'Not supported', offline: 'Unavailable', 'invalid-response': 'Unavailable', 'snapshot-expired': 'Unavailable', http: 'Unavailable' } as const)[kind]
    return <Empty><EmptyHeader><EmptyTitle>{title}</EmptyTitle></EmptyHeader></Empty>
  }
  return children(result.value)
}
function quality(observation?: MachineObservation): string | undefined {
  if (!observation) return 'Quality unknown'
  return ({ available: undefined, partial: 'Partial', stale: 'Stale', unavailable: 'Unavailable' } as const)[observation.status]
}
function when(date?: string): string | undefined { return date ? new Date(date).toLocaleString() : undefined }
function bytes(value: number): string { const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB']; let n = value, i = 0; while (n >= 1024 && i < units.length - 1) { n /= 1024; i++ } return `${new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 }).format(n)} ${units[i]}` }
function ratioPercent(used?: number, total?: number, fallback?: number): number | undefined {
  if (fallback !== undefined) return fallback
  if (used === undefined || total === undefined || total <= 0) return undefined
  return Math.min(100, (used / total) * 100)
}
function percentDisplay(value?: number): string {
  return value == null || !Number.isFinite(value) ? '—' : `${Math.round(value)}%`
}
function Usage({ value }: { value: MachineUsage }) {
  const observation = value.systemMetrics?.observation ?? value.observation
  const m = observation?.status === 'unavailable' ? undefined : value.systemMetrics
  const state = quality(observation)
  const sampled = when(value.systemMetrics?.sampledAt ?? observation?.sampledAt)
  const cpu = m?.cpuPercent
  const gpu = m?.gpuPercent
  const memory = ratioPercent(m?.memoryUsedBytes, m?.memoryTotalBytes, m?.memoryPercent)
  const disk = ratioPercent(m?.diskUsedBytes, m?.diskTotalBytes, m?.diskPercent)
  const memoryCaption = m?.memoryUsedBytes !== undefined && m.memoryTotalBytes !== undefined ? `${bytes(m.memoryUsedBytes)} / ${bytes(m.memoryTotalBytes)}` : percentDisplay(memory)
  const diskCaption = m?.diskUsedBytes !== undefined && m.diskTotalBytes !== undefined ? `${bytes(m.diskUsedBytes)} / ${bytes(m.diskTotalBytes)}` : percentDisplay(disk)
  return (
    <div className="flex max-w-md flex-col gap-4">
      <ChartResult
        title="Host"
        icon={<Cpu />}
        kind="columns"
        meta={[state, sampled].filter(Boolean).join(' · ') || undefined}
        rows={[
          { label: 'CPU', value: cpu, display: percentDisplay(cpu) },
          { label: 'GPU', value: gpu, display: percentDisplay(gpu) },
          { label: 'Memory', value: memory, display: memoryCaption, chartLabel: percentDisplay(memory) },
          { label: 'Disk', value: disk, display: diskCaption, chartLabel: percentDisplay(disk) },
        ]}
      />
      {(() => {
        // Account quota cards only — skip discovery stubs with empty windows.
        const quotas = value.providers.filter(provider => provider.windows.length > 0 || Boolean(provider.balance))
        if (!quotas.length) {
          return (
            <Empty>
              <EmptyHeader>
                <EmptyTitle>None</EmptyTitle>
              </EmptyHeader>
            </Empty>
          )
        }
        return quotas.map(provider => {
          const bits = [provider.plan, provider.balance, provider.accountLabel].filter(Boolean)
          return (
            <ChartResult
              key={provider.id}
              title={provider.name}
              icon={<ProviderIcon provider={provider.provider ?? provider.name} />}
              kind="bars"
              meta={bits.join(' · ') || undefined}
              rows={provider.windows.map(item => {
                const label = [item.label, item.sharedPool].filter(Boolean).join(' · ')
                return {
                  label,
                  value: item.unlimited ? 100 : item.usedPercent,
                  display: item.display ?? (item.unlimited ? '∞' : percentDisplay(item.usedPercent)),
                }
              })}
            />
          )
        })
      })()}
    </div>
  )
}
function inventoryLabel(value: MachineInventory): string | undefined {
  const q = quality(value.observation)
  if (q === 'Unavailable') return 'Unavailable'
  if (q === 'Partial' || value.sourceComplete === false) return 'Partial'
  if (value.inventoryStale || q === 'Stale') return 'Stale'
  return undefined
}
function Sessions({
  value,
  archive,
  onArchiveChange,
  onRefresh,
  onSelectSession,
  onLoadMore,
  loadingMore,
  pageError,
}: {
  value: MachineInventory
  archive: InventoryQuery['archived']
  onArchiveChange: (next: InventoryQuery['archived']) => void
  onRefresh: () => void
  onSelectSession: MachineDetailsProps['onSelectSession']
  onLoadMore: () => void
  loadingMore: boolean
  pageError: unknown
}) {
  const state = inventoryLabel(value)
  const asOf = when(value.asOf ?? value.observation?.sampledAt)
  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-center gap-2">
        <ToggleGroup
          type="single"
          size="sm"
          value={archive}
          variant="outline"
          aria-label="Archive"
          onValueChange={next => {
            if (next === 'include' || next === 'hide' || next === 'only') onArchiveChange(next)
          }}
        >
          <ToggleGroupItem value="include">All</ToggleGroupItem>
          <ToggleGroupItem value="hide">Active</ToggleGroupItem>
          <ToggleGroupItem value="only">Archived</ToggleGroupItem>
        </ToggleGroup>
        <Button size="sm" variant="ghost" onClick={onRefresh}>Refresh</Button>
        {state ? <span className="text-muted-foreground text-xs">{state}{asOf ? ` · ${asOf}` : ''}</span> : asOf ? <span className="text-muted-foreground text-xs">{asOf}</span> : null}
      </div>
      {value.sessions.length ? (
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>Session</TableHead>
              <TableHead>Provider</TableHead>
              <TableHead>Status</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {value.sessions.map(session => (
              <TableRow key={JSON.stringify([session.nodeId, session.sessionId])}>
                <TableCell>
                  <Button variant="link" onClick={() => onSelectSession(session.nodeId, session.sessionId)}>
                    {session.title || 'Untitled session'}
                  </Button>
                </TableCell>
                <TableCell>{session.agentType}</TableCell>
                <TableCell>
                  {formatAgentStatusLabel(toAgentDisplayState(session.status))}
                  {session.inventoryStale ? ' · stale' : ''}
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      ) : state ? null : (
        <Empty>
          <EmptyHeader>
            <EmptyTitle>None</EmptyTitle>
          </EmptyHeader>
        </Empty>
      )}
      {Boolean(pageError) && (
        <Alert variant="destructive">
          <AlertTitle>
            {pageError instanceof MachineReadError && pageError.kind === 'snapshot-expired'
              ? 'Expired'
              : 'Unavailable'}
          </AlertTitle>
        </Alert>
      )}
      {value.nextCursor && !pageError && (
        <Button variant="outline" disabled={loadingMore} onClick={onLoadMore}>
          {loadingMore ? 'Loading' : 'Load more'}
        </Button>
      )}
    </div>
  )
}
