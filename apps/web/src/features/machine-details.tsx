import { useEffect, useRef, useState, type ReactNode } from 'react'
import { Alert, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { Skeleton } from '@/components/ui/skeleton'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import {
  FlushCardGrid,
  GridCard,
  MetricStack,
  MetricBar,
  TabsInCard,
} from '@/components/ui'
import {
  MachineReadError,
  type DiscoveredProject,
  type MachineInventory,
  type MachineObservation,
  type MachineProjects,
  type MachineReader,
  type MachineUsage,
  type ProviderUsage,
  type LocalSession,
} from '@/data/machine-read'
import { decodeHeaderFilter, type MachinePageQuery, type MachinePageTab } from '@/data/machine-page-query'
import { subscribeMachineUsageLive } from '@/data/machine-usage-live'
import { formatAgentStatusLabel, toAgentDisplayState } from '@/data/agent-status'
import { MachineSessionsTable, sessionArchiveQuery, type MachineSessionsFilters } from '@/features/machine-sessions-table'
import { ProviderIcon } from '@/features/provider-icon'

type Result<T> = { state: 'loading' } | { state: 'error'; error: unknown } | { state: 'ready'; value: T }

export type MachineDetailsProps = {
  reader: MachineReader
  displayName: string
  presence?: 'recent' | 'stale' | 'unknown'
  /** When set, Machine page opens a live usage WS (hosted). */
  live?: { tenantId: string; nodeId: string }
  pageQuery?: MachinePageQuery
  onPageQueryChange?: (next: MachinePageQuery) => void
  onSelectSession: (nodeId: string, sessionId: string) => void
  onSelectProject?: (projectIdHint: string) => void
  projectAction?: (project: DiscoveredProject) => ReactNode
}

/** The reader must be an explicit node connection; tenant directory data uses a separate view. */
export function MachineDetails(props: MachineDetailsProps) {
  return <MachineDetailsContent key={props.reader.scopeKey} {...props} />
}

function MachineDetailsContent({
  reader,
  displayName,
  presence,
  live,
  pageQuery,
  onPageQueryChange,
  onSelectSession,
  onSelectProject,
  projectAction,
}: MachineDetailsProps) {
  const [usage, setUsage] = useState<Result<MachineUsage>>({ state: 'loading' })
  const [projects, setProjects] = useState<Result<MachineProjects>>({ state: 'loading' })
  const [projectsRefresh, setProjectsRefresh] = useState(0)
  const [inventory, setInventory] = useState<{ queryKey: string; result: Result<MachineInventory> }>()
  const [refresh, setRefresh] = useState(0)
  const [loadingMore, setLoadingMore] = useState(false)
  const [pageError, setPageError] = useState<unknown>()
  const pageController = useRef<AbortController | null>(null)
  const generation = useRef(0)

  const initialTab: MachinePageTab =
    pageQuery?.mtab === 'sessions' || pageQuery?.mtab === 'projects' ? pageQuery.mtab : 'usage'
  const [tab, setTabState] = useState<MachinePageTab>(initialTab)
  const [sessionFilters, setSessionFiltersState] = useState<MachineSessionsFilters>({
    agent: pageQuery?.magent,
    project: pageQuery?.mproject,
    status: pageQuery?.mstatus,
    q: pageQuery?.mq,
    sort: pageQuery?.msort,
    dir: pageQuery?.mdir,
    cols: pageQuery?.mcols,
  })
  const archive = sessionArchiveQuery(sessionFilters.status)
  const projectPaths = decodeHeaderFilter(sessionFilters.project)
  const workspacePath = reader.workspaceFiltering && projectPaths.length === 1 && (projectPaths[0].startsWith('/') || /^[A-Za-z]:[\\/]/.test(projectPaths[0])) ? projectPaths[0] : undefined
  const inventoryKey = JSON.stringify([archive, workspacePath])
  const sessions: Result<MachineInventory> = inventory?.queryKey === inventoryKey ? inventory.result : { state: 'loading' }

  const routeKey = JSON.stringify([pageQuery?.mtab, pageQuery?.magent, pageQuery?.mproject, pageQuery?.mstatus, pageQuery?.mq, pageQuery?.msort, pageQuery?.mdir, pageQuery?.mcols, Boolean(pageQuery), Boolean(onPageQueryChange)])
  const [previousRoute, setPreviousRoute] = useState(routeKey)
  // Reconcile a changed URL before committing its view; local controls remain
  // responsive while their parent writes the next URL.
  if (previousRoute !== routeKey) {
    setPreviousRoute(routeKey)
    if (pageQuery?.mtab || (pageQuery && onPageQueryChange)) setTabState(initialTab)
    if (pageQuery && onPageQueryChange) setSessionFiltersState({ agent: pageQuery.magent, project: pageQuery.mproject, status: pageQuery.mstatus, q: pageQuery.mq, sort: pageQuery.msort, dir: pageQuery.mdir, cols: pageQuery.mcols })
  }

  function setTab(next: MachinePageTab) {
    setTabState(next)
    onPageQueryChange?.({
      ...pageQuery,
      mtab: next === 'usage' ? undefined : next,
    })
  }

  function setSessionFilters(next: MachineSessionsFilters) {
    setTabState('sessions')
    setSessionFiltersState(next)
    onPageQueryChange?.({
      ...pageQuery,
      mtab: 'sessions',
      magent: next.agent,
      mproject: next.project,
      mstatus: next.status,
      mq: next.q,
      msort: next.sort,
      mdir: next.dir,
      mcols: next.cols,
    })
  }

  const liveSnapshot = useRef(false)

  useEffect(() => {
    const controller = new AbortController()
    let current = true
    liveSnapshot.current = false
    reader.usage(false, controller.signal).then(
      value => { if (current && !liveSnapshot.current) setUsage({ state: 'ready', value }) },
      error => { if (current) setUsage({ state: 'error', error }) },
    )
    return () => { current = false; controller.abort() }
  }, [reader])

  const liveTenant = live?.tenantId
  const liveNode = live?.nodeId
  useEffect(() => {
    if (!liveTenant || !liveNode) return
    const controller = new AbortController()
    const unsubscribe = subscribeMachineUsageLive(liveTenant, liveNode, {
      onSnapshot: value => { liveSnapshot.current = true; setUsage({ state: 'ready', value }) },
      onClose: () => {
        setUsage(previous => previous.state === 'ready'
          ? { state: 'ready', value: { ...previous.value, transportStale: true } }
          : previous)
        reader.usage(false, controller.signal).then(value => {
          if (!controller.signal.aborted) setUsage({ state: 'ready', value })
        }, () => {})
      },
      onError: () => setUsage(previous => previous.state === 'ready'
        ? { state: 'ready', value: { ...previous.value, transportStale: true } }
        : previous),
    })
    return () => { controller.abort(); unsubscribe() }
  }, [liveTenant, liveNode, reader])

  useEffect(() => {
    if (!reader.projects) return
    const controller = new AbortController()
    let current = true
    reader.projects(controller.signal).then(
      value => { if (current) setProjects({ state: 'ready', value }) },
      error => { if (current) setProjects({ state: 'error', error }) },
    )
    return () => { current = false; controller.abort() }
  }, [reader, projectsRefresh])

  useEffect(() => {
    const controller = new AbortController()
    let current = true
    const epoch = generation.current
    reader.sessions(controller.signal, { archived: archive, limit: 100, ...(workspacePath ? { workspacePath } : {}) }).then(
      value => {
        if (!current || epoch !== generation.current) return
        setPageError(undefined)
        setLoadingMore(false)
        setInventory({ queryKey: inventoryKey, result: { state: 'ready', value } })
      },
      error => { if (current && epoch === generation.current) setInventory({ queryKey: inventoryKey, result: { state: 'error', error } }) },
    )
    return () => { current = false; controller.abort(); pageController.current?.abort() }
  }, [reader, archive, workspacePath, inventoryKey, refresh])

  function resetInventory() {
    generation.current++
    pageController.current?.abort()
    setInventory(undefined)
    setPageError(undefined)
    setLoadingMore(false)
    setRefresh(n => n + 1)
  }

  async function loadMore() {
    if (sessions.state !== 'ready' || !sessions.value.nextCursor || loadingMore) return
    const previous = sessions.value
    const controller = new AbortController()
    pageController.current = controller
    setLoadingMore(true)
    setPageError(undefined)
    try {
      const page = await reader.sessions(controller.signal, { archived: archive, limit: 100, ...(workspacePath ? { workspacePath } : {}), cursor: previous.nextCursor! })
      if (controller.signal.aborted) return
      const ids = new Set(previous.sessions.map(s => s.sessionId))
      if (
        !page.snapshotId
        || page.snapshotId !== previous.snapshotId
        || page.asOf !== previous.asOf
        || page.sourceComplete !== previous.sourceComplete
        || page.transportTruncated !== previous.transportTruncated
        || page.snapshotRows !== previous.snapshotRows
        || page.inventoryStale !== previous.inventoryStale
        || JSON.stringify(page.observation) !== JSON.stringify(previous.observation)
        || JSON.stringify(page.staleProviders) !== JSON.stringify(previous.staleProviders)
        || page.nextCursor === previous.nextCursor
        || page.sessions.some(s => ids.has(s.sessionId))
      ) {
        throw new MachineReadError('invalid-response', 'Invalid inventory page')
      }
      setInventory({ queryKey: inventoryKey, result: { state: 'ready', value: { ...page, sessions: [...previous.sessions, ...page.sessions] } } })
    } catch (error) {
      if (!controller.signal.aborted) setPageError(error)
    } finally {
      if (!controller.signal.aborted) setLoadingMore(false)
    }
  }

  const usageValue = usage.state === 'ready' ? usage.value : undefined
  const inventoryValue = sessions.state === 'ready' ? sessions.value : undefined
  const projectsValue = projects.state === 'ready' ? projects.value : undefined
  const displayProjects = projectsValue?.projects ?? []
  const usageSessions = inventoryValue?.sessions ?? []

  return (
    <section
      className={cnHard(
        'flex min-w-0 flex-col gap-0',
        '[&_[data-slot=button]]:rounded-none',
        '[&_[data-slot=input]]:rounded-none',
      )}
      aria-label={displayName}
    >
      <Tabs
        value={tab}
        variant="flush"
        onValueChange={value => {
          if (value === 'usage' || value === 'sessions' || value === 'projects') setTab(value)
        }}
      >
        <FlushCardGrid>
          <MachinePoster
            displayName={displayName}
            presence={presence}
            usage={usageValue}
            usageState={usage}
            header={
            <TabsList variant="in-card">
              <TabsTrigger value="usage">Usage</TabsTrigger>
              <TabsTrigger value="sessions">Sessions</TabsTrigger>
              {reader.projects ? <TabsTrigger value="projects">Projects</TabsTrigger> : null}
            </TabsList>
          }>
            {tab === 'usage' ? (
              <ResultView result={usage} framed>
                {value => (
                  <UsageAgents
                    usage={value}
                    sessions={usageSessions}
                    onMore={agent => {
                      setSessionFilters({ ...sessionFilters, agent })
                    }}
                    onSelectSession={onSelectSession}
                  />
                )}
              </ResultView>
            ) : null}

            {tab === 'sessions' ? (
                <ResultView result={sessions} framed>
                  {value => (
                    <SessionsPanel
                      value={value}
                      projects={displayProjects}
                      sessionFilters={sessionFilters}
                      setSessionFilters={setSessionFilters}
                      onSelectSession={onSelectSession}
                      onSelectProject={onSelectProject}
                      resetInventory={resetInventory}
                      pageError={pageError}
                      loadingMore={loadingMore}
                      loadMore={() => void loadMore()}
                    />
                  )}
                </ResultView>
            ) : null}

            {tab === 'projects' && reader.projects ? (
              <ResultView result={projects} framed>
                {value => (
                  <Projects
                    value={value}
                    action={projectAction}
                    onRefresh={() => { setProjects({ state: 'loading' }); setProjectsRefresh(n => n + 1) }}
                  />
                )}
              </ResultView>
            ) : null}
          </MachinePoster>
        </FlushCardGrid>
      </Tabs>
    </section>
  )
}

function cnHard(...parts: Array<string | false | undefined>): string {
  return parts.filter(Boolean).join(' ')
}

function SessionsPanel({
  value,
  projects,
  sessionFilters,
  setSessionFilters,
  onSelectSession,
  onSelectProject,
  resetInventory,
  pageError,
  loadingMore,
  loadMore,
}: {
  value: MachineInventory
  projects: DiscoveredProject[]
  sessionFilters: MachineSessionsFilters
  setSessionFilters: (next: MachineSessionsFilters) => void
  onSelectSession: (nodeId: string, sessionId: string) => void
  onSelectProject?: (projectIdHint: string) => void
  resetInventory: () => void
  pageError: unknown
  loadingMore: boolean
  loadMore: () => void
}) {
  const label = inventoryLabel(value)
  return (
    <>
      <GridCard span={2} className="overflow-x-auto">
        <div className="flex flex-wrap items-center justify-between gap-2 px-4 py-1 sm:px-6">
          {label ? (
            <span className="text-muted-foreground text-xs">{label}</span>
          ) : null}
          <Button shape="square" className="ms-auto" size="sm" variant="ghost" onClick={resetInventory}>Refresh</Button>
        </div>
        <MachineSessionsTable
          sessions={value.sessions}
          projects={projects}
          filters={sessionFilters}
          onFiltersChange={setSessionFilters}
          onSelectSession={onSelectSession}
          onSelectProject={onSelectProject}
          suppressEmpty={Boolean(label)}
          tableOnly
        />
      </GridCard>
      {pageError ? (
        <GridCard span={2} className="p-3">
          <Alert variant="destructive">
            <AlertTitle>
              {pageError instanceof MachineReadError && pageError.kind === 'snapshot-expired' ? 'Expired' : 'Unavailable'}
            </AlertTitle>
          </Alert>
        </GridCard>
      ) : null}
      {value.nextCursor && !pageError ? (
        <GridCard span={2} className="p-3">
          <Button shape="square" variant="outline" disabled={loadingMore} onClick={loadMore}>
            {loadingMore ? 'Loading' : 'Load more'}
          </Button>
        </GridCard>
      ) : null}
    </>
  )
}

function MachinePoster({
  displayName,
  presence,
  usage,
  usageState,
  header,
  children,
}: {
  displayName: string
  presence?: 'recent' | 'stale' | 'unknown'
  usage?: MachineUsage
  usageState: Result<MachineUsage>
  header: ReactNode
  children: ReactNode
}) {
  const observation = usage?.systemMetrics?.observation ?? usage?.observation
  const m = observation?.status === 'unavailable' ? undefined : usage?.systemMetrics
  const hostState = (usage?.transportStale || presence === 'stale' ? 'Stale' : quality(observation)) ?? (usage?.reachable === false ? 'Unavailable' : undefined)
  const presenceLabel = presence === 'recent' ? 'Connected' : presence === 'stale' ? 'Stale' : presence === 'unknown' ? 'Unknown' : undefined
  const statusBits = [presenceLabel, hostState].filter(Boolean)

  const cpu = m?.cpuPercent
  const gpu = m?.gpuPercent
  const memory = ratioPercent(m?.memoryUsedBytes, m?.memoryTotalBytes, m?.memoryPercent)
  const disk = ratioPercent(m?.diskUsedBytes, m?.diskTotalBytes, m?.diskPercent)

  const rows = [
    { label: 'CPU', percent: cpu, display: percentDisplay(cpu) },
    { label: 'GPU', percent: gpu, display: percentDisplay(gpu) },
    {
      label: 'RAM',
      percent: memory,
      display: m?.memoryUsedBytes !== undefined && m.memoryTotalBytes !== undefined
        ? `${bytes(m.memoryUsedBytes)} / ${bytes(m.memoryTotalBytes)}`
        : percentDisplay(memory),
    },
    {
      label: 'ROM',
      percent: disk,
      display: m?.diskUsedBytes !== undefined && m.diskTotalBytes !== undefined
        ? `${bytes(m.diskUsedBytes)} / ${bytes(m.diskTotalBytes)}`
        : percentDisplay(disk),
    },
  ]

  return (
    <TabsInCard variant="hero" header={header} metrics={<MetricStack rows={rows} />} title={<>
          <p className="text-muted-foreground text-xs uppercase tracking-[0.2em]">Machine</p>
          <h1 className="text-4xl font-semibold tracking-tight sm:text-5xl md:text-6xl">{displayName}</h1>
          {statusBits.length ? (
            <p className="text-muted-foreground text-sm">{statusBits.join(' · ')}</p>
          ) : null}
          {usageState.state === 'loading' ? <Skeleton className="h-4 w-24" aria-label="Loading" /> : null}
          {usageState.state === 'error' ? <p className="text-destructive text-sm">Unavailable</p> : null}
      </>}>
      {children}
    </TabsInCard>
  )
}

function UsageAgents({
  usage,
  sessions,
  onMore,
  onSelectSession,
}: {
  usage: MachineUsage
  sessions: LocalSession[]
  onMore: (agent: string) => void
  onSelectSession: (nodeId: string, sessionId: string) => void
}) {
  const providers = usage.providers.filter(p => p.installed || p.windows.length > 0 || p.sessionCount)
  if (!providers.length) {
    return (
      <GridCard span={2} className="p-6">
        <Empty>
          <EmptyHeader>
            <EmptyTitle>None</EmptyTitle>
          </EmptyHeader>
        </Empty>
      </GridCard>
    )
  }
  return (
    <>
      {providers.map(provider => {
        const agentKey = provider.provider ?? provider.name
        const latest = sessions
          .filter(s => s.agentType.toLowerCase() === agentKey.toLowerCase() || s.agentType.toLowerCase() === provider.id.toLowerCase())
          .slice()
          .sort((a, b) => Date.parse(b.updatedAt) - Date.parse(a.updatedAt))
          .slice(0, 3)
        return (
          <GridCard key={provider.id} className="flex flex-col gap-3 p-4">
            <div className="flex items-center gap-2">
              <ProviderIcon provider={provider.provider ?? provider.name} />
              <h2 className="min-w-0 truncate text-sm font-medium">{provider.name}</h2>
              <Button shape="square" className={cnHard('ms-auto')} size="sm" variant="ghost" onClick={() => onMore(agentKey)}>More</Button>
            </div>
            <ProviderQuota provider={provider} />
            {latest.length ? (
              <ul className="border-border flex flex-col gap-1 border-t pt-2">
                {latest.map(session => (
                  <li key={session.sessionId} className="flex items-center gap-2 text-xs">
                    <span className="text-muted-foreground shrink-0">{formatAgentStatusLabel(toAgentDisplayState(session.status))}</span>
                    <Button
                      variant="link"
                      size="xs"
                      className="min-w-0 shrink justify-start"
                      onClick={() => onSelectSession(session.nodeId, session.sessionId)}
                    >
                      <span className="truncate">{session.title || 'Untitled'}</span>
                    </Button>
                  </li>
                ))}
              </ul>
            ) : (
              <p className="text-muted-foreground border-border border-t pt-2 text-xs">—</p>
            )}
          </GridCard>
        )
      })}
    </>
  )
}

function ProviderQuota({ provider }: { provider: ProviderUsage }) {
  const bits = [provider.plan, provider.balance, provider.accountLabel].filter(Boolean)
  const windows = provider.windows
  return (
    <div className="flex flex-col gap-2">
      {bits.length ? <p className="text-muted-foreground text-xs">{bits.join(' · ')}</p> : null}
      {provider.tokensUsed != null ? (
        <p className="text-xs tabular-nums">Tokens {provider.tokensUsed.toLocaleString()}</p>
      ) : null}
      {provider.sessionCount != null ? (
        <p className="text-xs tabular-nums">Sessions {provider.sessionCount}</p>
      ) : null}
      {windows.length ? windows.map(item => {
        const label = [item.label, item.sharedPool].filter(Boolean).join(' · ')
        const display = item.display ?? (item.unlimited ? '∞' : percentDisplay(item.usedPercent))
        const value = item.unlimited ? undefined : item.usedPercent
        return (
          <MetricBar variant="quota" key={label} label={label} display={display} percent={value} resetsAt={item.resetsAt} end={false} />
        )
      }) : null}
      {!windows.length ? (
        <p className="text-muted-foreground text-xs">— · {provider.observation?.reason === "partial_session_tokens_not_account_quota" ? "No quota source" : provider.error ?? "Quota unavailable"}</p>
      ) : null}
    </div>
  )
}

function Projects({
  value,
  action,
  onRefresh,
}: {
  value: MachineProjects
  action?: (project: DiscoveredProject) => ReactNode
  onRefresh: () => void
}) {
  const q = quality(value.observation)
  const state = q === 'Unavailable' ? 'Unavailable' : q === 'Stale' ? 'Stale' : q === 'Partial' ? 'Partial' : undefined
  return (
    <>
      <GridCard span={2} className="flex items-center gap-2 p-3">
        {state ? <span className="text-muted-foreground text-xs">{state}</span> : null}
        <Button shape="square" className={cnHard('ms-auto')} variant="ghost" size="sm" onClick={onRefresh}>Refresh</Button>
      </GridCard>
      {value.projects.length ? (
        <GridCard span={2} className="overflow-x-auto">
          <Table variant="hard">
            <TableHeader>
              <TableRow className="hover:bg-transparent border-0">
                <TableHead className={cnHard('ps-4 sm:ps-6')}>Project</TableHead>
                <TableHead>Remote</TableHead>
                <TableHead>Branch</TableHead>
                <TableHead className={cnHard('text-end')}>Sessions</TableHead>
                {action ? <TableHead className={cnHard('pe-4 sm:pe-6')} /> : null}
              </TableRow>
            </TableHeader>
            <TableBody>
              {value.projects.map(project => (
                <TableRow key={project.path}>
                  <TableCell className={cnHard('max-w-64 ps-4 sm:ps-6')}>
                    <div className="truncate font-medium" title={project.path}>{project.name}</div>
                    <div className="text-muted-foreground truncate text-xs" title={project.path}>{project.path}</div>
                  </TableCell>
                  <TableCell className={cnHard('text-muted-foreground max-w-56 truncate')} title={project.remoteUrl}>
                    {project.remoteKey ?? '—'}
                  </TableCell>
                  <TableCell>
                    {project.kind === 'worktree' ? `${project.branch ?? '—'} · worktree` : project.branch ?? '—'}
                  </TableCell>
                  <TableCell className="text-end tabular-nums">{project.sessionCount}</TableCell>
                  {action ? <TableCell className={cnHard('pe-4 text-end sm:pe-6')}>{action(project)}</TableCell> : null}
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </GridCard>
      ) : state ? null : (
        <GridCard span={2} className="p-6">
          <Empty>
            <EmptyHeader>
              <EmptyTitle>None</EmptyTitle>
            </EmptyHeader>
          </Empty>
        </GridCard>
      )}
    </>
  )
}

function ResultView<T>({
  result,
  children,
  framed = false,
}: {
  result: Result<T>
  children: (value: T) => ReactNode
  /** When true, loading/error states render as full-width flush cards. */
  framed?: boolean
}) {
  if (result.state === 'loading') {
    const skeleton = <Skeleton className="h-24 w-full" aria-label="Loading" />
    return framed ? <GridCard span={2} className="p-4">{skeleton}</GridCard> : skeleton
  }
  if (result.state === 'error') {
    const kind = result.error instanceof MachineReadError ? result.error.kind : 'http'
    const title = ({
      unauthorized: 'Sign in required',
      forbidden: 'Access denied',
      unsupported: 'Not supported',
      offline: 'Unavailable',
      'invalid-response': 'Unavailable',
      'snapshot-expired': 'Unavailable',
      http: 'Unavailable',
    } as const)[kind]
    const empty = (
      <Empty>
        <EmptyHeader>
          <EmptyTitle>{title}</EmptyTitle>
        </EmptyHeader>
      </Empty>
    )
    return framed ? <GridCard span={2} className="p-6">{empty}</GridCard> : empty
  }
  return children(result.value)
}

function quality(observation?: MachineObservation): string | undefined {
  if (!observation) return 'Quality unknown'
  return ({ available: undefined, partial: 'Partial', stale: 'Stale', unavailable: 'Unavailable' } as const)[observation.status]
}

function bytes(value: number): string {
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB']
  let n = value
  let i = 0
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024
    i++
  }
  return `${new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 }).format(n)} ${units[i]}`
}

function ratioPercent(used?: number, total?: number, fallback?: number): number | undefined {
  if (fallback !== undefined) return fallback
  if (used === undefined || total === undefined || total <= 0) return undefined
  return Math.min(100, (used / total) * 100)
}

function percentDisplay(value?: number): string {
  return value == null || !Number.isFinite(value) ? '—' : `${Math.round(value)}%`
}

function inventoryLabel(value: MachineInventory): string | undefined {
  const q = quality(value.observation)
  const state = q === 'Unavailable' ? 'Unavailable'
    : value.transportStale || value.inventoryStale || q === 'Stale' ? 'Stale'
      : q === 'Partial' || value.sourceComplete === false ? 'Partial' : undefined
  const count = value.totalSessions !== undefined ? `Showing ${value.sessions.length} of ${value.totalSessions}`
    : value.nextCursor && value.snapshotRows !== undefined ? `Showing ${value.sessions.length} of ${value.snapshotRows} collected` : undefined
  return [state, value.transportTruncated ? 'Truncated' : undefined, count].filter(Boolean).join(' · ') || undefined
}
