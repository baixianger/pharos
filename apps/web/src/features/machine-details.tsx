import { useEffect, useRef, useState, type ReactNode } from 'react'
import { Alert, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { Skeleton } from '@/components/ui/skeleton'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import {
  MachineReadError,
  type DiscoveredProject,
  type InventoryQuery,
  type MachineInventory,
  type MachineObservation,
  type MachineProjects,
  type MachineReader,
  type MachineUsage,
  type ProviderUsage,
  type LocalSession,
} from '@/data/machine-read'
import type { MachinePageQuery, MachinePageTab } from '@/data/machine-page-query'
import { subscribeMachineUsageLive } from '@/data/machine-usage-live'
import { formatAgentStatusLabel, toAgentDisplayState } from '@/data/agent-status'
import { MachineCard, MachineCardGrid, MachineFrame } from '@/features/machine-frame'
import { MachineMetricStack } from '@/features/machine-metric-stack'
import { MachineSessionsTable, type MachineSessionsFilters } from '@/features/machine-sessions-table'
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
  const [sessions, setSessions] = useState<Result<MachineInventory>>({ state: 'loading' })
  const [archive, setArchive] = useState<InventoryQuery['archived']>('include')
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

  useEffect(() => {
    if (pageQuery?.mtab === 'sessions' || pageQuery?.mtab === 'projects' || pageQuery?.mtab === 'usage') {
      setTabState(pageQuery.mtab === 'usage' ? 'usage' : pageQuery.mtab)
    } else if (pageQuery && pageQuery.mtab === undefined && onPageQueryChange) {
      setTabState('usage')
    }
  }, [pageQuery?.mtab, onPageQueryChange])

  useEffect(() => {
    if (!onPageQueryChange || !pageQuery) return
    setSessionFiltersState({
      agent: pageQuery.magent,
      project: pageQuery.mproject,
      status: pageQuery.mstatus,
      q: pageQuery.mq,
      sort: pageQuery.msort,
      dir: pageQuery.mdir,
      cols: pageQuery.mcols,
    })
  }, [onPageQueryChange, pageQuery?.magent, pageQuery?.mproject, pageQuery?.mstatus, pageQuery?.mq, pageQuery?.msort, pageQuery?.mdir, pageQuery?.mcols])

  function setTab(next: MachinePageTab) {
    setTabState(next)
    onPageQueryChange?.({ ...pageQuery, mtab: next === 'usage' ? undefined : next })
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

  useEffect(() => {
    const controller = new AbortController()
    let current = true
    reader.usage(false, controller.signal).then(
      value => { if (current) setUsage({ state: 'ready', value }) },
      error => { if (current) setUsage({ state: 'error', error }) },
    )
    return () => { current = false; controller.abort() }
  }, [reader])

  useEffect(() => {
    if (!live) return
    return subscribeMachineUsageLive(live.tenantId, live.nodeId, {
      onSnapshot: value => setUsage({ state: 'ready', value }),
    })
  }, [live?.tenantId, live?.nodeId])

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
    reader.sessions(controller.signal, { archived: archive, limit: 100 }).then(
      value => { if (current && epoch === generation.current) setSessions({ state: 'ready', value }) },
      error => { if (current && epoch === generation.current) setSessions({ state: 'error', error }) },
    )
    return () => { current = false; controller.abort(); pageController.current?.abort() }
  }, [reader, archive, refresh])

  function resetInventory(nextArchive?: InventoryQuery['archived']) {
    generation.current++
    pageController.current?.abort()
    setSessions({ state: 'loading' })
    setPageError(undefined)
    setLoadingMore(false)
    if (nextArchive && nextArchive !== archive) setArchive(nextArchive)
    else setRefresh(n => n + 1)
  }

  async function loadMore() {
    if (sessions.state !== 'ready' || !sessions.value.nextCursor || loadingMore) return
    const previous = sessions.value
    const controller = new AbortController()
    pageController.current = controller
    setLoadingMore(true)
    setPageError(undefined)
    try {
      const page = await reader.sessions(controller.signal, { archived: archive, limit: 100, cursor: previous.nextCursor! })
      if (controller.signal.aborted) return
      const ids = new Set(previous.sessions.map(s => s.sessionId))
      if (
        !page.snapshotId
        || page.snapshotId !== previous.snapshotId
        || page.asOf !== previous.asOf
        || page.sourceComplete !== previous.sourceComplete
        || page.inventoryStale !== previous.inventoryStale
        || JSON.stringify(page.observation) !== JSON.stringify(previous.observation)
        || JSON.stringify(page.staleProviders) !== JSON.stringify(previous.staleProviders)
        || page.nextCursor === previous.nextCursor
        || page.sessions.some(s => ids.has(s.sessionId))
      ) {
        throw new MachineReadError('invalid-response', 'Invalid inventory page')
      }
      setSessions({ state: 'ready', value: { ...page, sessions: [...previous.sessions, ...page.sessions] } })
    } catch (error) {
      if (!controller.signal.aborted) setPageError(error)
    } finally {
      if (!controller.signal.aborted) setLoadingMore(false)
    }
  }

  const usageValue = usage.state === 'ready' ? usage.value : undefined
  const inventoryValue = sessions.state === 'ready' ? sessions.value : undefined
  const projectsValue = projects.state === 'ready' ? projects.value : undefined

  return (
    <section className="flex min-w-0 flex-col gap-0" aria-label={displayName}>
      <div className="-mb-px">
        <MachinePoster
          displayName={displayName}
          presence={presence}
          usage={usageValue}
          usageState={usage}
        />
      </div>

      <Tabs
        value={tab}
        className="gap-0"
        onValueChange={value => {
          if (value === 'usage' || value === 'sessions' || value === 'projects') setTab(value)
        }}
      >
        <MachineCardGrid>
          <MachineCard span={2} className="p-3">
            <TabsList>
              <TabsTrigger value="usage">Usage</TabsTrigger>
              <TabsTrigger value="sessions">Sessions</TabsTrigger>
              {reader.projects ? <TabsTrigger value="projects">Projects</TabsTrigger> : null}
            </TabsList>
          </MachineCard>

          {tab === 'usage' ? (
            <ResultView result={usage} framed>
              {value => (
                <UsageAgents
                  usage={value}
                  sessions={inventoryValue?.sessions ?? []}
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
                <>
                  <MachineCard span={2} className="flex flex-col gap-3 p-3">
                    <div className="flex flex-wrap items-center gap-2">
                      <ToggleGroup
                        type="single"
                        size="sm"
                        value={archive}
                        variant="outline"
                        aria-label="Archive"
                        onValueChange={next => {
                          if (next === 'include' || next === 'hide' || next === 'only') resetInventory(next)
                        }}
                      >
                        <ToggleGroupItem value="include">All</ToggleGroupItem>
                        <ToggleGroupItem value="hide">Active</ToggleGroupItem>
                        <ToggleGroupItem value="only">Archived</ToggleGroupItem>
                      </ToggleGroup>
                      <Button size="sm" variant="ghost" onClick={() => resetInventory()}>Refresh</Button>
                      {inventoryLabel(value) ? (
                        <span className="text-muted-foreground text-xs">{inventoryLabel(value)}</span>
                      ) : null}
                    </div>
                    <MachineSessionsTable
                      sessions={value.sessions}
                      projects={projectsValue?.projects ?? []}
                      filters={sessionFilters}
                      onFiltersChange={setSessionFilters}
                      onSelectSession={onSelectSession}
                      onSelectProject={onSelectProject}
                      suppressEmpty={Boolean(inventoryLabel(value))}
                      filtersOnly
                    />
                  </MachineCard>
                  <MachineCard span={2} className="overflow-x-auto">
                    <MachineSessionsTable
                      sessions={value.sessions}
                      projects={projectsValue?.projects ?? []}
                      filters={sessionFilters}
                      onFiltersChange={setSessionFilters}
                      onSelectSession={onSelectSession}
                      onSelectProject={onSelectProject}
                      suppressEmpty={Boolean(inventoryLabel(value))}
                      tableOnly
                    />
                  </MachineCard>
                  {Boolean(pageError) ? (
                    <MachineCard span={2} className="p-3">
                      <Alert variant="destructive">
                        <AlertTitle>
                          {pageError instanceof MachineReadError && pageError.kind === 'snapshot-expired' ? 'Expired' : 'Unavailable'}
                        </AlertTitle>
                      </Alert>
                    </MachineCard>
                  ) : null}
                  {value.nextCursor && !pageError ? (
                    <MachineCard span={2} className="p-3">
                      <Button variant="outline" disabled={loadingMore} onClick={() => void loadMore()}>
                        {loadingMore ? 'Loading' : 'Load more'}
                      </Button>
                    </MachineCard>
                  ) : null}
                </>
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
        </MachineCardGrid>
      </Tabs>
    </section>
  )
}

function MachinePoster({
  displayName,
  presence,
  usage,
  usageState,
}: {
  displayName: string
  presence?: 'recent' | 'stale' | 'unknown'
  usage?: MachineUsage
  usageState: Result<MachineUsage>
}) {
  const observation = usage?.systemMetrics?.observation ?? usage?.observation
  const m = observation?.status === 'unavailable' ? undefined : usage?.systemMetrics
  const hostState = quality(observation) ?? (usage?.reachable === false ? 'Unavailable' : undefined)
  const presenceLabel = presence === 'recent' ? 'Online' : presence === 'stale' ? 'Stale' : presence === 'unknown' ? 'Unknown' : undefined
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
    <MachineFrame className="p-5 sm:p-8" extend="md">
      <div className="flex flex-col gap-6 sm:flex-row sm:items-end sm:justify-between">
        <div className="flex min-w-0 flex-col gap-2">
          <p className="text-muted-foreground text-xs uppercase tracking-[0.2em]">Machine</p>
          <h1 className="text-4xl font-semibold tracking-tight sm:text-5xl md:text-6xl">{displayName}</h1>
          {statusBits.length ? (
            <p className="text-muted-foreground text-sm">{statusBits.join(' · ')}</p>
          ) : null}
          {usageState.state === 'loading' ? <Skeleton className="h-4 w-24" aria-label="Loading" /> : null}
          {usageState.state === 'error' ? <p className="text-destructive text-sm">Unavailable</p> : null}
        </div>
        <MachineMetricStack rows={rows} />
      </div>
    </MachineFrame>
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
      <MachineCard span={2} className="p-6">
        <Empty>
          <EmptyHeader>
            <EmptyTitle>None</EmptyTitle>
          </EmptyHeader>
        </Empty>
      </MachineCard>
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
          <MachineCard key={provider.id} className="flex flex-col gap-3 p-4">
            <div className="flex items-center gap-2">
              <ProviderIcon provider={provider.provider ?? provider.name} />
              <h2 className="min-w-0 truncate text-sm font-medium">{provider.name}</h2>
              <Button className="ms-auto" size="sm" variant="ghost" onClick={() => onMore(agentKey)}>More</Button>
            </div>
            <ProviderQuota provider={provider} />
            {latest.length ? (
              <ul className="flex flex-col gap-1 border-t border-border pt-2">
                {latest.map(session => (
                  <li key={session.sessionId} className="flex items-center gap-2 text-xs">
                    <span className="text-muted-foreground shrink-0">{formatAgentStatusLabel(toAgentDisplayState(session.status))}</span>
                    <button
                      type="button"
                      className="min-w-0 truncate text-start hover:underline"
                      onClick={() => onSelectSession(session.nodeId, session.sessionId)}
                    >
                      {session.title || 'Untitled'}
                    </button>
                  </li>
                ))}
              </ul>
            ) : (
              <p className="text-muted-foreground border-t border-border pt-2 text-xs">—</p>
            )}
          </MachineCard>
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
        const value = item.unlimited ? 100 : item.usedPercent
        return (
          <div key={label} className="flex flex-col gap-1">
            <div className="flex items-baseline justify-between gap-2 text-xs">
              <span className="text-muted-foreground">{label}</span>
              <span className="tabular-nums">{display}</span>
            </div>
            <div
              role="meter"
              aria-label={label}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={value == null || !Number.isFinite(value) ? undefined : value}
              aria-valuetext={display}
              className="bg-muted h-1 w-full overflow-hidden"
            >
              <div
                className="bg-primary h-full transition-[width] duration-300 ease-out"
                style={{ width: value == null || !Number.isFinite(value) ? '0%' : `${Math.max(0, Math.min(100, value))}%` }}
              />
            </div>
          </div>
        )
      }) : null}
      {!windows.length && provider.tokensUsed == null && provider.sessionCount == null && !bits.length ? (
        <p className="text-muted-foreground text-xs">—</p>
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
      <MachineCard span={2} className="flex items-center gap-2 p-3">
        {state ? <span className="text-muted-foreground text-xs">{state}</span> : null}
        <Button className="ms-auto" variant="ghost" size="sm" onClick={onRefresh}>Refresh</Button>
      </MachineCard>
      {value.projects.length ? (
        <MachineCard span={2} className="overflow-x-auto">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead className="border-border border">Project</TableHead>
                <TableHead className="border-border border">Remote</TableHead>
                <TableHead className="border-border border">Branch</TableHead>
                <TableHead className="border-border border text-right">Sessions</TableHead>
                {action ? <TableHead className="border-border border" /> : null}
              </TableRow>
            </TableHeader>
            <TableBody>
              {value.projects.map(project => (
                <TableRow key={project.path}>
                  <TableCell className="border-border max-w-64 border">
                    <div className="truncate font-medium" title={project.path}>{project.name}</div>
                    <div className="text-muted-foreground truncate text-xs" title={project.path}>{project.path}</div>
                  </TableCell>
                  <TableCell className="text-muted-foreground border-border max-w-56 truncate border text-xs" title={project.remoteUrl}>
                    {project.remoteKey ?? '—'}
                  </TableCell>
                  <TableCell className="border-border border text-xs">
                    {project.kind === 'worktree' ? `${project.branch ?? '—'} · worktree` : project.branch ?? '—'}
                  </TableCell>
                  <TableCell className="border-border border text-right tabular-nums">{project.sessionCount}</TableCell>
                  {action ? <TableCell className="border-border border text-right">{action(project)}</TableCell> : null}
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </MachineCard>
      ) : state ? null : (
        <MachineCard span={2} className="p-6">
          <Empty>
            <EmptyHeader>
              <EmptyTitle>None</EmptyTitle>
            </EmptyHeader>
          </Empty>
        </MachineCard>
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
    return framed ? <MachineCard span={2} className="p-4">{skeleton}</MachineCard> : skeleton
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
    return framed ? <MachineCard span={2} className="p-6">{empty}</MachineCard> : empty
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
  if (q === 'Unavailable') return 'Unavailable'
  if (q === 'Partial' || value.sourceComplete === false) return 'Partial'
  if (value.inventoryStale || q === 'Stale') return 'Stale'
  return undefined
}
