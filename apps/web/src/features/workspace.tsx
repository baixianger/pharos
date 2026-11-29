import { createContext, useContext, useEffect, useMemo, useRef, useState } from 'react'
import { useQueries, useQuery } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { ApiError, queryKeys } from '@/data/client'
import type { createPharosClient, ErrorKind, Scope, Host, Session, Channel, Thread, Message, Board, MachineSessions } from '@/data/client'
import { createDemoClient, demoAttentionFor, type DemoFixtureId } from '@/demo/client'
import { assignmentKey, assignmentLabel, sessionEntries } from './session-tree'
import type { ProjectMetadata, SessionEntry } from './session-tree'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Skeleton } from '@/components/ui/skeleton'
import { Badge } from '@/components/ui/badge'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle, SheetTrigger } from '@/components/ui/sheet'
import { Message as MessageRow, MessageContent, MessageHeader } from '@/components/ui/message'
import { Bubble, BubbleContent } from '@/components/ui/bubble'
import { ChevronRight, Folder, Monitor } from 'lucide-react'
import { SidebarMenu, SidebarMenuItem, SidebarMenuButton } from '@/components/ui/sidebar'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { MessageScroller, MessageScrollerProvider, MessageScrollerViewport, MessageScrollerContent, MessageScrollerItem } from '@/components/ui/message-scroller'
import { AgentStatusLabel } from '@/features/agent-status-label'

export type WorkspaceSection = 'home' | 'sessions' | 'channels' | 'machines'
export type ChannelTab = 'discussion' | 'tasks' | 'superagent'
export type WorkspaceSelection = { projectId?: string; nodeId?: string; /** @deprecated wire/search alias — prefer nodeId */ machineId?: string; sessionId?: string; channelId?: string; threadId?: string; tab?: ChannelTab }
function selectionNodeId(selection?: WorkspaceSelection): string | undefined {
  return selection?.nodeId ?? selection?.machineId
}
export type ProjectProjection = { contextKey: string; projects?: Array<ProjectMetadata & { projectId: string }>; loading: boolean; error?: string }
type Client = ReturnType<typeof createPharosClient>
export type WorkspaceViewProps = { section: WorkspaceSection; mode: 'demo' | 'real'; client: Client; scope: Scope; demoFixture?: DemoFixtureId; accountContextKey?: string; onContextChange?: () => void; projectProjection?: ProjectProjection; selection?: WorkspaceSelection; onOpenSession?: (machineId: string, sessionId: string) => void; onOpenChannel?: (channelId: string, tab?: ChannelTab) => void }
type Result<T> = { data?: T; error?: string; errorKind?: ErrorKind; loading: boolean }
function useLoad<T>(key: readonly unknown[], enabled: boolean, load: (signal: AbortSignal) => Promise<T>): Result<T> {
  const query = useQuery({ queryKey: key, enabled, queryFn: ({ signal }) => load(signal), retry: false })
  const error = query.error
  return { data: query.data, loading: query.isLoading, error: error ? (error instanceof Error ? error.message : 'Request failed') : undefined, errorKind: error instanceof ApiError ? error.kind : undefined }
}
function errorTitle(kind?: ErrorKind) { return ({ unauthorized: 'Authentication required', forbidden: 'Access denied', unsupported: 'Unsupported operation', offline: 'Server unreachable', 'invalid-response': 'Invalid response', http: 'Request failed' } as const)[kind ?? 'http'] }
function State<T>({ result, children, empty }: { result: Result<T[]>; children: (data: T[]) => ReactNode; empty: string }) {
  if (result.loading) return <Skeleton className="h-12 w-full" />
  if (result.error) return <Alert variant="destructive"><AlertTitle>{errorTitle(result.errorKind)}</AlertTitle><AlertDescription>{result.error}</AlertDescription></Alert>
  if (!result.data?.length) return <Empty><EmptyHeader><EmptyTitle>{empty}</EmptyTitle></EmptyHeader></Empty>
  return children(result.data)
}
function Pane({ children }: { children: ReactNode }) { return <main className="min-w-0 flex-1 overflow-auto p-6"><div className="flex max-w-5xl flex-col gap-4">{children}</div></main> }
const CloseContext = createContext<() => void>(() => {})
function Context({ title, children }: { title: string; children: ReactNode }) {
  const [open, setOpen] = useState(false)
  return <><aside aria-label={`${title} navigation`} className="hidden w-64 shrink-0 overflow-auto border-r p-3 md:block"><div className="flex flex-col gap-2"><h2>{title}</h2>{children}</div></aside><div className="p-3 md:hidden"><Sheet open={open} onOpenChange={setOpen}><SheetTrigger render={<Button variant="outline" />}>Browse {title.toLowerCase()}</SheetTrigger><SheetContent side="left"><SheetHeader><SheetTitle>{title}</SheetTitle><SheetDescription>Select an item to view its details.</SheetDescription></SheetHeader><div className="flex flex-col gap-2 overflow-auto p-3"><CloseContext.Provider value={() => setOpen(false)}>{children}</CloseContext.Provider></div></SheetContent></Sheet></div></>
}
function Row({ selected, onClick, children }: { selected: boolean; onClick: () => void; children: ReactNode }) { const close = useContext(CloseContext); return <Button variant={selected ? 'secondary' : 'ghost'} className="w-full justify-start truncate" onClick={() => { onClick(); close() }}>{children}</Button> }
function Blank({ title, description }: { title: string; description?: string }) { return <Empty><EmptyHeader><EmptyTitle>{title}</EmptyTitle>{description && <EmptyDescription>{description}</EmptyDescription>}</EmptyHeader></Empty> }
function Detail({ title, subtitle, children }: { title: string; subtitle?: string; children: ReactNode }) { return <Card><CardHeader><CardTitle className="break-words">{title}</CardTitle>{subtitle && <CardDescription className="break-words">{subtitle}</CardDescription>}</CardHeader><CardContent><div className="flex flex-col gap-2">{children}</div></CardContent></Card> }

const clientIds = new WeakMap<object, number>()
let nextClientId = 0
function clientId(client: object) {
  let id = clientIds.get(client)
  if (id === undefined) { id = ++nextClientId; clientIds.set(client, id) }
  return id
}
const groupPreferences = new WeakMap<object, Map<string, 'project' | 'machine'>>()
function preferenceKey(mode: string, scope: Scope, source: string, accountContextKey?: string) { return JSON.stringify([mode, scope.server, scope.tenant, scope.principal, source, accountContextKey ?? null]) }
export function WorkspaceView({ section, mode, client, scope, selection, demoFixture = 'populated', accountContextKey, projectProjection, onContextChange, onOpenSession, onOpenChannel }: WorkspaceViewProps) {
  const demoApi = useMemo(() => createDemoClient(demoFixture), [demoFixture])
  const api = mode === 'demo' ? demoApi : client
  const projection = mode === 'real' ? projectProjection : undefined
  const source = projection ? `tenant:${projection.contextKey}` : 'owner'
  const identity = JSON.stringify([mode, clientId(api), scope.server, scope.tenant, scope.principal, source, accountContextKey ?? null])
  const lastIdentity = useRef(identity)
  useEffect(() => {
    if (lastIdentity.current !== identity) {
      lastIdentity.current = identity
      onContextChange?.()
    }
  }, [identity, onContextChange])
  const selectionKey = JSON.stringify(selection)
  const [navigation, setNavigation] = useState({ identity, selectionKey, selection })
  let effectiveSelection = navigation.selection
  if (navigation.identity !== identity) {
    effectiveSelection = undefined
    setNavigation({ identity, selectionKey, selection: undefined })
  } else if (navigation.selectionKey !== selectionKey) {
    effectiveSelection = selection
    setNavigation({ identity, selectionKey, selection })
  }
  return <Workspace key={JSON.stringify([section, identity, effectiveSelection])} section={section} mode={mode} api={api} scope={scope} demoFixture={demoFixture} selection={effectiveSelection} accountContextKey={accountContextKey} projectProjection={projection} onOpenSession={onOpenSession} onOpenChannel={onOpenChannel} />
}
function Workspace({ section, mode, api, scope, selection, demoFixture = 'populated', accountContextKey, projectProjection, onOpenSession, onOpenChannel }: Omit<WorkspaceViewProps, 'client'> & { api: Client }) {
  const keys = queryKeys(scope)
  const scoped = (key: readonly unknown[]) => [mode, clientId(api), ...key]
  const hosts = useLoad(scoped(keys.hosts()), section === 'home' || section === 'sessions' || section === 'machines', signal => api.listHosts(signal))
  const channels = useLoad(scoped(keys.channels()), section === 'home' || section === 'channels', signal => api.listChannels(signal))
  const [hostId, setHostId] = useState(selectionNodeId(selection))
  const [sessionKey, setSessionKey] = useState(selectionNodeId(selection) && selection?.sessionId ? JSON.stringify([selectionNodeId(selection), selection.sessionId]) : undefined)
  const [channelId, setChannelId] = useState(selection?.channelId)
  const [threadId, setThreadId] = useState(selection?.threadId)
  const [tab, setTab] = useState<ChannelTab>(selection?.tab ?? 'discussion')
  const [search, setSearch] = useState('')
  const preference = preferenceKey(mode, scope, projectProjection ? `tenant:${projectProjection.contextKey}` : 'owner', accountContextKey)
  const [groupBy, setGroupByState] = useState<'project' | 'machine'>(() => groupPreferences.get(api)?.get(preference) ?? 'project')
  const setGroupBy = (value: 'project' | 'machine') => { let preferences = groupPreferences.get(api); if (!preferences) { preferences = new Map(); groupPreferences.set(api, preferences) } preferences.set(preference, value); setGroupByState(value) }
  const activeHost = hosts.data?.find(h => h.hostId === hostId)
  const activeChannel = channels.data?.find(c => c.channelId === channelId)
  const sessions = useLoad(scoped(keys.sessions(hostId ?? '')), Boolean(activeHost) && section === 'sessions', signal => api.listMachineSessions(hostId!, signal))
  const threads = useLoad(scoped(keys.threads(channelId ?? '')), Boolean(activeChannel) && section === 'channels', signal => api.listThreads(channelId!, signal))
  const selectedThread = threads.data?.find(t => t.threadId === threadId)
  const conversation = { channelId: channelId ?? '', ...(threadId ? { threadId } : {}) }
  const messages = useLoad(scoped(keys.messages(conversation)), Boolean(activeChannel) && section === 'channels' && tab === 'discussion' && (!threadId || Boolean(selectedThread)), signal => api.listMessages(conversation, signal))
  const board = useLoad(scoped(keys.kanban(channelId ?? '')), Boolean(activeChannel) && section === 'channels' && tab === 'tasks', signal => api.getKanban(channelId!, signal))
  const selectedSession = sessions.data?.sessions.find(s => JSON.stringify([s.machineId, s.sessionId]) === sessionKey)
  const filter = (s: string) => s.toLocaleLowerCase().includes(search.toLocaleLowerCase())
  if (section === 'home') return <Home mode={mode} api={api} scope={scope} demoFixture={demoFixture} hosts={hosts} channels={channels} onOpenSession={onOpenSession} onOpenChannel={onOpenChannel} />
  if (section === 'machines') return <Pane><h1>Machines</h1><State result={hosts} empty="No machines">{items => items.map(h => <Button key={h.hostId} variant={h.hostId === hostId ? 'secondary' : 'outline'} onClick={() => setHostId(h.hostId)}>{h.displayName} · {h.reachable ? 'Reachable' : 'Unreachable'}</Button>)}</State>{activeHost && <MachineDetail host={activeHost} />}</Pane>
  return <div className="flex min-h-0 flex-1 flex-col overflow-hidden md:flex-row">
    <Context title={section === 'sessions' ? 'Sessions' : 'Channels'}>
      {section === 'sessions' ? <SessionTree api={api} scope={scope} mode={mode} hosts={hosts} projectProjection={projectProjection} sessionKey={sessionKey} groupBy={groupBy} setGroupBy={setGroupBy} filter={search} setFilter={setSearch} select={entry => { setHostId(entry.session.machineId); setSessionKey(JSON.stringify([entry.session.machineId, entry.session.sessionId])) }} /> : <><Input aria-label="Filter navigation" placeholder="Filter" value={search} onChange={e => setSearch(e.target.value)} /><State result={channels} empty="No channels">{items => items.filter(c => filter(c.title)).map(c => <Row key={c.channelId} selected={channelId === c.channelId} onClick={() => { setChannelId(c.channelId); setThreadId(undefined) }}>{c.title}</Row>)}</State></>}
      {section === 'channels' && activeChannel && <><Row selected={!threadId} onClick={() => { setThreadId(undefined); setTab('discussion') }}>Channel discussion</Row><State result={threads} empty="No threads">{items => items.map(t => <Row key={JSON.stringify([channelId, t.threadId])} selected={threadId === t.threadId} onClick={() => { setThreadId(t.threadId); setTab('discussion') }}>{t.title}</Row>)}</State></>}
    </Context>
    <Pane>
      
      {section === 'sessions' && (!activeHost ? <Blank title={hostId && !hosts.loading ? 'Machine unavailable' : 'Select a session'} /> : selectedSession ? <SessionDetail session={selectedSession} inventory={sessions.data} host={activeHost} /> : <Blank title={sessionKey && !sessions.loading ? 'Session unavailable' : 'Select a session'} description={`Sessions on ${activeHost.displayName}`} />)}
      {section === 'channels' && (!activeChannel ? <Blank title={channelId && !channels.loading ? 'Channel unavailable' : 'Select a channel'} /> : <><h1 className="break-words">{activeChannel.title}</h1><Tabs value={tab} onValueChange={value => setTab(value as ChannelTab)}><TabsList><TabsTrigger value="discussion">Discussion</TabsTrigger><TabsTrigger value="tasks">Tasks</TabsTrigger><TabsTrigger value="superagent">SuperAgent</TabsTrigger></TabsList><TabsContent value="discussion">{threadId && !selectedThread ? <Blank title={threads.loading ? 'Loading thread' : 'Thread unavailable'} /> : <Discussion channel={activeChannel} thread={selectedThread} messages={messages} />}</TabsContent><TabsContent value="tasks"><BoardView channel={activeChannel} board={board} /></TabsContent><TabsContent value="superagent"><Detail title="SuperAgent" subtitle={activeChannel.title}><Alert><AlertTitle>Unavailable</AlertTitle><AlertDescription>SuperAgent records are not available through the current API.</AlertDescription></Alert></Detail></TabsContent></Tabs></>)}
    </Pane>
  </div>
}
function Home({ mode, api, scope, demoFixture, hosts, channels, onOpenSession, onOpenChannel }: { mode: 'demo' | 'real'; api: Client; scope: Scope; demoFixture: DemoFixtureId; hosts: Result<Host[]>; channels: Result<Channel[]>; onOpenSession?: WorkspaceViewProps['onOpenSession']; onOpenChannel?: WorkspaceViewProps['onOpenChannel'] }) {
  const keys = queryKeys(scope)
  const inventories = useQueries({ queries: (hosts.data ?? []).map(host => ({ queryKey: [mode, clientId(api), ...keys.sessions(host.hostId)], queryFn: ({ signal }: { signal: AbortSignal }) => api.listMachineSessions(host.hostId, signal), retry: false })) })
  const sessions = inventories.flatMap((result, index) => (result.data?.sessions ?? []).map(session => ({ session, host: hosts.data![index], stale: result.data?.inventoryStale }))).sort((a, b) => { const left = Date.parse(a.session.updatedAt); const right = Date.parse(b.session.updatedAt); return (Number.isFinite(right) ? right : -Infinity) - (Number.isFinite(left) ? left : -Infinity) || 0 }).slice(0, 8)
  const incomplete = inventories.some(q => q.isError || q.data?.inventoryStale || (q.data && (!q.data.observation || q.data.observation.status !== 'available')))
  const attention = mode === 'demo' ? demoAttentionFor(demoFixture) : []
  return <Pane><h1>Home</h1><Detail title="Needs attention">{mode === 'demo' ? attention.map(item => <p key={item}>{item}</p>) : <Alert><AlertTitle>Unavailable</AlertTitle><AlertDescription>Approvals, questions and blocked tasks are not available as an inbox from the current API.</AlertDescription></Alert>}</Detail><Detail title="Continue work">{hosts.loading || inventories.some(q => q.isLoading) ? <Skeleton className="h-12 w-full" /> : hosts.error ? <Alert variant="destructive"><AlertTitle>{errorTitle(hosts.errorKind)}</AlertTitle><AlertDescription>{hosts.error}</AlertDescription></Alert> : <>{incomplete && <Alert><AlertTitle>Incomplete inventory</AlertTitle><AlertDescription>Some machine sessions could not be refreshed or are stale.</AlertDescription></Alert>}{sessions.length ? sessions.map(({ session, host, stale }) => <Button key={JSON.stringify([session.machineId, session.sessionId])} variant="outline" className="justify-start" onClick={() => onOpenSession?.(session.machineId, session.sessionId)}>{session.title || session.sessionId} · {host.displayName}{stale ? ' · stale' : ''}</Button>) : incomplete ? <p>Session inventory is incomplete.</p> : <Empty><EmptyHeader><EmptyTitle>No sessions reported.</EmptyTitle></EmptyHeader></Empty>}</>}</Detail><Detail title="Channels"><State result={channels} empty="No channels">{items => items.slice(0, 8).map(channel => <Button key={channel.channelId} variant="outline" className="justify-start" onClick={() => onOpenChannel?.(channel.channelId, 'discussion')}>{channel.title}</Button>)}</State></Detail></Pane>
}
function SessionTree({ api, scope, mode, hosts, sessionKey, select, groupBy, setGroupBy, filter, setFilter, projectProjection }: { projectProjection?: ProjectProjection; api: Client; scope: Scope; mode: 'demo' | 'real'; hosts: Result<Host[]>; sessionKey?: string; select: (entry: SessionEntry) => void; groupBy: 'project' | 'machine'; setGroupBy: (value: 'project' | 'machine') => void; filter: string; setFilter: (value: string) => void }) {
  const keys = queryKeys(scope)
  const ownerProjects = useLoad([mode, clientId(api), ...keys.projects()], !projectProjection, signal => api.listProjects(signal))
  const projects: Result<ProjectMetadata[]> = projectProjection ? { data: projectProjection.error || projectProjection.loading ? undefined : projectProjection.projects, loading: projectProjection.loading, error: projectProjection.error } : ownerProjects
  const inventories = useQueries({ queries: (hosts.data ?? []).map(host => ({ queryKey: [mode, clientId(api), ...keys.sessions(host.hostId)], queryFn: ({ signal }: { signal: AbortSignal }) => api.listMachineSessions(host.hostId, signal), retry: false })) })
  const entries = sessionEntries(hosts.data ?? [], inventories.flatMap(query => query.data ? [query.data] : []), projects.data)
  const term = filter.trim().toLocaleLowerCase()
  const visible = entries.filter(entry => !term || [entry.session.title, entry.session.sessionId, entry.host.displayName, entry.host.hostId, assignmentLabel(entry)].some(value => value.toLocaleLowerCase().includes(term)))
  const groups = new Map<string, { label: string; children: Map<string, { label: string; entries: SessionEntry[] }> }>()
  for (const entry of visible) {
    const projectKey = assignmentKey(entry), projectLabel = assignmentLabel(entry)
    const firstKey = groupBy === 'project' ? projectKey : entry.host.hostId
    const firstLabel = groupBy === 'project' ? projectLabel : entry.host.displayName
    const secondKey = groupBy === 'project' ? entry.host.hostId : projectKey
    const secondLabel = groupBy === 'project' ? entry.host.displayName : projectLabel
    if (!groups.has(firstKey)) groups.set(firstKey, { label: firstLabel, children: new Map() })
    const children = groups.get(firstKey)!.children
    if (!children.has(secondKey)) children.set(secondKey, { label: secondLabel, entries: [] })
    children.get(secondKey)!.entries.push(entry)
  }
  return <>{projectProjection && <p>Node sessions · Tenant project groups</p>}<ToggleGroup type="single" value={groupBy} onValueChange={value => { if (value === 'project' || value === 'machine') setGroupBy(value) }} aria-label="Group sessions"><ToggleGroupItem value="project">Project</ToggleGroupItem><ToggleGroupItem value="machine">Machine</ToggleGroupItem></ToggleGroup><Input aria-label="Filter sessions" placeholder="Filter" value={filter} onChange={e => setFilter(e.target.value)} />
    {hosts.loading && <Skeleton className="h-12 w-full" />}
    {hosts.error && <Alert variant="destructive"><AlertTitle>{errorTitle(hosts.errorKind)}</AlertTitle><AlertDescription>{hosts.error}</AlertDescription></Alert>}
    {projects.loading && <Skeleton className="h-12 w-full" />}
    {projects.error && <Alert variant="destructive"><AlertTitle>Projects unavailable</AlertTitle><AlertDescription>{projects.error}</AlertDescription></Alert>}
    {(hosts.data ?? []).filter(host => !host.reachable).map(host => <Badge key={`offline:${host.hostId}`} variant="secondary">{host.displayName}: Unreachable</Badge>)}
    {inventories.map((query, index) => query.isError ? <Alert key={hosts.data![index].hostId} variant="destructive"><AlertTitle>{hosts.data![index].displayName}: sessions unavailable</AlertTitle><AlertDescription>{query.error instanceof Error ? query.error.message : 'Request failed'}</AlertDescription></Alert> : query.data && inventoryIncomplete(query.data) ? <Badge key={hosts.data![index].hostId} variant="secondary">{hosts.data![index].displayName}: {query.data.inventoryStale ? 'Stale inventory' : 'Incomplete inventory'}</Badge> : null)}
    {inventories.some(query => query.isLoading) && <Skeleton className="h-12 w-full" />}
    {!hosts.loading && !inventories.some(query => query.isLoading) && visible.length === 0 && <Blank title={term ? 'No matching sessions' : inventories.some(query => query.isError || (query.data && inventoryIncomplete(query.data))) ? 'Session inventory incomplete' : 'No sessions reported'} />}
    <SidebarMenu>{[...groups].map(([firstKey, group]) => <TreeGroup key={firstKey} kind={groupBy} label={group.label} forceOpen={Boolean(term)}>{[...group.children].map(([secondKey, child]) => <TreeGroup key={secondKey} kind={groupBy === 'project' ? 'machine' : 'project'} label={child.label} forceOpen={Boolean(term)}>{child.entries.map(entry => { const key = JSON.stringify([entry.session.machineId, entry.session.sessionId]); return <SidebarMenuItem key={key}><Row selected={sessionKey === key} onClick={() => select(entry)}>{entry.session.title || entry.session.sessionId}</Row></SidebarMenuItem> })}</TreeGroup>)}</TreeGroup>)}</SidebarMenu>
  </>
}
function TreeGroup({ label, kind, forceOpen, children }: { label: string; kind: 'project' | 'machine'; forceOpen: boolean; children: ReactNode }) {
  const [open, setOpen] = useState(true)
  const Icon = kind === 'project' ? Folder : Monitor
  return <SidebarMenuItem><Collapsible className="group/collapsible" open={forceOpen || open} onOpenChange={setOpen}><CollapsibleTrigger render={<SidebarMenuButton aria-label={`${label} group`} title={label} />}><ChevronRight data-icon="inline-start" className="group-data-[state=open]/collapsible:rotate-90" /><Icon data-icon="inline-start" /><span>{label}</span></CollapsibleTrigger><CollapsibleContent><SidebarMenu className="pl-3">{children}</SidebarMenu></CollapsibleContent></Collapsible></SidebarMenuItem>
}
function inventoryIncomplete(inventory: MachineSessions) { return inventory.inventoryStale || !inventory.observation || inventory.observation.status !== 'available' }
function SessionDetail({ session, inventory, host }: { session: Session; inventory?: MachineSessions; host: Host }) { return <Detail title={session.title || session.sessionId} subtitle={`${host.displayName} · ${session.machineId}`}><p>Session: {session.sessionId}</p><p>Provider: {session.agentType}</p><p className="break-words">Workspace path: {session.workspacePath || 'Unavailable'}</p><AgentStatusLabel mode="static" displayState={session.status} /><p>Updated: {session.updatedAt}</p>{inventory && inventoryIncomplete(inventory) && <Alert><AlertTitle>{inventory.inventoryStale ? 'Stale inventory' : 'Incomplete inventory'}</AlertTitle><AlertDescription className="wrap-anywhere">{inventory.observation?.reason === 'upstream_listing_does_not_report_provider_health' ? 'Provider health is unavailable; this list may be outdated.' : 'This inventory may be out of date.'}</AlertDescription></Alert>}</Detail> }
function MachineDetail({ host }: { host: Host }) { return <Detail title={host.displayName} subtitle={host.hostId}><p>Connection: {host.reachable ? 'Reachable' : 'Unreachable'}</p><p>Resource usage is not shown in this view.</p>{host.agents.length ? host.agents.map(agent => <Card key={agent.provider}><CardHeader><CardTitle>{agent.provider}</CardTitle><CardDescription>Probe: {agent.probe}</CardDescription></CardHeader><CardContent><p>Installed: {agent.installed ? 'yes' : 'no'} · Logged in: {agent.loggedIn ? 'yes' : 'no'}</p><p>Capabilities: {agent.capabilities.join(', ') || 'none reported'}</p></CardContent></Card>) : <Empty><EmptyHeader><EmptyTitle>No agent information reported.</EmptyTitle></EmptyHeader></Empty>}</Detail> }
function Discussion({ channel, thread, messages }: { channel: Channel; thread?: Thread; messages: Result<Message[]> }) { return <><Detail title={thread?.title ?? channel.title} subtitle={thread ? `Thread in ${channel.title}` : 'Channel discussion'}><p>Read-only conversation</p></Detail><State result={messages} empty="No messages">{items => <MessageScrollerProvider><MessageScroller className="h-96"><MessageScrollerViewport><MessageScrollerContent>{items.map(m => <MessageScrollerItem key={m.id}><MessageRow><MessageContent><MessageHeader>{m.senderName} · {m.timestamp} · {m.receipt}</MessageHeader><Bubble variant="secondary"><BubbleContent className="whitespace-pre-wrap">{m.text}</BubbleContent></Bubble></MessageContent></MessageRow></MessageScrollerItem>)}</MessageScrollerContent></MessageScrollerViewport></MessageScroller></MessageScrollerProvider>}</State></> }
function BoardView({ channel, board }: { channel: Channel; board: Result<Board | undefined> }) {
  if (board.loading) return <Skeleton className="h-12 w-full" />
  if (board.error) return <Alert variant="destructive"><AlertTitle>{errorTitle(board.errorKind)}</AlertTitle><AlertDescription>{board.error}</AlertDescription></Alert>
  const cards = board.data?.cards ?? []
  const statuses = [...new Set(cards.map(card => card.status))]
  return <><Detail title="Kanban" subtitle={`${channel.title} · read only`}><p>Cards belong to this channel.</p></Detail>{statuses.length ? <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-3">{statuses.map(status => <section key={status} className="flex min-w-0 flex-col gap-2"><h2>{status}</h2>{cards.filter(card => card.status === status).sort((a, b) => a.position - b.position).map(card => <Detail key={JSON.stringify([card.channelId, card.cardId])} title={card.title} subtitle={card.channelId}><p>Card: {card.cardId}</p>{card.assigneeMemberId && <p>Assignee: {card.assigneeMemberId}</p>}{card.sessionId && <p>Session: {card.sessionId}</p>}{card.blockerReason && <p>Blocked: {card.blockerReason}</p>}</Detail>)}</section>)}</div> : <Blank title="No cards" />}</>
}
