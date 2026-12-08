import { HumanRequests } from '@/features/human-requests'
import { ChannelChatEntry, groupChannelMessages } from '@/features/channel-chat'
import { ChannelFilesPanel, ChannelKanbanPanel, ChannelSuperAgentPanel } from '@/features/channel-detail-panels'
import { ChannelMemberDetail, type MemberFocus } from '@/features/channel-member-detail'
import { MemberAgentStatusDot } from '@/features/agent-status-dot'
import { useEffect, useRef, useState, type ReactNode, type RefObject } from 'react'
import { useInfiniteQuery, useQuery, useQueryClient, type InfiniteData } from '@tanstack/react-query'
import { ChevronsUpDownIcon } from 'lucide-react'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { Dialog, DialogContent, DialogDescription, DialogTitle, DialogTrigger } from '@/components/ui/dialog'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Field, FieldGroup, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Message, MessageContent, MessageHeader } from '@/components/ui/message'
import { Bubble, BubbleContent } from '@/components/ui/bubble'
import { Sheet, SheetContent, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { MessageScrollerProvider, MessageScroller, MessageScrollerViewport, MessageScrollerContent, MessageScrollerItem, useMessageScroller } from '@/components/ui/message-scroller'
import { createHostedClient, HostedError, type ExecutionTarget, type ChatActor, type ChannelMember, type ChannelMessage, type HostedMessage } from '@/data/hosted-collaboration'

export type ChannelDetailPanel = 'superagent' | 'files' | 'kanban'
type MainView = 'chat' | ChannelDetailPanel

type Intent = { principal: string; tenant: string; channel: string; thread: string; kind: 'channel' | 'thread' | 'message' | 'task' | 'dispatch' | 'review' | 'channel-message'; key: string; value: string; target?: ExecutionTarget; revision?: number; resultDigest?: string; approve?: boolean }
export type HostedIntent = Intent
function ChatEntry({ author, body }: { author: ChatActor; body: string }) {
  const label = author.kind === 'agent' ? 'Agent' : 'User'
  const shortId = author.actorId.length > 12 ? `${author.actorId.slice(0, 8)}…` : author.actorId
  return <Message><MessageContent><MessageHeader><Collapsible><CollapsibleTrigger render={<Button type="button" variant="ghost" size="xs" />}>{label} · {shortId}</CollapsibleTrigger><CollapsibleContent><span>Actor {author.actorId} · Owner {author.ownerPrincipalId}{author.sessionRef && ` · Session ${author.sessionRef}`}</span></CollapsibleContent></Collapsible></MessageHeader><Bubble variant="secondary"><BubbleContent className="whitespace-pre-wrap">{body}</BubbleContent></Bubble></MessageContent></Message>
}
function parseMainView(panel: ChannelDetailPanel | undefined): MainView {
  return panel === 'files' || panel === 'kanban' || panel === 'superagent' ? panel : 'chat'
}
type ScrollPosition = { top: number; messageId?: string; offset?: number }
type ScrollPositions = Map<string, ScrollPosition>
function capturePosition(viewport: HTMLDivElement): ScrollPosition {
  const bounds = viewport.getBoundingClientRect()
  const rows = Array.from(viewport.querySelectorAll<HTMLElement>('[data-message-id]'))
  const first = rows.find(row => { const r = row.getBoundingClientRect(); return r.bottom > bounds.top && r.top < bounds.bottom })
  return first?.dataset.messageId ? { top: viewport.scrollTop, messageId: first.dataset.messageId, offset: first.getBoundingClientRect().top - bounds.top } : { top: viewport.scrollTop }
}
function RestoreConversation({ viewportRef, scope, positionsRef, ready, restoredRef }: { viewportRef: RefObject<HTMLDivElement | null>; scope: string; positionsRef: RefObject<ScrollPositions>; ready: boolean; restoredRef: RefObject<boolean> }) {
  const { scrollToMessage } = useMessageScroller()
  useEffect(() => {
    const element = viewportRef.current
    if (!ready || restoredRef.current || !element) return
    const saved = positionsRef.current.get(scope)
    if (saved?.messageId && saved.offset !== undefined && scrollToMessage(saved.messageId, { align: 'start', behavior: 'instant' })) {
      const row = Array.from(element.querySelectorAll<HTMLElement>('[data-message-id]')).find(item => item.dataset.messageId === saved.messageId)
      if (row) element.scrollTop += row.getBoundingClientRect().top - element.getBoundingClientRect().top - saved.offset
    } else element.scrollTop = saved?.top ?? 0
    restoredRef.current = true
  }, [ready, positionsRef, scope, viewportRef, restoredRef, scrollToMessage])
  return null
}
function ConversationScroller({ scope, positionsRef, ready, children }: { scope: string; positionsRef: RefObject<ScrollPositions>; ready: boolean; children: ReactNode }) {
  if (!ready) return null
  return <ReadyConversationScroller scope={scope} positionsRef={positionsRef}>{children}</ReadyConversationScroller>
}
function ReadyConversationScroller({ scope, positionsRef, children }: { scope: string; positionsRef: RefObject<ScrollPositions>; children: ReactNode }) {
  const viewportRef = useRef<HTMLDivElement>(null)
  const restoredRef = useRef(false)
  return <MessageScrollerProvider defaultScrollPosition="start"><MessageScroller className="min-h-40 flex-1"><MessageScrollerViewport ref={viewportRef} preserveScrollOnPrepend onScroll={event => { if (restoredRef.current) positionsRef.current.set(scope, capturePosition(event.currentTarget)) }}><MessageScrollerContent>{children}</MessageScrollerContent></MessageScrollerViewport><RestoreConversation viewportRef={viewportRef} scope={scope} positionsRef={positionsRef} ready={true} restoredRef={restoredRef} /></MessageScroller></MessageScrollerProvider>
}
const client = createHostedClient()
export function HostedWorkspace({ tenant, principal, intent, setIntent, onUnauthorized, initialSelection, onThreadChange, onPanelChange, externalNavigation = false, accountRevision = 0 }: { accountRevision?: string | number; externalNavigation?: boolean; tenant: string; principal: string; intent: Intent | null; setIntent: (value: Intent | null) => void; onUnauthorized: () => void; initialSelection?: { channelId?: string; threadId?: string; panel?: ChannelDetailPanel }; onThreadChange?: (channelId: string, threadId?: string, panel?: ChannelDetailPanel) => void; onPanelChange?: (channelId: string, panel: ChannelDetailPanel) => void }) {
  const query = useQueryClient(); const [channel, setChannel] = useState(''); const [thread, setThread] = useState(''); const [name, setName] = useState(''); const [title, setTitle] = useState(''); const [text, setText] = useState(''); const [objective, setObjective] = useState(''); const [channelDrafts, setChannelDrafts] = useState<Record<string, string>>({}); const [targetIndex, setTargetIndex] = useState(''); const [pending, setPending] = useState(false); const [error, setError] = useState(''); const [mainView, setMainView] = useState<MainView>(() => parseMainView(initialSelection?.panel)); const [replyRoot, setReplyRoot] = useState(''); const [memberFocus, setMemberFocus] = useState<MemberFocus | null>(null)
  const base = ['hosted', principal, tenant, accountRevision] as const
  const channels = useQuery({ queryKey: [...base, 'channels'], queryFn: ({ signal }) => client.channels(tenant, signal), retry: false })
  const members = useQuery({ queryKey: [...base, channel, 'members'], enabled: Boolean(channel), queryFn: async ({ signal }) => { try { return await client.members(tenant, channel, signal) } catch (failure) { if (!signal.aborted) query.setQueryData([...base, channel, 'members'], null); throw failure } }, retry: false })
  const channelTasks = useQuery({ queryKey: [...base, channel, 'tasks'], enabled: Boolean(channel), queryFn: async ({ signal }) => { try { return await client.tasks(tenant, channel, signal) } catch (failure) { if (!signal.aborted) query.setQueryData([...base, channel, 'tasks'], null); throw failure } }, retry: false, refetchInterval: 3000 })
  const channelMessages = useInfiniteQuery({ queryKey: [...base, channel, 'channel-messages'], enabled: Boolean(channel), retry: false, initialPageParam: null as string | null, queryFn: ({ pageParam, signal }) => client.channelMessages(tenant, channel, pageParam, signal), getNextPageParam: last => last.previousCursor ?? undefined })
  const threads = useQuery({ queryKey: [...base, channel, 'threads'], enabled: Boolean(channel), queryFn: ({ signal }) => client.threads(tenant, channel, signal), retry: false, refetchInterval: 3000 })
  const messages = useQuery({ queryKey: [...base, thread, 'messages'], enabled: Boolean(thread), queryFn: async ({ signal }) => {
    const existing = query.getQueryData<HostedMessage[]>([...base, thread, 'messages']) ?? []
    const collected = [...existing]
    let cursor = existing.at(-1)?.id
    for (let page = 0; page < 20; page++) {
      const response = await client.messagePage(tenant, thread, cursor ? { after: cursor } : {}, signal)
      const seen = new Set(collected.map(item => item.id))
      collected.push(...response.messages.filter(item => { if (seen.has(item.id)) return false; seen.add(item.id); return true }))
      if (!response.cursor) break
      cursor = response.cursor
    }
    return collected
  }, retry: false, refetchInterval: 3000 })
  const task = useQuery({ queryKey: [...base, thread, 'task'], enabled: Boolean(thread), queryFn: ({ signal }) => client.getTask(tenant, thread, signal), retry: false, refetchInterval: 3000 })
  const [historyEndThread, setHistoryEndThread] = useState<string | null>(null)
  const historyEnd = historyEndThread === thread
  const [loadingHistory, setLoadingHistory] = useState(false)
  const loadThreadHistory = async () => {
    const first = messages.data?.[0]?.id
    if (!first || loadingHistory) return
    setLoadingHistory(true)
    try {
      const page = await client.messagePage(tenant, thread, { before: first })
      query.setQueryData<HostedMessage[]>([...base, thread, 'messages'], old => {
        const seen = new Set((old ?? []).map(item => item.id))
        return [...page.messages.filter(item => { if (seen.has(item.id)) return false; seen.add(item.id); return true }), ...(old ?? [])]
      })
      if (!page.cursor) setHistoryEndThread(thread)
    } catch { setError('Earlier messages unavailable') }
    finally { setLoadingHistory(false) }
  }
  const targets = useQuery({ queryKey: [...base, channel, 'targets'], enabled: Boolean(channel), queryFn: ({ signal }) => client.targets(tenant, channel, signal), retry: false })
  useEffect(() => {
    if (!channel) return
    const controller = new AbortController()
    const key = ['hosted', principal, tenant, accountRevision, channel, 'channel-messages']
    let running = false
    const catchUp = async () => {
      if (running) return
      const current = query.getQueryData<InfiniteData<{ messages: ChannelMessage[]; previousCursor: string | null }, string | null>>(key)
      let cursor = current?.pages[0]?.messages.at(-1)?.id
      if (!cursor) { void query.invalidateQueries({ queryKey: key }); return }
      running = true
      try {
        const incoming: ChannelMessage[] = []
        for (let page = 0; page < 20; page++) {
          const response = await client.channelMessagesAfter(tenant, channel, cursor, controller.signal)
          incoming.push(...response.messages)
          if (!response.nextCursor) break
          cursor = response.nextCursor
        }
        if (incoming.length && !controller.signal.aborted) query.setQueryData<InfiniteData<{ messages: ChannelMessage[]; previousCursor: string | null }, string | null>>(key, old => {
          if (!old?.pages.length) return old
          const seen = new Set(old.pages.flatMap(page => page.messages.map(item => item.id)))
          const added = incoming.filter(item => { if (seen.has(item.id)) return false; seen.add(item.id); return true })
          return { ...old, pages: [{ ...old.pages[0], messages: [...old.pages[0].messages, ...added] }, ...old.pages.slice(1)] }
        })
      } catch { /* The next poll retries; existing messages remain visible. */ }
      finally { running = false }
    }
    const timer = setInterval(() => { void catchUp() }, 3000)
    return () => { controller.abort(); clearInterval(timer) }
  }, [tenant, principal, accountRevision, channel, query])
  const alive = useRef(true)
  const latestRoute = useRef<{channel: string; requested?: string}>({channel: '', requested: undefined})
  useEffect(() => { latestRoute.current = {channel, requested: initialSelection?.channelId} }, [channel, initialSelection?.channelId])
  const positionsRef = useRef<ScrollPositions>(new Map())
  const positionScope = JSON.stringify([principal, tenant, accountRevision])
  useEffect(() => { positionsRef.current.clear() }, [positionScope])
  const selectionApplied = useRef({ channel: '', thread: '' })
  useEffect(() => {
    if (!externalNavigation) {
      const next = initialSelection?.channelId
      if (!next || selectionApplied.current.channel === next || !channels.isSuccess || channels.isFetching || channels.error || intent || !channels.data.some(item => item.id === next)) return
      let current = true
      queueMicrotask(() => { if (current && alive.current) { selectionApplied.current.channel = next; selectionApplied.current.thread = ''; setChannel(next); setThread(''); setTargetIndex('') } })
      return () => { current = false }
    }
    if (!channels.isSuccess || channels.isFetching || channels.error || intent) return
    const next = initialSelection?.channelId
    const authorized = next && channels.data.some(item => item.id === next) ? next : ''
    if (authorized === channel) return
    let current = true
    queueMicrotask(() => { if (current && alive.current) { setChannel(authorized); setThread(''); setTargetIndex('') } })
    return () => { current = false }
  }, [externalNavigation, initialSelection?.channelId, channels.data, channels.isSuccess, channels.isFetching, channels.error, intent, channel])
  useEffect(() => {
    const requested = initialSelection?.threadId
    if (!externalNavigation) {
      const scoped = JSON.stringify([initialSelection?.channelId, requested])
      if (!requested || selectionApplied.current.thread === scoped || channel !== initialSelection?.channelId || !threads.isSuccess || threads.isFetching || threads.error || intent) return
      let current = true
      if (threads.data.some(item => item.id === requested)) queueMicrotask(() => { if (current && alive.current) { selectionApplied.current.thread = scoped; setThread(requested) } })
      return () => { current = false }
    }
    if (channel !== (initialSelection?.channelId ?? '') || intent) return
    if (!requested) {
      if (!thread) return
      let current = true
      queueMicrotask(() => { if (current && alive.current) setThread('') })
      return () => { current = false }
    }
    if (!threads.isSuccess || threads.isFetching || threads.error) return
    const authorized = threads.data.some(item => item.id === requested) ? requested : ''
    if (authorized === thread) return
    let current = true
    queueMicrotask(() => { if (current && alive.current) setThread(authorized) })
    return () => { current = false }
  }, [externalNavigation, initialSelection?.channelId, initialSelection?.threadId, channel, thread, threads.data, threads.isSuccess, threads.isFetching, threads.error, intent])
  function chooseThread(next: string) {
    if (next && (!threads.isSuccess || threads.isFetching || threads.error || !threads.data.some(item => item.id === next))) return
    if (next) { setReplyRoot(''); setMainView('chat') }
    if (externalNavigation) {
      if (next) onThreadChange?.(channel, next)
      else onThreadChange?.(channel, undefined)
    } else setThread(next)
  }
  function choosePanel(panel: MainView) {
    setReplyRoot('')
    setMainView(panel)
    if (thread) {
      if (externalNavigation) onThreadChange?.(channel, undefined, panel === 'chat' ? undefined : panel)
      else setThread('')
    } else if (externalNavigation && channel) {
      if (panel === 'chat') onThreadChange?.(channel, undefined)
      else onPanelChange?.(channel, panel)
    }
  }
  function closeThread() {
    setReplyRoot('')
    setMainView('chat')
    if (thread) {
      if (externalNavigation) onThreadChange?.(channel, undefined)
      else setThread('')
    }
  }
  const panelRoute = JSON.stringify([initialSelection?.panel, initialSelection?.threadId, channel])
  const [previousPanelRoute, setPreviousPanelRoute] = useState(panelRoute)
  if (previousPanelRoute !== panelRoute) {
    setPreviousPanelRoute(panelRoute)
    if (!initialSelection?.threadId) setMainView(parseMainView(initialSelection?.panel))
  }

  function openReplies(rootId: string) {
    const match = threads.data?.find(item => item.rootMessageId === rootId)
    if (match) chooseThread(match.id)
    else { setReplyRoot(rootId); setMainView('chat') }
  }
  function openMember(author: ChatActor) {
    const match = members.data?.find(item => item.kind === author.kind && item.actorId === author.actorId && item.ownerPrincipalId === author.ownerPrincipalId)
      ?? ({ ...author, role: 'member' } satisfies ChannelMember)
    setMemberFocus(match)
  }
  const channelStream = channel ? ([...(channelMessages.data?.pages ?? [])].reverse().flatMap(page => page.messages) as ChannelMessage[]) : []
  const replyThreadMessages = replyRoot ? channelStream.filter(item => item.id === replyRoot || item.replyToMessageId === replyRoot) : []

  useEffect(() => { alive.current = true; return () => { alive.current = false } }, [])
  const accessError = [channels.error, members.error, channelTasks.error, channelMessages.error, threads.error, messages.error, task.error, targets.error].find(value => value instanceof HostedError && value.status === 401)
  const handled = useRef<unknown>(null)
  useEffect(() => { if (accessError && handled.current !== accessError) { handled.current = accessError; onUnauthorized() } }, [accessError, onUnauthorized])
  const running = useRef(false)
  async function run(request: Intent) {
    // A click pair can arrive before React re-renders the disabled button;
    // the ref makes the guard synchronous so one intent is submitted once.
    if (running.current || pending || request.principal !== principal || request.tenant !== tenant) return
    running.current = true
    setPending(true); setError(''); setIntent(request)
    try {
      if (request.kind === 'channel') await client.createChannel(request.tenant, request.value, request.key)
      let createdThread: string | undefined
      if (request.kind === 'thread') createdThread = (await client.createThread(request.tenant, request.channel, request.value, request.key)).id
      if (request.kind === 'channel-message') await client.sendChannelMessage(request.tenant, request.channel, request.value, request.key)
      if (request.kind === 'message') await client.sendMessage(request.tenant, request.thread, request.value, request.key)
      if (request.kind === 'task') await client.createTask(request.tenant, request.thread, request.value, 'required', request.key)
      if (request.kind === 'dispatch' && request.target && request.revision) await client.dispatch(request.tenant, request.thread, request.target.nodeId, request.target.grantId, request.revision, request.key)
      if (!alive.current) return
      setIntent(null); if (request.kind === 'channel-message') setChannelDrafts(previous => ({ ...previous, [request.channel]: '' })); setName(''); setTitle(''); setText(''); setObjective(''); await query.invalidateQueries({ queryKey: base }); if (createdThread && alive.current && latestRoute.current.channel === request.channel && (!externalNavigation || latestRoute.current.requested === request.channel)) { const fresh = await threads.refetch(); if (alive.current && latestRoute.current.channel === request.channel && (!externalNavigation || latestRoute.current.requested === request.channel) && !fresh.isError && fresh.data?.some(item => item.id === createdThread && item.channelId === request.channel)) { if (externalNavigation) onThreadChange?.(request.channel, createdThread); else setThread(createdThread) } }
    } catch (failure) {
      if (!alive.current) return
      if (failure instanceof HostedError && failure.status === 401) onUnauthorized()
      if (failure instanceof HostedError && failure.status && failure.status < 500) { setIntent(null); setError(`Request rejected (HTTP ${failure.status}). Refresh before trying again.`) }
      else setError('The result is unknown. Retry the same request to recover it.')
    } finally { running.current = false; if (alive.current) setPending(false) }
  }
  const start = (kind: Intent['kind'], value: string, extra: Partial<Intent> = {}) => { if (!intent && value.trim()) void run({ principal, tenant, channel, thread, kind, value, key: crypto.randomUUID(), ...extra }) }
  const canReview = !members.error && !members.isFetching && members.isSuccess && members.data?.some(member => member.kind === 'user' && member.actorId === principal && (member.role === 'owner' || member.role === 'reviewer'))
  async function review(approve: boolean) {
    const current = task.data
    if (!canReview || !current || current.state !== 'awaiting_review' || !current.resultDigest || intent || pending) return
    setPending(true); setError(''); setIntent({ principal, tenant, channel, thread, kind: 'review', key: '', value: '', revision: current.revision, resultDigest: current.resultDigest, approve })
    try { await client.review(tenant, thread, current.revision, current.resultDigest, approve); if (alive.current) { setIntent(null); await task.refetch() } }
    catch (failure) { if (alive.current) { if (failure instanceof HostedError && failure.status && failure.status < 500) setIntent(null); setError(failure instanceof HostedError && failure.status === 409 ? 'The result changed. Review the refreshed result before deciding.' : 'Review result may be unknown. Refresh before deciding again.'); await task.refetch() } }
    finally { if (alive.current) setPending(false) }
  }
  const membership = !members.error && members.data?.find(m => m.kind === 'user' && m.actorId === principal && m.ownerPrincipalId === principal)
  const humanRole = membership && (membership.role === 'owner' || membership.role === 'reviewer' || membership.role === 'member') ? membership.role : null
  const disabled = pending || Boolean(intent)
  const channelName = channels.data?.find(item => item.id === channel)?.name ?? 'Channels'
  if ([channels.error, members.error, channelTasks.error, channelMessages.error, threads.error, messages.error, task.error, targets.error].some(value => value instanceof HostedError && (value.status === 401 || value.status === 403))) return <div className="flex min-w-0 flex-1 flex-col gap-2 overflow-auto p-3 text-sm"><h1 className="text-sm font-medium">Channels</h1><Alert variant="destructive"><AlertTitle>Access unavailable</AlertTitle><AlertDescription>Refresh your access to continue.</AlertDescription></Alert><Button size="sm" variant="outline" className="self-start" onClick={() => { void query.invalidateQueries({ queryKey: base }) }}>Refresh workspace</Button></div>
  const membersMenu = channel ? (
    <DropdownMenu>
      <DropdownMenuTrigger render={<Button type="button" variant="ghost" size="sm" className="h-8 gap-1 px-2 text-sm font-medium" aria-label={`Channel members for ${channelName}`} />}>
        {channelName}
        <ChevronsUpDownIcon className="opacity-60" />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="min-w-56">
        <DropdownMenuGroup>
          <DropdownMenuLabel>Members</DropdownMenuLabel>
          <DropdownMenuSeparator />
          {members.isFetching && <p className="px-2 py-1 text-xs text-muted-foreground" role="status">Loading members…</p>}
          {members.error && <p className="px-2 py-1 text-xs text-destructive">Members unavailable</p>}
          {!members.error && !members.isFetching && (members.data?.length ?? 0) === 0 && <p className="px-2 py-1 text-xs text-muted-foreground">No members</p>}
          {!members.error && members.data?.map(member => (
            <DropdownMenuItem
              key={JSON.stringify([member.kind, member.actorId, member.sessionRef])}
              className="gap-2 text-xs"
              onClick={() => openMember(member)}
              onSelect={() => openMember(member)}
            >
              {member.kind === 'agent' && <MemberAgentStatusDot tenant={tenant} member={member} targets={!targets.error ? targets.data : undefined} />}
              <span className="min-w-0 truncate">
                {member.kind === 'agent' ? 'Agent' : 'User'} · {member.actorId}
                <span className="text-muted-foreground"> · {member.role}</span>
              </span>
            </DropdownMenuItem>
          ))}
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  ) : <h1 className="text-sm font-medium">{channelName}</h1>
  const threadPanel = <>
    <Button size="sm" variant="outline" className="h-7 self-start" onClick={closeThread}>Close</Button>
    {thread ? <>
      <h2 className="text-xs font-medium text-muted-foreground">Messages</h2>{messages.error && <Alert variant="destructive"><AlertTitle>Messages unavailable</AlertTitle></Alert>}
      {messages.data && messages.data.length >= 50 && !historyEnd && <Button size="sm" variant="outline" disabled={loadingHistory} onClick={() => { void loadThreadHistory() }}>Load earlier messages</Button>}
      <ConversationScroller key={JSON.stringify([positionScope, channel, thread])} scope={JSON.stringify([positionScope, "thread", channel, thread])} positionsRef={positionsRef} ready={messages.isSuccess}>{(!messages.error ? messages.data : undefined)?.map(item => <MessageScrollerItem key={item.id} messageId={item.id} style={{ contentVisibility: 'visible' }}><ChatEntry author={item.author} body={item.body} /></MessageScrollerItem>)}</ConversationScroller>
      <form onSubmit={e => { e.preventDefault(); start('message', text) }}><FieldGroup><Field><FieldLabel htmlFor="message-body">Message</FieldLabel><Input id="message-body" className="h-8" disabled={disabled} value={text} onChange={e => setText(e.target.value)} /></Field><Button size="sm" disabled={disabled || !text.trim()} type="submit">Send</Button></FieldGroup></form>
      {humanRole && <HumanRequests tenantId={tenant} channelId={channel} threadId={thread} principal={principal} accountRevision={accountRevision} identityKind="user" role={humanRole} onUnauthorized={onUnauthorized} authorizeAction={async (signal,reviewers) => {
        const [cs,ms,ts] = await Promise.all([channels.refetch({cancelRefetch:false}),members.refetch({cancelRefetch:false}),threads.refetch({cancelRefetch:false})])
        const m = ms.data?.find(x => x.kind === 'user' && x.actorId === principal && x.ownerPrincipalId === principal)
        return !signal.aborted && !cs.isError && !ms.isError && !ts.isError && !!cs.data?.some(x => x.id === channel) && !!ts.data?.some(x => x.id === thread) && !!m && (reviewers ? (m.role === 'owner' || m.role === 'reviewer') : ['owner','reviewer','member'].includes(m.role))
      }} />}
      <h2 className="text-xs font-medium text-muted-foreground">Task</h2>{task.isLoading && <p role="status" className="text-xs">Loading task…</p>}{task.error instanceof HostedError && task.error.status !== 404 && <Alert variant="destructive"><AlertTitle>Task unavailable</AlertTitle></Alert>}{task.error instanceof HostedError && task.error.status === 404 && <form onSubmit={e => { e.preventDefault(); start('task', objective) }}><FieldGroup><Field><FieldLabel htmlFor="task-objective">Objective</FieldLabel><Input id="task-objective" className="h-8" disabled={disabled} value={objective} onChange={e => setObjective(e.target.value)} /></Field><Button size="sm" disabled={disabled || !objective.trim()} type="submit">Create task</Button></FieldGroup></form>}
      {!task.error && task.data && <><p className="text-sm">{task.data.objective} · {task.data.state}</p>{task.data.result !== null && <p className="whitespace-pre-wrap text-sm">{task.data.result}</p>}{task.data.state === 'ready' && <><h3 className="text-xs font-medium">Execution target</h3>{targets.error && <Alert variant="destructive"><AlertTitle>Targets unavailable</AlertTitle></Alert>}<div className="flex flex-col gap-1">{(!targets.error ? targets.data : undefined)?.map(item => <Button key={JSON.stringify([item.nodeId, item.grantId])} size="sm" variant={targetIndex === JSON.stringify([item.nodeId, item.grantId, item.revision]) ? 'secondary' : 'outline'} className="h-8 justify-start text-xs" disabled={disabled} onClick={() => setTargetIndex(JSON.stringify([item.nodeId, item.grantId, item.revision]))}>{item.nodeId} · {item.sessionRef} · expires {new Date(item.expiresAt * 1000).toISOString()}</Button>)}</div><Button size="sm" disabled={disabled || Boolean(targets.error) || targets.isFetching || targetIndex === '' || !targets.data?.some(item => JSON.stringify([item.nodeId, item.grantId, item.revision]) === targetIndex && item.expiresAt > targets.dataUpdatedAt / 1000)} onClick={() => { const target = targets.data?.find(item => JSON.stringify([item.nodeId, item.grantId, item.revision]) === targetIndex); if (target && !targets.error && !targets.isFetching && target.expiresAt > Date.now() / 1000 && task.data) start('dispatch', task.data.objective, { target, revision: task.data.revision }) }}>Dispatch</Button></>}{task.data.state === 'awaiting_review' && task.data.resultDigest && canReview && <div className="flex gap-1"><Button size="sm" disabled={disabled} onClick={() => void review(true)}>Approve</Button><Button size="sm" variant="outline" disabled={disabled} onClick={() => void review(false)}>Reject</Button></div>}</>}
    </> : <>
      <h2 className="text-xs font-medium text-muted-foreground">Replies</h2>
      {groupChannelMessages(replyThreadMessages).map(row => <ChannelChatEntry key={row.message.id} message={row.message} showHeader={row.showHeader} replyCount={0} />)}
      {replyThreadMessages.length === 0 && <Empty><EmptyHeader><EmptyTitle>No replies</EmptyTitle></EmptyHeader></Empty>}
    </>}
  </>
  const showingThread = Boolean(thread || replyRoot)
  const activeView: MainView = showingThread ? 'chat' : mainView
  const panelBody = activeView === 'superagent' ? <ChannelSuperAgentPanel tenant={tenant} channelId={channel} channelName={channelName} onUnauthorized={onUnauthorized} />
    : activeView === 'files' ? <ChannelFilesPanel />
    : activeView === 'kanban' ? <ChannelKanbanPanel tasks={!channelTasks.error ? channelTasks.data : undefined} loading={channelTasks.isLoading} error={Boolean(channelTasks.error)} onOpenThread={chooseThread} />
    : null
  const channelChrome = <>
    {channels.isLoading && <p role="status" className="text-xs">Loading channels…</p>}{channels.error && <Alert variant="destructive"><AlertTitle>Channels unavailable</AlertTitle></Alert>}
    {!externalNavigation && <div className="flex flex-wrap gap-1">{!channels.error && channels.data?.map(item => <Button key={item.id} size="sm" variant={channel === item.id ? 'secondary' : 'outline'} className="h-7" disabled={disabled} onClick={() => { setChannel(item.id); setThread(''); setTargetIndex(''); setMainView('chat'); setMemberFocus(null); setReplyRoot('') }}>{item.name}</Button>)}</div>}
    {!externalNavigation && <form onSubmit={e => { e.preventDefault(); start('channel', name) }}><FieldGroup><Field><FieldLabel htmlFor="channel-name">New channel</FieldLabel><Input id="channel-name" className="h-8" value={name} disabled={disabled} onChange={e => setName(e.target.value)} /></Field><Button size="sm" disabled={disabled || !name.trim()} type="submit">Create channel</Button></FieldGroup></form>}
    {externalNavigation && <Dialog><DialogTrigger render={<Button className="h-7 self-start" size="sm" variant="outline" disabled={disabled} />}>New channel</DialogTrigger><DialogContent><DialogTitle>New channel</DialogTitle><DialogDescription>Create a channel in this organization.</DialogDescription><form onSubmit={e => { e.preventDefault(); start('channel', name) }}><FieldGroup><Field><FieldLabel htmlFor="channel-name">Channel name</FieldLabel><Input id="channel-name" className="h-8" value={name} disabled={disabled} onChange={e => setName(e.target.value)} /></Field><Button size="sm" disabled={disabled || !name.trim()} type="submit">Create channel</Button></FieldGroup></form></DialogContent></Dialog>}
    {channel && <>
      {channelTasks.data?.some(item => item.state === 'awaiting_review') && <h2 className="text-xs font-medium text-muted-foreground">Awaiting review</h2>}
      {channelTasks.isLoading && <p role="status" className="text-xs">Loading tasks…</p>}
      {channelTasks.error && <Alert variant="destructive"><AlertTitle>Tasks unavailable</AlertTitle></Alert>}
      {!channelTasks.error && !channelTasks.isFetching && channelTasks.data?.filter(item => item.state === 'awaiting_review').map(item => <Button key={item.threadId} size="sm" variant="outline" className="h-7 justify-start text-xs" disabled={disabled || !threads.isSuccess || threads.isFetching || Boolean(threads.error) || !threads.data?.some(threadItem => threadItem.id === item.threadId)} onClick={() => chooseThread(item.threadId)}>{item.objective}</Button>)}
      {!externalNavigation && <><h2 className="text-xs font-medium text-muted-foreground">Threads</h2>{threads.error && <Alert variant="destructive"><AlertTitle>Threads unavailable</AlertTitle></Alert>}<div className="flex flex-wrap gap-1">{(!threads.error ? threads.data : undefined)?.map(item => <Button key={item.id} size="sm" variant={thread === item.id ? 'secondary' : 'outline'} className="h-7" disabled={disabled} onClick={() => chooseThread(item.id)}>{item.title}</Button>)}</div><form onSubmit={e => { e.preventDefault(); start('thread', title) }}><FieldGroup><Field><FieldLabel htmlFor="thread-title">New thread</FieldLabel><Input id="thread-title" className="h-8" disabled={disabled} value={title} onChange={e => setTitle(e.target.value)} /></Field><Button size="sm" disabled={disabled || !title.trim()} type="submit">Create thread</Button></FieldGroup></form></>}
      {externalNavigation && <Dialog><DialogTrigger render={<Button className="h-7 self-start" size="sm" variant="outline" disabled={disabled} />}>New thread</DialogTrigger><DialogContent><DialogTitle>New thread</DialogTitle><DialogDescription>Start a discussion in this channel.</DialogDescription><form onSubmit={e => { e.preventDefault(); start('thread', title) }}><FieldGroup><Field><FieldLabel htmlFor="thread-title">Thread title</FieldLabel><Input id="thread-title" className="h-8" disabled={disabled} value={title} onChange={e => setTitle(e.target.value)} /></Field><Button size="sm" disabled={disabled || !title.trim()} type="submit">Create thread</Button></FieldGroup></form></DialogContent></Dialog>}
    </>}
  </>
  const chatBody = channel ? <section aria-label="Channel conversation" className="flex min-h-48 min-w-0 flex-1 flex-col gap-2">{channelMessages.error && <Alert variant="destructive"><AlertTitle>Messages unavailable</AlertTitle></Alert>}{(channelMessages.hasNextPage || (channelMessages.data?.pages.length ?? 0) > 1) && <Button size="sm" variant="outline" className="h-7 self-start" disabled={channelMessages.isFetchingNextPage || !channelMessages.hasNextPage} onClick={() => void channelMessages.fetchNextPage()}>{channelMessages.hasNextPage ? 'Load earlier messages' : 'No earlier messages'}</Button>}{!channelMessages.error && <ConversationScroller key={JSON.stringify([positionScope, channel])} scope={JSON.stringify([positionScope, "channel", channel])} positionsRef={positionsRef} ready={channelMessages.isSuccess}>{groupChannelMessages(channelStream).map(row => <MessageScrollerItem key={row.message.id} messageId={row.message.id} style={{ contentVisibility: 'visible' }}><ChannelChatEntry message={row.message} showHeader={row.showHeader} replyCount={row.replyCount} onOpenReplies={openReplies} onAuthorClick={openMember} /></MessageScrollerItem>)}</ConversationScroller>}<form onSubmit={event => { event.preventDefault(); start('channel-message', channelDrafts[channel] ?? '') }}><FieldGroup><Field><FieldLabel htmlFor="channel-message">Message channel</FieldLabel><Input id="channel-message" className="h-8" disabled={disabled || Boolean(channelMessages.error)} value={channelDrafts[channel] ?? ''} onChange={event => setChannelDrafts(previous => ({ ...previous, [channel]: event.target.value }))} /></Field><Button size="sm" disabled={disabled || Boolean(channelMessages.error) || !(channelDrafts[channel] ?? '').trim()} type="submit">Send to channel</Button></FieldGroup></form></section> : null
  return <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-2 overflow-hidden p-2 text-sm"><header className="flex h-8 items-center justify-between gap-2">{membersMenu}<Button size="sm" variant="outline" className="h-7" onClick={() => { void channels.refetch(); if (channel) { void threads.refetch(); void members.refetch(); void channelTasks.refetch(); void channelMessages.refetch(); void targets.refetch() }; if (thread) { void messages.refetch(); void task.refetch() } }}>Refresh workspace</Button></header>
    {error && <Alert variant="destructive"><AlertTitle>Request</AlertTitle><AlertDescription>{error}</AlertDescription></Alert>}
    {members.error && channel && <Alert variant="destructive"><AlertTitle>Members unavailable</AlertTitle></Alert>}
    {intent && <Alert><AlertTitle>Request awaiting confirmation</AlertTitle><AlertDescription>{intent.kind === 'review' ? 'Refresh the task to inspect the result before taking further action.' : <Button size="sm" disabled={pending || intent.principal !== principal || intent.tenant !== tenant} onClick={() => void run(intent)}>Retry same request</Button>}</AlertDescription></Alert>}
    {!externalNavigation && channel && !showingThread && (
      <Tabs value={activeView} onValueChange={value => { if (value === 'chat' || value === 'superagent' || value === 'files' || value === 'kanban') choosePanel(value) }} className="shrink-0">
        <TabsList aria-label="Channel view" className="h-8">
          <TabsTrigger value="chat" className="text-xs">Chat</TabsTrigger>
          <TabsTrigger value="superagent" className="text-xs">Super Agent</TabsTrigger>
          <TabsTrigger value="files" className="text-xs">Files</TabsTrigger>
          <TabsTrigger value="kanban" className="text-xs">Tasks</TabsTrigger>
        </TabsList>
      </Tabs>
    )}
    <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-2 overflow-auto lg:flex-row lg:overflow-hidden">
      <section aria-label="Channel" className={`flex min-h-0 min-w-0 flex-col gap-2 lg:overflow-auto ${showingThread ? 'flex-[1.4]' : 'flex-1'}`}>
        {channelChrome}
        {(showingThread || activeView === 'chat') && chatBody}
        {!showingThread && activeView !== 'chat' && channel && <div className="flex min-h-0 flex-1 flex-col gap-2 overflow-auto">{panelBody}</div>}
        {!channel && <Empty><EmptyHeader><EmptyTitle>Select a channel</EmptyTitle></EmptyHeader></Empty>}
      </section>
      {showingThread && <aside aria-label="Thread" className="flex min-h-0 min-w-0 flex-1 flex-col gap-2 border-t p-2 text-sm lg:overflow-auto lg:border-t-0 lg:border-l">{threadPanel}</aside>}
    </div>
    <Sheet open={Boolean(memberFocus)} onOpenChange={open => { if (!open) setMemberFocus(null) }}>
      <SheetContent side="right" className="w-full max-w-md overflow-auto p-3 sm:max-w-md">
        <SheetHeader className="sr-only">
          <SheetTitle>{memberFocus?.kind === 'agent' ? 'Session details' : 'Member details'}</SheetTitle>
        </SheetHeader>
        {memberFocus && (
          <ChannelMemberDetail
            tenant={tenant}
            member={memberFocus}
            targets={!targets.error ? targets.data : undefined}
            tasks={!channelTasks.error ? channelTasks.data : undefined}
            onBack={() => setMemberFocus(null)}
          />
        )}
      </SheetContent>
    </Sheet>
  </div>
}
