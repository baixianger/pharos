import { createPortal } from 'react-dom'
import { useEffect, useId, useMemo, useRef, useState } from 'react'
import { Button } from '@/components/ui/button'
import { toast } from '@/components/ui/sonner'
import { Input } from '@/components/ui/input'
import { Alert, AlertTitle } from '@/components/ui/alert'
import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { Skeleton } from '@/components/ui/skeleton'
import { Field, FieldGroup, FieldLabel } from '@/components/ui/field'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { Message, MessageContent } from '@/components/ui/message'
import { Bubble, BubbleContent } from '@/components/ui/bubble'
import { MessageScrollerProvider, MessageScroller, MessageScrollerContent, MessageScrollerViewport, MessageScrollerItem } from '@/components/ui/message-scroller'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { FeedbackEntry } from '@/features/feedback-entry'
import { Dialog, DialogContent, DialogDescription, DialogTitle, DialogTrigger } from '@/components/ui/dialog'
import { HumanBoard, type HumanBoardProps } from '@/features/human-board'
import { createSuperAgentClient, DeskError, pendingStorageKey, readPending, writePending, clearPending, type Consent, type DirectMessage, type RunInfo, type SuperAgent, type SuperAgentClient } from '@/data/superagent-desk'
type Channel = { id: string; name: string; threads?: { id: string; title: string }[] }
export type SuperAgentDeskProps = { tenant: string; account: string; principal: string; authRevision: string | number; channels: Channel[]; onOpenThread: (channelId: string, threadId: string) => void; onUnauthorized?: () => void; client?: SuperAgentClient; boardClient?: HumanBoardProps['client']; navigationTarget?: HTMLElement | null }
export function SuperAgentDesk(p: SuperAgentDeskProps) { return <Desk key={JSON.stringify([p.tenant,p.account,p.principal,p.authRevision])} {...p} /> }
function Desk({ tenant, account, principal, authRevision, channels, onOpenThread, onUnauthorized, client, boardClient, navigationTarget }: SuperAgentDeskProps) {
  const api = useMemo(() => client ?? createSuperAgentClient(), [client])
  const [agents,setAgents] = useState<SuperAgent[] | null>(null); const [error,setError] = useState(false); const [selected,setSelected] = useState(''); const [board,setBoard] = useState(false)
  useEffect(() => { const a = new AbortController(); let timer: ReturnType<typeof setTimeout>; const refresh = async () => { try { const v = await api.list(tenant,a.signal); if (!a.signal.aborted) { setAgents(v); setError(false) } } catch (e) { if (!a.signal.aborted) { setError(true); if (e instanceof DeskError && e.status === 401) onUnauthorized?.() } } finally { if (!a.signal.aborted) timer=setTimeout(refresh,15000) } }; void refresh(); return () => { a.abort(); clearTimeout(timer) } }, [api,tenant,onUnauthorized])
  const agent = agents?.find(a => a.channelId === selected)
  const navigation = <nav aria-label="SuperAgents" className="flex flex-col gap-1">{agents === null && !error && <Skeleton className="h-7 w-32" />}{error && <Alert><AlertTitle>SuperAgents unavailable</AlertTitle></Alert>}{agents?.length === 0 && <Empty className="border-0 p-2"><EmptyHeader><EmptyTitle className="text-sm">No configured SuperAgents</EmptyTitle></EmptyHeader></Empty>}{agents?.map(a => <Button key={a.channelId} size="sm" className="h-7 justify-start text-xs" variant={selected === a.channelId && !board ? 'default' : 'ghost'} onClick={() => { setSelected(a.channelId); setBoard(false) }}>{channels.find(c => c.id === a.channelId)?.name ?? a.channelId}</Button>)}<Button size="sm" className="h-7" variant={board ? 'default' : 'outline'} onClick={() => setBoard(true)}>Human board</Button></nav>
  return <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-2 text-sm">{navigationTarget ? createPortal(navigation,navigationTarget) : navigation}<main className={board ? "min-h-0 min-w-0 flex-1 overflow-auto" : "flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden"}>{board ? <HumanBoard tenant={tenant} identity={{principal,kind:'user'}} accountRevision={JSON.stringify([account,authRevision])} onOpenThread={onOpenThread} onUnauthorized={onUnauthorized} client={boardClient} /> : !agent && <Empty className="border-0 p-2"><EmptyHeader><EmptyTitle className="text-sm">Select a SuperAgent</EmptyTitle></EmptyHeader></Empty>}{agents?.map(item => <div key={item.channelId} className={board || item.channelId !== selected ? "hidden" : "flex min-h-0 flex-1 flex-col"} hidden={board || item.channelId !== selected}><Conversation tenant={tenant} agent={item} channel={channels.find(c => c.id === item.channelId)} api={api} account={account} principal={principal} authRevision={authRevision} onUnauthorized={onUnauthorized} /></div>)}</main></div>
}
function Conversation({tenant,agent,channel,api,account,principal,authRevision,onUnauthorized}: {tenant:string; agent:SuperAgent; channel?:Channel; api:SuperAgentClient; account:string; principal:string; authRevision:string|number; onUnauthorized?:()=>void}) {
  const messageId = useId()
  const [storageKey, setStorageKey] = useState<string | null>(null)
  const [requestKey, setRequestKey] = useState<string | null>(null)
  const [storageFailed, setStorageFailed] = useState(false)
  useEffect(() => {
    let active = true
    void pendingStorageKey({account, tenant, principal, channel: agent.channelId, agent: agent.agentId}).then(key => {
      const pending = readPending(localStorage, key)
      if (active) { setRequestKey(pending); setStorageKey(key) }
    }).catch(() => { if (active) setStorageFailed(true) })
    return () => { active = false }
  }, [account, tenant, principal, agent.channelId, agent.agentId])
  function clearRequest(id: string): boolean {
    try { if (!storageKey) throw new Error(); clearPending(localStorage, storageKey, id); setRequestKey(null); return true }
    catch { setStorageFailed(true); return false }
  }
  const [messages,setMessages] = useState<DirectMessage[] | null>(null); const [cursor,setCursor] = useState<string|null>(null); const [loading,setLoading] = useState(false); const [error,setError] = useState(''); const [body,setBody] = useState(''); const [actions,setActions] = useState<string[]>([]); const [target,setTarget] = useState(''); const [pending,setPending] = useState(false); const [run,setRun] = useState<({id:string} & RunInfo)|null>(null); const abort = useRef(new AbortController())
  useEffect(() => { const a=abort.current; return () => a.abort() },[])
  async function load(after:string|null) { setLoading(true); setError(''); try { const page=await api.messages(tenant,agent.channelId,after,abort.current.signal); if (abort.current.signal.aborted) return; setMessages(old => after ? [...page.messages.filter(m => !old?.some(x => x.id===m.id)),...(old ?? [])] : [...(old ?? []).filter(m => !page.messages.some(x => x.id===m.id)),...page.messages]); setCursor(page.nextCursor) } catch (e) { if (!abort.current.signal.aborted) { setError('Messages unavailable'); if (e instanceof DeskError && e.status===401) onUnauthorized?.() } } finally { if (!abort.current.signal.aborted) setLoading(false) } }
  useEffect(() => { void Promise.resolve().then(() => { if (!abort.current.signal.aborted) void load(null) })
  // eslint-disable-next-line react-hooks/exhaustive-deps
  },[])
  useEffect(() => {
    if (run || !messages) return
    const latest = [...messages].reverse().find(m => m.role === 'user')
    if (!latest) return
    let active = true
    void api.run(tenant,agent.channelId,latest.runId,abort.current.signal).then(result => {
      if (active && !abort.current.signal.aborted) setRun(current => current ?? {id:latest.runId,...result})
    }).catch(() => { if (active && !abort.current.signal.aborted) setError('Run status unavailable') })
    return () => { active=false }
  }, [api,tenant,agent.channelId,messages,run])
  async function send() { if (!body.trim() || pending || requestKey || !storageKey || storageFailed || agent.availability!=='ready') return; if (actions.some(a=>a!=='create_thread') && !target && !actions.includes('create_thread')) { setError('Select a target thread'); return } const key=crypto.randomUUID(); const consent=actions.length ? {actions:actions as Consent['actions'],threadIds:target ? [target]:[]} : undefined; try { writePending(localStorage, storageKey, key); setRequestKey(key) } catch { setStorageFailed(true); return } setPending(true); setError(''); try { const result=await api.send(tenant,agent.channelId,body,key,consent,abort.current.signal); if (abort.current.signal.aborted) return; clearRequest(key); setBody(''); setActions([]); setTarget(''); setRun({id:result.runId,status:'accepted',blockedReason:null}); await load(null) } catch(e) { if (!abort.current.signal.aborted) { if(e instanceof DeskError && !e.uncertain) { clearRequest(key); toast.error(e.status===409?'SuperAgent is busy':'Message was not accepted', {id:`superagent-send:${tenant}:${agent.channelId}`}); if(e.status===401) onUnauthorized?.() } else setError('Send status unknown') } } finally { if(!abort.current.signal.aborted) setPending(false) } }
  async function recover() { if(!requestKey || pending) return; setPending(true); try { const result=await api.recover(tenant,agent.channelId,requestKey,abort.current.signal); if(!abort.current.signal.aborted) { clearRequest(requestKey); setBody(''); setRun({id:result.runId,status:result.status,blockedReason:result.blockedReason}); await load(null) } } catch { if(!abort.current.signal.aborted) setError('Send status unknown') } finally { if(!abort.current.signal.aborted) setPending(false) } }
  async function refreshRun() { if(!run) return; try { const result=await api.run(tenant,agent.channelId,run.id,abort.current.signal); if(!abort.current.signal.aborted) { setRun({...run,...result}); await load(null) } } catch { if(!abort.current.signal.aborted) toast.error('Run status unavailable', {id:`superagent-run:${tenant}:${agent.channelId}`}) } }
  useEffect(() => {
    if (!run || !['accepted', 'blocked', 'running', 'waiting'].includes(run.status)) return
    let active = true
    let timer: ReturnType<typeof setTimeout>
    let attempts = 0
    const poll = async () => {
      try {
        const result = await api.run(tenant, agent.channelId, run.id, abort.current.signal)
        if (!active || abort.current.signal.aborted) return
        setRun(current => current?.id === run.id ? { ...current, ...result } : current)
        await load(null)
        if (active && ++attempts < 120 && ['accepted', 'blocked', 'running', 'waiting'].includes(result.status)) {
          timer = setTimeout(poll, 2000)
        }
      } catch {
        if (active && !abort.current.signal.aborted) setError('Run status unavailable')
      }
    }
    timer = setTimeout(poll, 2000)
    return () => { active = false; clearTimeout(timer) }
  // The poll owns its timer until the run changes or reaches a terminal state.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api, tenant, agent.channelId, run?.id, run?.status])
  async function cancelRun() { if (!run || pending) return; setPending(true); try { const result=await api.cancel(tenant,agent.channelId,run.id,abort.current.signal); if (!abort.current.signal.aborted) setRun({...run,...result}) } catch { if (!abort.current.signal.aborted) { setError('Cancel status unknown'); await refreshRun() } } finally { if (!abort.current.signal.aborted) setPending(false) } }
  return <section aria-label="Private conversation" className="flex min-h-0 flex-1 flex-col gap-3">{agent.availability!=='ready' && <Alert><AlertTitle>{agent.availability==='unknown'?'Status unknown':'SuperAgent unavailable'}</AlertTitle></Alert>}{agent.schedulerHealth && <Collapsible><CollapsibleTrigger render={<Button variant="ghost" size="sm" className="self-start" />}>Agent details</CollapsibleTrigger><CollapsibleContent className="text-xs text-muted-foreground">{agent.schedulerHealth.progress==='stale' && <div>Scheduler progress stale</div>}{agent.schedulerHealth.lastCronErrorMs != null && (agent.schedulerHealth.lastCronSuccessMs == null || agent.schedulerHealth.lastCronErrorMs >= agent.schedulerHealth.lastCronSuccessMs) && <div>Cron tick failed: {agent.schedulerHealth.lastCronError}</div>}</CollapsibleContent></Collapsible>}{error && <Alert><AlertTitle>{error}</AlertTitle></Alert>}{storageFailed && <Alert><AlertTitle>Send storage unavailable</AlertTitle></Alert>}{loading && !messages && <Skeleton className="h-20 w-full" />}{messages?.length===0 && <Empty><EmptyHeader><EmptyTitle>No messages</EmptyTitle></EmptyHeader></Empty>}{messages && messages.length>0 && <div className="min-h-0 flex-1 overflow-hidden"><MessageScrollerProvider><MessageScroller><MessageScrollerViewport><MessageScrollerContent>{messages.map(m=><MessageScrollerItem key={m.id} messageId={m.id}><Message align={m.role==='user'?'end':'start'}><MessageContent><Bubble variant={m.role==='user'?'default':'secondary'}><BubbleContent>{m.body}</BubbleContent></Bubble></MessageContent></Message></MessageScrollerItem>)}</MessageScrollerContent></MessageScrollerViewport></MessageScroller></MessageScrollerProvider></div>}{cursor && <Button variant="outline" disabled={loading} onClick={()=>void load(cursor)}>Older messages</Button>}{run && <><Button variant="outline" onClick={()=>void refreshRun()}>{run.status === 'blocked' ? (run.blockedReason === 'scope_mismatch' ? 'Blocked: binding changed' : 'Blocked: retry pending') : run.status} · Refresh</Button>{['accepted','blocked','running','waiting'].includes(run.status) && <Button variant="outline" disabled={pending} onClick={()=>void cancelRun()}>Cancel run</Button>}</>}{requestKey && <Button variant="outline" disabled={pending} onClick={()=>void recover()}>Check send status</Button>}{channel && <Dialog><DialogTrigger render={<Button variant="outline" className="self-start" />}>Feedback</DialogTrigger><DialogContent className="max-h-[85vh] overflow-y-auto"><DialogTitle>Product feedback</DialogTitle><DialogDescription className="sr-only">Submit feedback for this channel.</DialogDescription><FeedbackEntry tenant={tenant} channel={channel.id} account={account} principal={principal} authRevision={authRevision} threads={channel.threads} onUnauthorized={onUnauthorized}/></DialogContent></Dialog>}<FieldGroup><Field><FieldLabel htmlFor={messageId}>Message</FieldLabel><Input id={messageId} value={body} onChange={e=>setBody(e.target.value)} /></Field><Collapsible><CollapsibleTrigger render={<Button variant="outline" />}>Public actions{actions.length ? ` (${actions.length})` : ''}</CollapsibleTrigger><CollapsibleContent><Field><FieldLabel>Allow public actions</FieldLabel><ToggleGroup type="multiple" value={actions} onValueChange={setActions}><ToggleGroupItem value="create_thread">New thread</ToggleGroupItem><ToggleGroupItem value="create_task">Create task</ToggleGroupItem><ToggleGroupItem value="publish_message">Post message</ToggleGroupItem><ToggleGroupItem value="dispatch_task">Dispatch task</ToggleGroupItem></ToggleGroup></Field>{actions.some(a=>a!=='create_thread') && <Field><FieldLabel>Target thread</FieldLabel><ToggleGroup type="single" value={target} onValueChange={setTarget}>{channel?.threads?.map(t=><ToggleGroupItem key={t.id} value={t.id}>{t.title}</ToggleGroupItem>)}</ToggleGroup>{!channel?.threads?.length && <span>No target threads available</span>}</Field>}</CollapsibleContent></Collapsible><Button disabled={!body.trim() || pending || !!requestKey || !storageKey || storageFailed || agent.availability!=='ready'} onClick={()=>void send()}>Send</Button></FieldGroup></section>
}
