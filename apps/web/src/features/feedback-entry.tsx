import { Alert, AlertDescription } from '@/components/ui/alert'
import {useEffect,useMemo,useRef,useState} from 'react'
import { Feedback } from '@/features/feedback'
import { createHostedClient, HostedError, type HostedThread } from '@/data/hosted-collaboration'
import { pendingStorageKey,readPending,writePending,clearPending } from '@/data/superagent-desk'
type Props={tenant:string;channel:string;account:string;principal:string;authRevision:string|number;threads?:{id:string;title:string}[];onUnauthorized?:()=>void}
const title='Feedback review'
export function FeedbackEntry(p:Props){return <Entry key={JSON.stringify([p.tenant,p.channel,p.account,p.principal,p.authRevision])} {...p}/>}
function Entry(p:Props){
 const api=useMemo(()=>createHostedClient((input,init)=>globalThis.fetch(input,init)),[]);const [verified,setVerified]=useState<HostedThread[]|null>(null);const [created,setCreated]=useState<string|undefined>();const [storage,setStorage]=useState<string|null>(null);const [pending,setPending]=useState<string|null>(null);const [error,setError]=useState('');const alive=useRef(true)
 useEffect(()=>{alive.current=true;void pendingStorageKey({account:p.account,tenant:p.tenant,principal:p.principal,channel:p.channel,agent:'feedback-review-thread'}).then(k=>{if(alive.current){setPending(readPending(localStorage,k));setStorage(k)}}).catch(()=>{if(alive.current)setError('Review discussion recovery unavailable')});return()=>{alive.current=false}},[p.account,p.tenant,p.principal,p.channel])
 async function create(signal:AbortSignal){
  if(!storage)throw new Error('Recovery unavailable')
  setError('')
  try{
   const [channels,members]=await Promise.all([api.channels(p.tenant,signal),api.members(p.tenant,p.channel,signal)])
   if(signal.aborted||!alive.current)return
   if(!channels.some(c=>c.id===p.channel)||!members.some(m=>m.kind==='user'&&m.actorId===p.principal&&m.ownerPrincipalId===p.principal&&(m.role==='owner'||m.role==='reviewer')))throw new HostedError('Access denied',403)
   if(!pending){const existing=await api.threads(p.tenant,p.channel,signal);if(signal.aborted||!alive.current)return;if(existing.length){setVerified(existing);return}}
   const key=pending??crypto.randomUUID();if(!pending){writePending(localStorage,storage,key);setPending(key)}
   const thread=await api.createThread(p.tenant,p.channel,title,key,signal)
   const latest=await api.threads(p.tenant,p.channel,signal)
   if(signal.aborted||!alive.current)return
   if(!latest.some(t=>t.id===thread.id&&t.channelId===p.channel&&t.title===title))throw new Error('Thread not confirmed')
   clearPending(localStorage,storage,key);setPending(null);setVerified(latest);setCreated(thread.id)
  }catch(e){if(!signal.aborted&&alive.current){if(e instanceof HostedError&&e.status===401)p.onUnauthorized?.();setError(pending?'Discussion status unknown. Retry the same request.':'Could not confirm the discussion. Retry safely.')}throw e}
 }
 return <>{error&&<Alert variant="destructive"><AlertDescription>{error}</AlertDescription></Alert>}{pending&&<p>Discussion request awaiting confirmation.</p>}<Feedback tenant={p.tenant} channel={p.channel} account={p.account} principal={p.principal} authRevision={p.authRevision} reviewThreads={verified??p.threads} createdReviewThreadId={created} createReviewLabel={pending?'Retry same request':'Create review discussion'} reviewThreadCreationLocked={!storage||!!pending} onCreateReviewThread={storage?create:undefined} onUnauthorized={p.onUnauthorized}/></>
}
