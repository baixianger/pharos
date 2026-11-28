import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { Alert, AlertDescription, AlertAction } from '@/components/ui/alert'
import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react'
import { authorizeIntent } from '@/data/verified-intent'
import { pendingStorageKey, readPending, writePending, clearPending } from '@/data/superagent-desk'
import { FeedbackEvidence } from '@/features/feedback-evidence'
import { FeedbackSecurityReview } from '@/features/feedback-security-review'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardFooter, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Textarea } from '@/components/ui/textarea'
import { Field, FieldGroup, FieldLabel } from '@/components/ui/field'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { createHumanRequestsClient, HumanRequestError, type HumanAnswer, type HumanRequest, type HumanRequestsClient } from '@/data/human-requests'

const isExpired = (item: HumanRequest) => item.expiresAt !== null && item.expiresAt * 1000 <= Date.now()
export type HumanRequestsProps = {
  tenantId: string; channelId: string; threadId?: string
  principal: string; accountRevision: string | number; identityKind: 'user' | 'agent'
  /** Current Channel role, reloaded by the owner when membership changes. */
  role: 'owner' | 'reviewer' | 'member' | null
  onOpenThread?: (channelId: string, threadId: string) => void
  onUnauthorized?: () => void
  client?: HumanRequestsClient
  suspended?: boolean
  authorizeAction?: (signal: AbortSignal, reviewers: boolean) => Promise<boolean>
}
export function HumanRequests(props: HumanRequestsProps) {
  return <Requests key={JSON.stringify([props.tenantId, props.channelId, props.threadId, props.principal, props.accountRevision, props.identityKind, props.role])} {...props} />
}
function Requests({ tenantId, channelId, threadId, principal, accountRevision, identityKind, role, onOpenThread, onUnauthorized, client, authorizeAction }: HumanRequestsProps) {
  const api = useMemo(() => client ?? createHumanRequestsClient(), [client])
  const [items, setItems] = useState<HumanRequest[]>([])
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [text, setText] = useState<Record<string, string>>({})
  const questionId = useId(); const choicesId = useId()
  const [kind, setKind] = useState<'clarification' | 'choice'>('clarification')
  const [question, setQuestion] = useState('')
  const [options, setOptions] = useState('')
  const [review, setReview] = useState<{ item: HumanRequest; payload: Awaited<ReturnType<HumanRequestsClient['feedbackReview']>>; confirmed: boolean } | null>(null)
  const active = useRef(new Set<AbortController>())
  const load = useCallback(async () => {
    const controller = new AbortController(); active.current.add(controller); setLoading(true); setError(null)
    try { const result = await api.list(tenantId, channelId, threadId, controller.signal); if (!controller.signal.aborted) setItems(result) }
    catch (e) { if (!controller.signal.aborted) { setItems([]); setError('Requests unavailable.'); if (e instanceof HumanRequestError && e.status === 401) onUnauthorized?.() } }
    finally { active.current.delete(controller); if (!controller.signal.aborted) setLoading(false) }
  }, [api, tenantId, channelId, threadId, onUnauthorized])
  useEffect(() => { let mounted = true; void Promise.resolve().then(() => { if (mounted) void load() }); const pending = active.current; return () => { mounted = false; pending.forEach(c => c.abort()); pending.clear() } }, [load])
  async function checkCurrent(signal: AbortSignal, item?: HumanRequest, reviewers = false) {
    return authorizeIntent(signal, [async () => authorizeAction ? authorizeAction(signal, reviewers) : identityKind === 'user' && !!role && (!reviewers || role === 'owner' || role === 'reviewer'), async () => {
      if (!item) return true
      const fresh = await api.list(tenantId, channelId, threadId, signal)
      return fresh.some(r => r.id === item.id && r.threadId === item.threadId && r.revision === item.revision && r.sourceKind === item.sourceKind && r.sourceHash === item.sourceHash && r.sourceRevision === item.sourceRevision && r.state === 'pending' && !isExpired(r))
    }])
  }
  async function perform(action: (signal: AbortSignal, key: string) => Promise<unknown>, lock: string, item?: HumanRequest, reviewers = false) {
    if (busy) return
    const controller = new AbortController(); active.current.add(controller); setBusy(true); setError(null)
    let storage: string | null = null; let key: string | null = null
    try {
      if (!await checkCurrent(controller.signal, item, reviewers)) throw new Error('Authorization changed')
      storage = await pendingStorageKey({account:principal,tenant:tenantId,principal,channel:channelId,agent:`human:${lock}`})
      if (controller.signal.aborted) return
      if (readPending(localStorage, storage)) throw new Error('Pending decision')
      key = crypto.randomUUID(); writePending(localStorage, storage, key)
      await action(controller.signal, key)
      if (!controller.signal.aborted) { clearPending(localStorage,storage,key); setText({}); setQuestion(''); setOptions(''); setReview(null); await load() }
    } catch (e) { if (!controller.signal.aborted) {
      if (storage && key && e instanceof HumanRequestError && !e.uncertain) clearPending(localStorage,storage,key)
      setItems([]); setError(e instanceof HumanRequestError && e.status === 409 ? 'The request changed. Refresh to continue.' : 'Could not confirm. Refresh before trying again.'); if (e instanceof HumanRequestError && e.status === 401) onUnauthorized?.()
    } } finally { active.current.delete(controller); if (!controller.signal.aborted) setBusy(false) }
  }
  const allowed = (item: HumanRequest) => item.sourceKind === 'thread' && identityKind === 'user' && role !== null && (item.eligible === 'members' || role === 'owner' || role === 'reviewer')
  function decide(item: HumanRequest, answer: HumanAnswer) { if (isExpired(item)) { setReview(null); setError('The request expired.'); return } if (item.sourceKind === 'feedback' && (!currentReview?.confirmed || currentReview.item.id !== item.id || !reviewable(item))) return; void perform((signal,key) => api.decide(tenantId, channelId, item.id, item.revision, answer, key, signal), `decision:${item.id}`, item, item.eligible === 'reviewers') }
  const reviewable = (item: HumanRequest) => item.sourceKind === 'feedback' && item.kind === 'approval' && item.eligible === 'reviewers' && identityKind === 'user' && (role === 'owner' || role === 'reviewer') && item.state === 'pending' && item.options.length === 2 && item.options.some(o => o.id === 'approve') && item.options.some(o => o.id === 'reject')
  const currentReview = review && items.some(item => item.id === review.item.id && item.revision === review.item.revision && item.state === 'pending' && item.sourceHash === review.item.sourceHash && item.sourceRevision === review.item.sourceRevision && item.sourceId === review.item.sourceId && reviewable(item)) ? review : null
  async function openReview(item: HumanRequest) {
    if (busy || !reviewable(item) || isExpired(item)) return
    const controller = new AbortController(); active.current.add(controller); setBusy(true); setReview(null); setError(null)
    try { const payload = await api.feedbackReview(tenantId, channelId, item, controller.signal); if (!controller.signal.aborted) setReview({ item, payload, confirmed: false }) }
    catch (e) { if (!controller.signal.aborted) { setReview(null); setError('Full review unavailable.'); if (e instanceof HumanRequestError && e.status === 401) onUnauthorized?.() } }
    finally { active.current.delete(controller); if (!controller.signal.aborted) setBusy(false) }
  }
  async function confirmReview() {
    if (!currentReview || busy || !reviewable(currentReview.item) || isExpired(currentReview.item)) return
    const controller = new AbortController(); active.current.add(controller); setBusy(true); setError(null)
    try { if (!await checkCurrent(controller.signal,currentReview.item,true)) throw new Error('Authorization changed'); await api.confirmFeedbackReview(tenantId, channelId, currentReview.item, controller.signal); if (!controller.signal.aborted) setReview({ ...currentReview, confirmed: true }) }
    catch (e) { if (!controller.signal.aborted) { setReview(null); setError('Review could not be confirmed.'); if (e instanceof HumanRequestError && e.status === 401) onUnauthorized?.() } }
    finally { active.current.delete(controller); if (!controller.signal.aborted) setBusy(false) }
  }
  const choices = options.split('\n').map(s => s.trim()).filter(Boolean)
  return <section aria-label="Human requests" className="flex flex-col gap-3"><div className="flex min-w-0 flex-col gap-3">
    {busy && <div role="status">Verifying…</div>}
    {error && <Alert variant="destructive"><AlertDescription>{error}</AlertDescription><AlertAction><Button variant="outline" size="sm" onClick={() => void load()}>Refresh</Button></AlertAction></Alert>}
    {loading && <div role="status">Loading</div>}
    {!loading && !error && items.length === 0 && <Empty><EmptyHeader><EmptyTitle>No requests</EmptyTitle></EmptyHeader></Empty>}
    {!loading && !error && items.map(item => <Card key={item.id}>
      <CardHeader><CardTitle>{item.sourceKind === 'product_feedback_evidence' ? 'Evidence review' : item.sourceKind === 'feedback_security_release' ? 'Private feedback release' : ['thread','feedback'].includes(item.sourceKind) ? item.question : 'Unsupported request'}</CardTitle></CardHeader>
      <CardContent className="flex flex-col gap-2">
        {item.sourceKind === 'product_feedback_evidence' && item.state === 'pending' && identityKind === 'user' && (role === 'owner' || role === 'reviewer') && item.kind === 'approval' && item.eligible === 'reviewers' && item.options.length === 2 && item.options.some(o => o.id === 'approve') && item.options.some(o => o.id === 'reject') && !isExpired(item) && <FeedbackEvidence key={JSON.stringify([item.id,item.revision,item.sourceHash,item.sourceRevision])} tenant={tenantId} channel={channelId} principal={principal} accountRevision={accountRevision} item={item} authorize={async signal => {
          return checkCurrent(signal,item,true)
        }} onChanged={() => void load()} />}
        {item.sourceKind === 'feedback_security_release' && item.state === 'pending' && identityKind === 'user' && (role === 'owner' || role === 'reviewer') && item.kind === 'approval' && item.eligible === 'reviewers' && item.options.length === 2 && item.options.some(o => o.id === 'publish') && item.options.some(o => o.id === 'keep_private') && !isExpired(item) && <FeedbackSecurityReview tenant={tenantId} channel={channelId} principal={principal} accountRevision={accountRevision} item={item} authorize={signal => checkCurrent(signal,item,true)} onChanged={() => void load()} />}
        {item.sourceKind === 'feedback' && item.state === 'pending' && (reviewable(item) ? <Button variant="outline" disabled={busy} onClick={() => void openReview(item)}>Review full feedback</Button> : <span>Full review unavailable</span>)}
        {currentReview?.item.id === item.id && <div className="flex flex-col gap-2"><strong>{currentReview.payload.title}</strong><p className="whitespace-pre-wrap">{currentReview.payload.body}</p><p>Repository: {currentReview.payload.repository}</p><p>{currentReview.payload.returnToThread ? `Return result to thread ${currentReview.payload.sourceThreadId}` : 'No thread reply'}</p>{!currentReview.confirmed ? <Button disabled={busy} onClick={() => void confirmReview()}>I reviewed the full feedback</Button> : <div className="flex gap-2"><Button variant="outline" disabled={busy || !reviewable(item)} onClick={() => decide(item, {optionId:'reject',text:null})}>Reject</Button><Button disabled={busy || !reviewable(item)} onClick={() => decide(item, {optionId:'approve',text:null})}>Approve</Button></div>}</div>}
        {item.state === 'expired' && <span>Expired</span>}
        {item.state === 'answered' && <span>{item.delivery === 'acknowledged' ? 'Response received' : 'Response awaiting delivery'}</span>}
        {item.state === 'pending' && allowed(item) && <>
          {item.options.map(option => <Button key={option.id} variant="outline" disabled={busy} onClick={() => decide(item, { optionId: option.id, text: null })}>{option.label}</Button>)}
          {item.kind === 'clarification' && <div className="flex gap-2"><Input aria-label={`Answer ${item.question}`} value={text[item.id] ?? ''} onChange={e => setText({ ...text, [item.id]: e.target.value })} /><Button disabled={busy || !(text[item.id] ?? '').trim()} onClick={() => decide(item, { optionId: null, text: text[item.id].trim() })}>Reply</Button></div>}
        </>}
      </CardContent>
      {onOpenThread && !threadId && ['thread','feedback','product_feedback_evidence','feedback_security_release'].includes(item.sourceKind) && <CardFooter><Button variant="ghost" onClick={() => onOpenThread(channelId, item.threadId)}>Open thread</Button></CardFooter>}
    </Card>)}
    {threadId && identityKind === 'user' && role && <form className="flex flex-col gap-2" onSubmit={e => { e.preventDefault(); if (!question.trim() || (kind === 'choice' && choices.length < 2)) return; void perform((signal,key) => api.create(tenantId, channelId, threadId, { kind, question: question.trim(), options: kind === 'choice' ? choices.map((label, index) => ({ id: String(index + 1), label })) : [], eligible: 'members', expiresAt: null }, key, signal), `create:${threadId}`) }}>
      <FieldGroup>
        <Field><FieldLabel>Request</FieldLabel><ToggleGroup type="single" aria-label="Request type" value={kind} onValueChange={value => { if (value === 'clarification' || value === 'choice') setKind(value) }}><ToggleGroupItem value="clarification">Clarification</ToggleGroupItem><ToggleGroupItem value="choice">Choice</ToggleGroupItem></ToggleGroup></Field>
        <Field><FieldLabel htmlFor={questionId}>Question</FieldLabel><Input id={questionId} value={question} onChange={e => setQuestion(e.target.value)} /></Field>
        {kind === 'choice' && <Field><FieldLabel htmlFor={choicesId}>Choices, one per line</FieldLabel><Textarea id={choicesId} value={options} onChange={e => setOptions(e.target.value)} /></Field>}
        <Button type="submit" disabled={busy || !question.trim() || (kind === 'choice' && choices.length < 2)}>Ask</Button>
      </FieldGroup>
    </form>}
  </div></section>
}
