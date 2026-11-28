import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { useEffect, useRef, useState } from 'react'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { Skeleton } from '@/components/ui/skeleton'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { MachineReadError, type InventoryQuery, type MachineInventory, type MachineObservation, type MachineReader, type MachineUsage } from '@/data/machine-read'
import { formatAgentStatusLabel, toAgentDisplayState } from '@/data/agent-status'

type Result<T> = { state: 'loading' } | { state: 'error'; error: unknown } | { state: 'ready'; value: T }
export type MachineDetailsProps = { reader: MachineReader; displayName: string; onSelectSession: (machineId: string, sessionId: string) => void }

/** The reader must be an explicit owner connection; tenant directory data uses a separate view. */
export function MachineDetails(props: MachineDetailsProps) {
  return <MachineDetailsContent key={props.reader.scopeKey} {...props} />
}
function MachineDetailsContent({ reader, displayName, onSelectSession }: MachineDetailsProps) {
  const [usage, setUsage] = useState<Result<MachineUsage>>({ state: 'loading' })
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
    <h2>{displayName}</h2>
    <Tabs defaultValue="usage"><TabsList><TabsTrigger value="usage">Usage</TabsTrigger><TabsTrigger value="sessions">Sessions</TabsTrigger></TabsList>
      <TabsContent value="usage"><ResultView result={usage}>{value => <Usage value={value} />}</ResultView></TabsContent>
      <TabsContent value="sessions"><div className="flex gap-2"><ToggleGroup type="single" value={archive} variant="outline" aria-label="Session archive filter" onValueChange={value => { if (value === 'include' || value === 'hide' || value === 'only') resetInventory(value) }}><ToggleGroupItem value="include">All</ToggleGroupItem><ToggleGroupItem value="hide">Active</ToggleGroupItem><ToggleGroupItem value="only">Archived</ToggleGroupItem></ToggleGroup><Button variant="outline" onClick={() => resetInventory()}>Refresh</Button></div><ResultView result={sessions}>{value => <Sessions value={value} onSelectSession={onSelectSession} onLoadMore={loadMore} loadingMore={loadingMore} pageError={pageError} />}</ResultView></TabsContent>
    </Tabs>
  </section>
}
function ResultView<T>({ result, children }: { result: Result<T>; children: (value: T) => React.ReactNode }) {
  if (result.state === 'loading') return <Skeleton className="h-24 w-full" aria-label="Loading" />
  if (result.state === 'error') {
    const kind = result.error instanceof MachineReadError ? result.error.kind : 'http'
    const title = ({ unauthorized: 'Sign in required', forbidden: 'Access denied', unsupported: 'Not supported', offline: 'Machine disconnected', 'invalid-response': 'Invalid machine response', 'snapshot-expired': 'Inventory expired; refresh to continue', http: 'Could not load machine data' } as const)[kind]
    return <Alert variant="destructive"><AlertTitle>{title}</AlertTitle></Alert>
  }
  return children(result.value)
}
function quality(observation?: MachineObservation): string | undefined {
  if (!observation) return 'Quality unknown'
  return ({ available: undefined, partial: 'Partial', stale: 'Stale', unavailable: 'Unavailable' } as const)[observation.status]
}
function when(date?: string): string | undefined { return date ? new Date(date).toLocaleString() : undefined }
function bytes(value: number): string { const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB']; let n = value, i = 0; while (n >= 1024 && i < units.length - 1) { n /= 1024; i++ } return `${new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 }).format(n)} ${units[i]}` }
function metric(percent?: number, used?: number, total?: number): string {
  const parts = [percent === undefined ? undefined : `${percent}%`, used !== undefined && total !== undefined ? `${bytes(used)} / ${bytes(total)}` : undefined].filter(Boolean)
  return parts.length ? parts.join(' · ') : 'Unavailable'
}
function Usage({ value }: { value: MachineUsage }) {
  const observation = value.systemMetrics?.observation ?? value.observation
  const m = observation?.status === 'unavailable' ? undefined : value.systemMetrics
  const state = quality(observation); const sampled = when(value.systemMetrics?.sampledAt ?? observation?.sampledAt) ?? 'Time unknown' 
  const rows = [['CPU', metric(m?.cpuPercent)], ['Memory', metric(m?.memoryPercent, m?.memoryUsedBytes, m?.memoryTotalBytes)], ['Disk', metric(m?.diskPercent, m?.diskUsedBytes, m?.diskTotalBytes)], ['GPU', metric(m?.gpuPercent)]]
  return <Card><CardHeader><CardTitle>Resource usage</CardTitle></CardHeader><CardContent className="flex flex-col gap-3">
    {(state || sampled) && <p>{[state, sampled].filter(Boolean).join(' · ')}</p>}
    <Table><TableBody>{rows.map(([label, value]) => <TableRow key={label}><TableHead scope="row">{label}</TableHead><TableCell>{value}</TableCell></TableRow>)}</TableBody></Table>
  </CardContent></Card>
}
function Sessions({ value, onSelectSession, onLoadMore, loadingMore, pageError }: { value: MachineInventory; onSelectSession: MachineDetailsProps['onSelectSession']; onLoadMore: () => void; loadingMore: boolean; pageError: unknown }) {
  const q = quality(value.observation); const state = q === 'Unavailable' ? 'Inventory unavailable' : q === 'Partial' || value.sourceComplete === false ? 'Partial inventory' : value.inventoryStale || q === 'Stale' ? 'Stale inventory' : value.sourceComplete === undefined || q === 'Quality unknown' ? 'Inventory completeness unknown' : undefined
  return <Card><CardHeader><CardTitle>Sessions</CardTitle></CardHeader><CardContent className="flex flex-col gap-3">
    {state && <Alert><AlertTitle>{state}</AlertTitle>{(value.asOf ?? value.observation?.sampledAt) && <AlertDescription>{when(value.asOf ?? value.observation?.sampledAt)}</AlertDescription>}</Alert>}
    {!state && value.asOf && <p>{when(value.asOf)}</p>}
    {value.sessions.length ? <Table><TableHeader><TableRow><TableHead>Session</TableHead><TableHead>Provider</TableHead><TableHead>Status</TableHead></TableRow></TableHeader><TableBody>{value.sessions.map(session => <TableRow key={JSON.stringify([session.machineId, session.sessionId])}><TableCell><Button variant="link" onClick={() => onSelectSession(session.machineId, session.sessionId)}>{session.title || 'Untitled session'}</Button></TableCell><TableCell>{session.agentType}</TableCell><TableCell>{formatAgentStatusLabel(toAgentDisplayState(session.status))}{session.inventoryStale ? ' · stale' : ''}</TableCell></TableRow>)}</TableBody></Table> : state ? null : <Empty><EmptyHeader><EmptyTitle>No sessions reported</EmptyTitle></EmptyHeader></Empty>}
    {Boolean(pageError) && <Alert variant="destructive"><AlertTitle>{pageError instanceof MachineReadError && pageError.kind === 'snapshot-expired' ? 'Inventory expired; refresh to continue' : 'Could not load more sessions'}</AlertTitle></Alert>}
    {value.nextCursor && !pageError && <Button variant="outline" disabled={loadingMore} onClick={onLoadMore}>{loadingMore ? 'Loading' : 'Load more'}</Button>}
  </CardContent></Card>
}
