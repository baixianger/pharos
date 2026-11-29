import test from 'node:test'
import assert from 'node:assert/strict'
import {readFile} from 'node:fs/promises'
import {createHash,webcrypto} from 'node:crypto'
import vm from 'node:vm'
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
test('committed turn updates stock sessionStats through control projection with journal watermark',async()=>{
 const {createHostGateway}=await import('../../webui-build/src/pharos-host/dsh-gateway.js')
 const old={fetch:globalThis.fetch,WebSocket:globalThis.WebSocket,location:globalThis.location};globalThis.location={href:'http://localhost/'}
 const session=new Session('s',{});let onEvent
 const meta={sessionId:'s',workspacePath:'/',status:'idle'}
 const turn=(id,n)=>({sessionId:'s',turnId:id,turnNumber:n,status:'completed',createdAt:'2026-01-01T00:00:00Z',parts:[{type:'userText',text:'same'},{type:'text',text:'reply'}]})
 let history=[turn('a',1)]
 const api={listSessions:async()=>[meta],history:async()=>history,progress:async()=>({}),config:async()=>({}),openEvents:h=>{onEvent=h.onEvent;return()=>{}}}
 const g=createHostGateway({api,chrome:{},sessionScopedEvents:true,strictHistory:true})
 try{
  g.install();const control=await g.openStreamForTest('control','session/control',{}, {keep:true});const baseline=control[0].value.value.projections.s
  session.projections.seed(baseline);assert.equal(session.projections.get('sessionStats').turns,1);assert.equal(session.projections.get('sessionStats').steps,1)
  const follow=await g.openStreamForTest('follow','session/follow',{request:{address:{kind:'session',sessionId:'s'}}},{keep:true})
  const second=turn('b',2);history=[...history,second];onEvent({eventType:'turnCompleted',turn:second});await new Promise(r=>setTimeout(r,10))
  const frames=control.filter(f=>f.value?.type==='projection');assert.equal(frames.length,1);const projection=frames[0].value;assert.equal(projection.sessionId,'s');assert.equal(baseline.asOfSeq,follow[0].value.cursor);assert.ok(projection.seq>baseline.asOfSeq)
  for(const change of projection.changes)session.projections.apply(change.key,change.val,projection.seq)
  assert.equal(session.projections.get('sessionStats').turns,2);assert.equal(session.projections.get('sessionStats').steps,2)
  assert.equal(follow.filter(f=>f.value?.type==='event'&&f.value.event.type==='user/message').length,1)
  onEvent({eventType:'turnCompleted',turn:second});await new Promise(r=>setTimeout(r,10));const last=control.at(-1).value;for(const change of last.changes??[])session.projections.apply(change.key,change.val,last.seq);assert.equal(session.projections.get('sessionStats').turns,2)
 }finally{g.disposeTestSockets();globalThis.fetch=old.fetch;globalThis.WebSocket=old.WebSocket;globalThis.location=old.location}
})

test('running snapshot completion resyncs stock journal and stats, late control catches up',async()=>{
 const {createHostGateway}=await import('../../webui-build/src/pharos-host/dsh-gateway.js')
 const old={fetch:globalThis.fetch,WebSocket:globalThis.WebSocket,location:globalThis.location};globalThis.location={href:'http://localhost/'}
 const stock=new Session('s',{});let onEvent,resyncs=0;const meta={sessionId:'s',workspacePath:'/',status:'idle'}
 const first={sessionId:'s',turnId:'a',turnNumber:1,status:'completed',createdAt:'2026-01-01T00:00:00Z',parts:[{type:'userText',text:'first'},{type:'text',text:'first reply'}]}
 const running={sessionId:'s',turnId:'b',turnNumber:2,status:'in_progress',createdAt:'2026-01-01T00:00:01Z',parts:[{type:'userText',text:'second'}]};let history=[first,running]
 const api={listSessions:async()=>[meta],history:async()=>history,progress:async()=>({}),config:async()=>({}),openEvents:h=>{onEvent=h.onEvent;return()=>{}}}
 let g;const install=snap=>stock.installWindow(snap.records,false,snap.projections,snap.assistantStream)
 g=createHostGateway({api,chrome:{},sessionScopedEvents:true,strictHistory:true,resyncSession:async()=>{resyncs++;g.state.streams.delete('follow');const next=await g.openStreamForTest('reopened','session/follow',{request:{address:{kind:'session',sessionId:'s'}}},{keep:true});install(next[0].value)}})
 try{
  g.install();const control=await g.openStreamForTest('control','session/control',{}, {keep:true});stock.projections.seed(control[0].value.value.projections.s)
  const follow=await g.openStreamForTest('follow','session/follow',{request:{address:{kind:'session',sessionId:'s'}}},{keep:true});install(follow[0].value)
  const completed={...running,status:'completed',completedAt:'2026-01-01T00:00:02Z',parts:[...running.parts,{type:'text',text:'final'}]};history=[first,completed]
  onEvent({eventType:'turnCompleted',turn:completed});onEvent({eventType:'turnCompleted',turn:completed});await new Promise(r=>setTimeout(r,15))
  const updates=control.filter(f=>f.value?.type==='projection');assert.ok(updates.length>=1);assert.ok(updates[0].value.seq>control[0].value.value.projections.s.asOfSeq)
  for(const f of updates)for(const c of f.value.changes)stock.projections.apply(c.key,c.val,f.value.seq)
  const events=stock.eventSource.getSnapshot().entries.map(x=>x.event);assert.equal(resyncs,1);assert.equal(events.filter(x=>x.type==='user/message').length,2);assert.equal(events.filter(x=>x.type==='turn/end').length,2);assert.ok(JSON.stringify(events).includes('final'));assert.equal(stock.projections.get('sessionStats').turns,2);assert.equal(stock.projections.get('sessionStats').steps,2);assert.equal(stock.projections.get('turnOutline')[1].response,'final')
  const lateControl=await g.openStreamForTest('late','session/control',{}, {keep:true});const lateFollow=await g.openStreamForTest('latefollow','session/follow',{request:{address:{kind:'session',sessionId:'s'}}},{keep:true});assert.equal(lateControl[0].value.value.projections.s.asOfSeq,lateFollow[0].value.cursor);assert.equal(lateControl[0].value.value.projections.s.values.sessionStats.turns,2)
 }finally{g.disposeTestSockets();globalThis.fetch=old.fetch;globalThis.WebSocket=old.WebSocket;globalThis.location=old.location}
})

test('stock projection refuses older watermark after shortened history: rewrite requires explicit new generation',()=>{
 const stock=new Session('s',{});stock.projections.seed({asOfSeq:20,values:{sessionStats:{turns:2,steps:2}}});stock.projections.seed({asOfSeq:3,values:{sessionStats:{turns:1,steps:1}}});assert.equal(stock.projections.get('sessionStats').turns,2)
})
