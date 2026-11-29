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
test('same-cursor enrichment reports recovery and a new stock projection generation sees new values',async()=>{
 const {createHostGateway}=await import('../../webui-build/src/pharos-host/dsh-gateway.js');let onEvent,history;const recovery=[],old={fetch:globalThis.fetch,WebSocket:globalThis.WebSocket,location:globalThis.location};globalThis.location={href:'http://localhost/'}
 const meta={sessionId:'s',workspacePath:'/',status:'idle'};const turn={sessionId:'s',turnId:'a',turnNumber:1,status:'completed',createdAt:'2026-01-01T00:00:00Z',parts:[{type:'userText',text:'x'},{type:'text',text:'before'},{type:'usage',outputTokens:1}]};history=[turn]
 const api={listSessions:async()=>[meta],history:async()=>structuredClone(history),progress:async()=>({}),config:async()=>({}),openEvents:h=>{onEvent=h.onEvent;return()=>{}}};const opts={api,chrome:{},sessionScopedEvents:true,strictHistory:true,onSessionRecovery:(_s,ok)=>recovery.push(ok)};const g=createHostGateway(opts)
 try{g.install();const control=await g.openStreamForTest('c','session/control',{}, {keep:true});const before=control[0].value.value.projections.s;const stock=new Session('s',{});stock.projections.seed(before);assert.equal(stock.projections.get('turnOutline')[0].response,'before');assert.equal(stock.projections.get('tokenUsage').outputTokens,1)
 history=[{...turn,parts:[turn.parts[0],{type:'text',text:'before more'},{type:'usage',outputTokens:2}]}];onEvent({eventType:'sessionResyncRequired',sessionId:'s'});await new Promise(r=>setTimeout(r,10));assert.equal(recovery.at(-1),false);assert.equal(control.filter(x=>x.value?.type==='projection').length,0)
 const next=createHostGateway(opts);const later=await next.openStreamForTest('new','session/control',{},{});const newer=later[0].value.value.projections.s;assert.equal(newer.asOfSeq,before.asOfSeq)
 stock.projections.seed(newer);assert.equal(stock.projections.get('turnOutline')[0].response,'before')
 const replacement=new Session('s',{});replacement.projections.seed(newer);assert.equal(replacement.projections.get('turnOutline')[0].response,'before more');assert.equal(replacement.projections.get('tokenUsage').outputTokens,2)
 }finally{g.disposeTestSockets();g.dispose();globalThis.fetch=old.fetch;globalThis.WebSocket=old.WebSocket;globalThis.location=old.location}
})
