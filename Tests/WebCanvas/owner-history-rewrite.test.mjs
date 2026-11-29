import test from 'node:test'
import assert from 'node:assert/strict'
import {createHostGateway} from '../../webui-build/src/pharos-host/dsh-gateway.js'
const delay=()=>new Promise(r=>setTimeout(r,10))
const turn=(id,n,status='completed',text='reply')=>({sessionId:'s',turnId:id,turnNumber:n,status,createdAt:'2026-01-01T00:00:00Z',parts:[{type:'userText',text:'prompt'},{type:'text',text}]})
async function fixture(initial){
 let history=structuredClone(initial), onEvent,stops=0,sends=0,resyncs=0;const recovery=[];const s={sessionId:'s',workspacePath:'/',status:'idle'}
 const old={fetch:globalThis.fetch,WebSocket:globalThis.WebSocket,location:globalThis.location};globalThis.location={href:'http://localhost/'}
 const api={listSessions:async()=>[s],history:async()=>structuredClone(history),progress:async()=>({}),config:async()=>({}),openEvents:h=>{onEvent=h.onEvent;return()=>{}},stopSession:async()=>{stops++;return {state:'pending'}},sendMessage:async()=>{sends++;return {sessionId:'s',turnId:'new',status:'completed'}}}
 const g=createHostGateway({api,chrome:{},sessionScopedEvents:true,strictHistory:true,resyncSession:async()=>{resyncs++},onSessionRecovery:(_s,ok)=>recovery.push(ok)})
 g.install();const control=await g.openStreamForTest('control','session/control',{}, {keep:true});await g.openStreamForTest('follow','session/follow',{request:{address:{kind:'session',sessionId:'s'}}},{keep:true})
 return {g,control,recovery,setHistory:v=>{history=structuredClone(v)},event:e=>onEvent(e),counts:()=>({sends,stops,resyncs}),close:()=>{g.disposeTestSockets();g.dispose();globalThis.fetch=old.fetch;globalThis.WebSocket=old.WebSocket;globalThis.location=old.location}}
}
for(const mode of ['shorten','same-length-edit'])test(`${mode} fails closed and keeps stop available`,async()=>{
 const first=turn('a',1),second=turn('b',2),f=await fixture([first,second]);try{
 f.setHistory(mode==='shorten'?[first]:[first,turn('b',2,'completed','changed')]);f.event({eventType:'sessionResyncRequired',sessionId:'s'});await delay();assert.equal(f.recovery.at(-1),false);assert.equal(f.counts().resyncs,0)
 const before=f.control.length;f.event({eventType:'turnCompleted',turn:second});await delay();assert.equal(f.control.length,before);assert.equal(f.recovery.at(-1),false)
 await assert.rejects(f.g.handleUnaryForTest('session/prompt',{request:{sessionId:'s',requestId:'new',mode:'queue',content:[{type:'text',text:'x'}]}}),/history changed/i);assert.equal(f.counts().sends,0)
 assert.deepEqual(await f.g.handleUnaryForTest('session/cancel',{sessionId:'s'}),{state:'pending'});assert.equal(f.counts().stops,1)
 }finally{f.close()}
})
test('running tail may complete and normal append resync remains allowed',async()=>{
 const a=turn('a',1),running=turn('b',2,'in_progress','partial'),f=await fixture([a,running]);try{f.setHistory([a,turn('b',2,'completed','partial final')]);f.event({eventType:'sessionResyncRequired',sessionId:'s'});await delay();assert.equal(f.recovery.at(-1),true);assert.equal(f.counts().resyncs,1)}finally{f.close()}
})

test('old generation late history cannot publish after disposal',async()=>{
 let onEvent,release;let deferred=false;const original=turn('a',1),meta={sessionId:'s',workspacePath:'/',status:'idle'};const old={fetch:globalThis.fetch,WebSocket:globalThis.WebSocket,location:globalThis.location};globalThis.location={href:'http://localhost/'}
 const api={listSessions:async()=>[meta],history:async()=>deferred?await new Promise(r=>{release=r}):[structuredClone(original)],progress:async()=>({}),config:async()=>({}),openEvents:h=>{onEvent=h.onEvent;return()=>{}}}
 const g=createHostGateway({api,chrome:{},sessionScopedEvents:true,strictHistory:true,resyncSession:async()=>{throw Error('must not resync')}})
 try{g.install();const control=await g.openStreamForTest('c','session/control',{}, {keep:true});deferred=true;onEvent({eventType:'sessionResyncRequired',sessionId:'s'});await delay();const before=control.length;g.disposeTestSockets();g.dispose();release([turn('b',1)]);await delay();assert.equal(control.length,before);assert.equal(g.state.turns.get('s')[0].turnId,'a')}finally{globalThis.fetch=old.fetch;globalThis.WebSocket=old.WebSocket;globalThis.location=old.location}
})

test('rewriting user prompt in running tail requires recovery',async()=>{
 const running=turn('a',1,'in_progress','partial'),f=await fixture([running]);try{const changed=turn('a',1,'in_progress','partial');changed.parts[0].text='different';f.setHistory([changed]);f.event({eventType:'sessionResyncRequired',sessionId:'s'});await delay();assert.equal(f.recovery.at(-1),false)}finally{f.close()}
})

test('running text retraction and invalid status fail, but terminal metadata and usage can enrich',async()=>{
 for(const mode of ['retract','unknown-status','enrich']){
  const running=turn('a',1,'in_progress','partial'),f=await fixture([running]);try{
   const next=turn('a',1,mode==='unknown-status'?'invented':'completed',mode==='retract'?'part':'partial final');if(mode==='enrich'){next.completedAt='2026-01-01T00:00:01Z';next.parts.push({type:'usage',outputTokens:10});next.assistantText=['partial final']}
   f.setHistory([next]);f.event({eventType:'sessionResyncRequired',sessionId:'s'});await delay();assert.equal(f.recovery.at(-1),mode==='enrich')
  }finally{f.close()}
 }
})

test('superseded concurrent normal history read is ignored without false recovery failure',async()=>{
 let onEvent,finishSend,resolveFirst,resolveSecond,calls=0;const a=turn('a',1),b=turn('b',2),meta={sessionId:'s',workspacePath:'/',status:'idle'},recovery=[];const old={fetch:globalThis.fetch,WebSocket:globalThis.WebSocket,location:globalThis.location};globalThis.location={href:'http://localhost/'}
 const api={listSessions:async()=>[meta],history:async()=>{calls++;if(calls===1)return [structuredClone(a)];return await new Promise(r=>{if(calls===2)resolveFirst=r;else resolveSecond=r})},progress:async()=>({}),config:async()=>({}),openEvents:h=>{onEvent=h.onEvent;return()=>{}},sendMessage:()=>new Promise(r=>{finishSend=r})}
 const g=createHostGateway({api,chrome:{},sessionScopedEvents:true,strictHistory:true,refreshTurnOnReceipt:true,onSessionRecovery:(_s,ok)=>recovery.push(ok)})
 try{g.install();await g.openStreamForTest('control','session/control',{}, {keep:true});const send=g.handleUnaryForTest('session/prompt',{request:{sessionId:'s',requestId:'r',mode:'queue',content:[{type:'text',text:'x'}]}});onEvent({eventType:'sessionResyncRequired',sessionId:'s'});await delay();finishSend(b);await delay();assert.equal(typeof resolveFirst,'function');assert.equal(typeof resolveSecond,'function');resolveSecond([structuredClone(a),structuredClone(b)]);await send;resolveFirst([structuredClone(a)]);await delay();assert.equal(recovery.includes(false),false);assert.equal(g.state.invalidHistory.size,0);assert.equal(g.state.turns.get('s').length,2)}finally{g.disposeTestSockets();g.dispose();globalThis.fetch=old.fetch;globalThis.WebSocket=old.WebSocket;globalThis.location=old.location}
})

test('completed enrichment without a journal watermark advance asks for recovery',async()=>{
 const old=turn('a',1,'completed','partial'),f=await fixture([old]);try{const next=turn('a',1,'completed','partial full');next.completedAt='2026-01-01T00:00:01Z';next.parts.push({type:'usage',outputTokens:10});f.setHistory([next]);f.event({eventType:'sessionResyncRequired',sessionId:'s'});await delay();assert.equal(f.recovery.at(-1),false)}finally{f.close()}
})

test('same-cursor completed text or usage enrichment requires new generation instead of stale projection',async()=>{
 for(const mode of ['text','usage']){
  const original=turn('a',1,'completed','partial');if(mode==='usage')original.parts.push({type:'usage',outputTokens:1})
  const f=await fixture([original]);try{const next=structuredClone(original);if(mode==='text')next.parts[1].text='partial more';else next.parts[2].outputTokens=2;f.setHistory([next]);f.event({eventType:'sessionResyncRequired',sessionId:'s'});await delay();assert.equal(f.recovery.at(-1),false);assert.equal(f.counts().resyncs,0);assert.equal(f.g.state.invalidHistory.has('s'),true)}finally{f.close()}
 }
})
