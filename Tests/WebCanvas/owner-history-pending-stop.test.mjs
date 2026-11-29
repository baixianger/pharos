import test from 'node:test'
import assert from 'node:assert/strict'
import {createOwnerSession} from '../../apps/web/src/data/owner-session.ts'

test('a new owner generation reads the same pending send and unknown stop without another POST',async()=>{
 const values=new Map();globalThis.localStorage={get length(){return values.size},key:i=>[...values.keys()][i]??null,getItem:k=>values.get(k)??null,setItem:(k,v)=>values.set(k,String(v)),removeItem:k=>values.delete(k)}
 const connection={source:'node-owner',endpoint:'http://127.0.0.1:1111',principalId:'p',hostId:'m',authorizationRevision:'r1',bearerToken:'synthetic'};const selection={machineId:'m',sessionId:'s'}
 let started,finishSend;const ready=new Promise(r=>{started=r});let posts=0,stopPosts=0,operation
 const fetcher=async(input,init={})=>{const url=String(input)
  if(url.endsWith('/hosts'))return Response.json({hosts:[{hostId:'m',isThisHost:true}]})
  if(url.endsWith('/machines/m/sessions'))return Response.json({machineId:'m',sessions:[{machineId:'m',sessionId:'s'}]})
  if(url.endsWith('/messages')){posts++;started();return new Promise(r=>{finishSend=r})}
  if(url.endsWith('/interrupt-request')){stopPosts++;operation=JSON.parse(init.body).interruptOperationId;throw new TypeError('lost')}
  if(url.includes('/interrupt-operations/'))return Response.json({sessionId:'s',requestId:'request-a',operationId:operation,turnId:'t',state:'unknown',terminalStatus:null})
  if(url.endsWith('/requests/request-a'))return Response.json({sessionId:'s',requestId:'request-a',state:'running',turn:null})
  throw Error('unexpected request')
 }
 const first=createOwnerSession(connection,selection,fetcher);const sending=first.invoke('sendMessage',['s','hello',{requestId:'request-a'}]);await ready
 assert.equal((await first.invoke('stopSession',['s'])).state,'unknown');first.close()
 const next=createOwnerSession({...connection,authorizationRevision:'r2'},selection,fetcher)
 assert.equal((await next.invoke('recoverSubmission',['s'])).state,'pending');const recovered=await next.invoke('recoverInterrupts',['s']);assert.equal(recovered.length,1);assert.equal(recovered[0].requestId,'request-a');assert.equal(recovered[0].operationId,operation);assert.equal(recovered[0].state,'unknown')
 assert.equal(posts,1);assert.equal(stopPosts,1);assert.ok([...values.values()].some(v=>v==='request-a'));assert.ok([...values.values()].some(v=>v.includes(operation)))
 finishSend(Response.json({sessionId:'s',turnId:'t',status:'completed'}));await sending.catch(()=>{});next.close()
})
