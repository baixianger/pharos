import test from 'node:test'
import assert from 'node:assert/strict'
import {readFile} from 'node:fs/promises'
import {createHash,webcrypto} from 'node:crypto'
import vm from 'node:vm'
import { createHostGateway } from '../../webui-build/src/pharos-host/dsh-gateway.js'
const source=await readFile(new URL('../../webui/vendor/dsh/plugins/dsh-api-session-controller/client.js',import.meta.url),'utf8')
assert.equal(createHash('sha256').update(source).digest('hex'),'13a1b441f7fe7fa7698a3352b1904e5645fd844e6f63a7c1c5fcef415cfcae4c')
const marker='\t\treturn module.exports;'
assert.equal(source.split(marker).length,2)
const injected=source.replace(marker,'\t\texports.__fixtureSession = Session;\n'+marker)
let loader
const sandbox={window:{__ModuleLoader__:{load(x){loader=x}}},crypto:webcrypto,queueMicrotask,setTimeout,clearTimeout,console,Symbol,Map,Set,Promise,Uint8Array,Date,Object,Array,Number,String,Error}
vm.runInNewContext(injected,sandbox)
const dep={Context:class{},RemoteJournalStream:class{},RemoteSnapshotStream:class{},RemoteStreamCarrierError:class extends Error{},createSnapshotStore:()=>({getSnapshot:()=>undefined,subscribe:()=>()=>{}}),notifySubscribers:()=>{},isRemoteFailure:()=>false}
const Session=loader.factory(()=>dep).__fixtureSession
test('pinned stock controller only retires matching submission rpcId',async()=>{
 const session=new Session('s',{})
 let retired=[]
 const a=session.beginSubmission({mode:'queue',text:'same',attachments:[],onRetire:x=>retired.push(x.reason)})
 const b=session.beginSubmission({mode:'queue',text:'same',attachments:[],onRetire:x=>retired.push(x.reason)})
 session.observeSubmissionMessage({source:{kind:'user'},content:[]},true)
 assert.equal(session.pendingSubmissions.length,2)
 session.observeSubmissionMessage({source:{kind:'user',rpcId:a.requestId},content:[]},true)
 await new Promise(resolve=>setTimeout(resolve,5))
 assert.equal(session.pendingSubmissions.length,1);assert.equal(session.pendingSubmissions[0].requestId,b.requestId)
 assert.deepEqual(retired,['observed'])
 session.observeSubmissionMessage({source:{kind:'user',rpcId:'wrong'},content:[]},true)
 assert.equal(session.pendingSubmissions.length,1)
 session.observeSubmissionMessage({source:{kind:'user',rpcId:b.requestId},content:[]},true)
 await new Promise(resolve=>setTimeout(resolve,5));assert.equal(session.pendingSubmissions.length,0)
})

test('gateway live events retire the actual stock pending submissions for equal prompts',async()=>{
 const {createHostGateway}=await import('../../webui-build/src/pharos-host/dsh-gateway.js')
 const old={fetch:globalThis.fetch,WebSocket:globalThis.WebSocket,location:globalThis.location}
 const session=new Session('s',{});let onEvent,settle,lastRequest;let history=[];let calls=0
 const meta={sessionId:'s',status:'idle',workspacePath:'/',updatedAt:'2026-01-01T00:00:00Z'}
 const api={listSessions:async()=>[meta],history:async()=>history,progress:async()=>({}),config:async()=>({}),openEvents:h=>{onEvent=h.onEvent;return()=>{}},sendMessage:async(_s,_t,options)=>{calls++;lastRequest=options.requestId;return new Promise(resolve=>{settle=resolve})},requestReceipt:async()=>({sessionId:'s',requestId:lastRequest,state:'running',turn:history.at(-1)})}
 globalThis.location={href:'http://localhost/dsh-session/index.html'}
 const gateway=createHostGateway({api,chrome:{},sessionScopedEvents:true,strictHistory:true,refreshTurnOnReceipt:true})
 const records=f=>f.flatMap(x=>x.value?.type==='event'?[x.value.event]:[]).filter(e=>e.type==='user/message')
 try {
  gateway.install();await gateway.handleUnaryForTest('session/list',{})
  const frames=await gateway.openStreamForTest('follow','session/follow',{request:{address:{kind:'session',sessionId:'s'}}},{keep:true})
  for (let n=1;n<=2;n++) {
   const pending=session.beginSubmission({mode:'queue',text:'same',attachments:[]})
   const promise=gateway.handleUnaryForTest('session/prompt',{request:{sessionId:'s',requestId:pending.requestId,mode:'queue',content:[{type:'text',text:'same'}]}})
   const turn={sessionId:'s',turnId:`turn-${n}`,turnNumber:n,status:'completed',createdAt:'2026-01-01T00:00:00Z',parts:[{type:'userText',text:'same'}]};history=[...history,turn]
   if(n===1)onEvent({eventType:'turnCompleted',turn})
   settle(turn);await promise
   if(n===2)onEvent({eventType:'turnCompleted',turn})
   await new Promise(resolve=>setTimeout(resolve,5))
   const matches=records(frames).filter(e=>e.data.source.rpcId===pending.requestId)
   assert.equal(matches.length,1)
   session.observeSubmissionMessage(matches[0].data,true)
   await new Promise(resolve=>setTimeout(resolve,5))
   assert.equal(session.pendingSubmissions.length,0)
  }
  assert.equal(calls,2)
 } finally {gateway.disposeTestSockets();globalThis.fetch=old.fetch;globalThis.WebSocket=old.WebSocket;globalThis.location=old.location}
})

test('running snapshot is replaced by final stock journal without duplicate user; terminal snapshot is not appended',async()=>{
 const {createHostGateway}=await import('../../webui-build/src/pharos-host/dsh-gateway.js')
 const old={fetch:globalThis.fetch,WebSocket:globalThis.WebSocket,location:globalThis.location}
 globalThis.location={href:'http://localhost/dsh-session/index.html'}
 const stock=new Session('s',{}); let onEvent, resyncs=0
 const meta={sessionId:'s',status:'idle',workspacePath:'/',updatedAt:'2026-01-01T00:00:00Z'}
 const running={sessionId:'s',turnId:'t',turnNumber:1,status:'in_progress',createdAt:'2026-01-01T00:00:00Z',parts:[{type:'userText',text:'prompt'}]};let history=[running]
 const api={listSessions:async()=>[meta],history:async()=>history,progress:async()=>({}),config:async()=>({}),openEvents:h=>{onEvent=h.onEvent;return()=>{}}}
 let g
 const install=snapshot=>stock.installWindow(snapshot.records,false,undefined,snapshot.assistantStream)
 g=createHostGateway({api,chrome:{},sessionScopedEvents:true,strictHistory:true,resyncSession:async()=>{resyncs++;g.state.streams.delete('first');const next=await g.openStreamForTest('second','session/follow',{request:{address:{kind:'session',sessionId:'s'}}},{keep:true});install(next[0].value)}})
 try{
  g.install();await g.handleUnaryForTest('session/list',{});const first=await g.openStreamForTest('first','session/follow',{request:{address:{kind:'session',sessionId:'s'}}},{keep:true});install(first[0].value)
  const before=stock.eventSource.getSnapshot().entries.map(x=>x.event);assert.equal(before.filter(x=>x.type==='user/message').length,1);assert.equal(before.some(x=>x.type==='turn/end'),false)
  const completed={...running,status:'completed',completedAt:'2026-01-01T00:00:01Z',parts:[...running.parts,{type:'text',text:'final output'}]};history=[completed];onEvent({eventType:'turnCompleted',turn:completed});await new Promise(r=>setTimeout(r,10))
  const after=stock.eventSource.getSnapshot().entries.map(x=>x.event);assert.equal(resyncs,1);assert.equal(after.filter(x=>x.type==='user/message').length,1);assert.equal(after.filter(x=>x.type==='turn/end').length,1);assert.equal(after.find(x=>x.type==='turn/end').data.reason.kind,'completed');assert.ok(JSON.stringify(after.find(x=>x.type==='assistant/message')).includes('final output'))
  onEvent({eventType:'turnCompleted',turn:completed});await new Promise(r=>setTimeout(r,10));assert.equal(resyncs,1);assert.equal(stock.eventSource.getSnapshot().entries.filter(x=>x.event.type==='user/message').length,1)
 }finally{g.disposeTestSockets();globalThis.fetch=old.fetch;globalThis.WebSocket=old.WebSocket;globalThis.location=old.location}
})

// Candidate for Tests/WebCanvas; no runtime executed. Run only after review/apply.

test('scoped prompt correlates completed turns by receipt, even when events arrive first', async () => {
  const old = { fetch: globalThis.fetch, WebSocket: globalThis.WebSocket, location: globalThis.location }
  let onEvent, settle, reject, calls = 0, lastRequest
  const session = {sessionId:'s', status:'idle', workspacePath:'/', updatedAt:'2026-01-01T00:00:00Z'}
  let history = []
  const api = {listSessions:async()=>[session], history:async()=>history, progress:async()=>({}), config:async()=>({}), openEvents:handlers=>{onEvent=handlers.onEvent;return()=>{}}, sendMessage:async(_s,_t,options)=>{calls++;lastRequest=options.requestId;return await new Promise((ok,no)=>{settle=ok;reject=no})}, requestReceipt:async()=>({sessionId:'s',requestId:lastRequest,state:'running',turn:history.at(-1)})}
  globalThis.location={href:'http://localhost/dsh-session/index.html'}
  const gateway = createHostGateway({api, chrome:{}, sessionScopedEvents:true, strictHistory:true, refreshTurnOnReceipt:true})
  const turn = id => ({sessionId:'s',turnId:id,turnNumber:history.length+1,status:'completed',createdAt:'2026-01-01T00:00:00Z',parts:[{type:'userText',text:'same text'}]})
  const send = id => gateway.handleUnaryForTest('session/prompt',{request:{sessionId:'s',requestId:id,mode:'queue',content:[{type:'text',text:'same text'}]}})
  const events = frames => frames.flatMap(f=>f.value?.type==='event' ? [f.value.event] : []).filter(e=>e?.type==='user/message')
  try {
    gateway.install()
    await gateway.handleUnaryForTest('session/list', {})
    const frames=await gateway.openStreamForTest(1,'session/follow',{request:{address:{kind:'session',sessionId:'s'}}},{keep:true})
    const first=send('request-a'); const a=turn('turn-a');history=[a];onEvent({eventType:'turnCompleted',turn:a});settle(a);await first
    await new Promise(resolve=>setTimeout(resolve,0))
    assert.deepEqual(events(frames).map(e=>e.data.source.rpcId),['request-a'])
    onEvent({eventType:'turnCompleted',turn:a});await new Promise(resolve=>setTimeout(resolve,0))
    assert.equal(events(frames).length,1)
    const second=send('request-b');const b=turn('turn-b');history=[a,b];settle(b);await second;onEvent({eventType:'turnCompleted',turn:b});await new Promise(resolve=>setTimeout(resolve,0))
    assert.deepEqual(events(frames).map(e=>e.data.source.rpcId),['request-a','request-b'])
    const failed=send('request-c');reject(new Error('unknown'));await assert.rejects(failed);assert.equal(calls,3)
    assert.deepEqual(events(frames).map(e=>e.data.source.rpcId),['request-a','request-b'])
  } finally {gateway.disposeTestSockets();globalThis.fetch=old.fetch;globalThis.WebSocket=old.WebSocket;globalThis.location=old.location}
})

test('pending snapshot resolves with correlated turn and does not append it again',async()=>{
 let resolveSend,onEvent,history=[]
 const old={fetch:globalThis.fetch,WebSocket:globalThis.WebSocket,location:globalThis.location};globalThis.location={href:'http://localhost/'}
 const s={sessionId:'s',workspacePath:'/',status:'idle'}
 const api={listSessions:async()=>[s],history:async()=>history,progress:async()=>({}),config:async()=>({}),openEvents:h=>{onEvent=h.onEvent;return()=>{}},sendMessage:()=>new Promise(r=>{resolveSend=r}),requestReceipt:async()=>({sessionId:'s',requestId:'rid',state:'running',turn:history.at(-1)})}
 const g=createHostGateway({api,chrome:{},sessionScopedEvents:true,strictHistory:true,refreshTurnOnReceipt:true})
 try{g.install();await g.handleUnaryForTest('session/list',{});const request=g.handleUnaryForTest('session/prompt',{request:{sessionId:'s',requestId:'rid',mode:'queue',content:[{type:'text',text:'x'}]}});const follow=g.openStreamForTest('f','session/follow',{request:{address:{kind:'session',sessionId:'s'}}},{keep:true});const turn={sessionId:'s',turnId:'t',turnNumber:1,status:'completed',createdAt:'2026-01-01T00:00:00Z',parts:[{type:'userText',text:'x'}]};history=[turn];resolveSend(turn);await request;const frames=await follow;onEvent({eventType:'turnCompleted',turn});await new Promise(r=>setTimeout(r,5));const snapshot=frames[0].value;assert.equal(snapshot.records.filter(r=>r.event.type==='user/message')[0].event.data.source.rpcId,'rid');assert.equal(frames.filter(f=>f.value?.type==='event'&&f.value.event.type==='user/message').length,0)}finally{g.disposeTestSockets();globalThis.fetch=old.fetch;globalThis.WebSocket=old.WebSocket;globalThis.location=old.location}
})

test('bounded observation does not reject long send and disposed generation rejects late completion',async()=>{
 let finish;const meta={sessionId:'s',workspacePath:'/',status:'idle'}
 const api={listSessions:async()=>[meta],history:async()=>[],progress:async()=>({}),config:async()=>({}),openEvents:()=>()=>{},sendMessage:()=>new Promise(r=>{finish=r}),requestReceipt:()=>new Promise(()=>{})}
 const g=createHostGateway({api,chrome:{},sessionScopedEvents:true,promptObservationTimeoutMs:5})
 const request={sessionId:'s',requestId:'old',mode:'queue',content:[{type:'text',text:'same'}]}
 await g.handleUnaryForTest('session/list',{})
 let settled=false;const send=g.handleUnaryForTest('session/prompt',{request}).finally(()=>{settled=true})
 const follow=g.openStreamForTest('f','session/follow',{request:{address:{kind:'session',sessionId:'s'}}},{keep:true})
 await assert.rejects(follow,/receipt unavailable/i);await new Promise(r=>setTimeout(r,15100));assert.equal(settled,false)
 g.disposeTestSockets();g.dispose();finish({sessionId:'s',turnId:'late',status:'completed'});await assert.rejects(send,/closed/i);assert.equal(g.state.promptTurns.size,0)
 const next=createHostGateway({api,chrome:{},sessionScopedEvents:true});assert.equal(next.state.promptTurns.size,0)
})

test('foreign or unlinked receipt cannot correlate another turn',async()=>{
 let finish;const meta={sessionId:'s',workspacePath:'/',status:'idle'};let current='foreign'
 const api={listSessions:async()=>[meta],history:async()=>[],progress:async()=>({}),config:async()=>({}),openEvents:()=>()=>{},sendMessage:()=>new Promise(r=>{finish=r}),requestReceipt:async()=>({sessionId:current,requestId:'rid',state:'running',turn:{sessionId:'s',turnId:'other'}})}
 const g=createHostGateway({api,chrome:{},sessionScopedEvents:true,promptObservationTimeoutMs:5});await g.handleUnaryForTest('session/list',{})
 const send=g.handleUnaryForTest('session/prompt',{request:{sessionId:'s',requestId:'rid',mode:'queue',content:[{type:'text',text:'same'}]}})
 const follow=()=>g.openStreamForTest('f','session/follow',{request:{address:{kind:'session',sessionId:'s'}}},{keep:true})
 await assert.rejects(follow(),/receipt unavailable/);assert.equal(g.state.promptTurns.size,0)
 current='s';api.requestReceipt=async()=>({sessionId:'s',requestId:'other',state:'running',turn:{sessionId:'s',turnId:'other'}})
 await assert.rejects(follow(),/receipt unavailable/);assert.equal(g.state.promptTurns.size,0)
 g.disposeTestSockets();g.dispose();finish({sessionId:'s',turnId:'t',status:'completed'});await assert.rejects(send,/closed/)
})
