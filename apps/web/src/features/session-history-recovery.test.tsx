// @vitest-environment jsdom
import {afterEach, expect, it, vi} from 'vitest'
import {act,cleanup,fireEvent,render,screen,waitFor} from '@testing-library/react'
import {SessionWorkspace} from './session-workspace'
class Port { close=vi.fn();postMessage=vi.fn();onmessage:((event:MessageEvent)=>void)|null=null }
const channels:Array<{port1:Port;port2:Port}>=[]
class Channel {port1=new Port();port2=new Port();constructor(){channels.push(this)}}
afterEach(()=>{cleanup();vi.unstubAllGlobals();localStorage.clear();channels.length=0})
it('new frame reads pending send and unknown stop without replaying either POST',async()=>{
 vi.stubGlobal('MessageChannel',Channel);let finishSend!:(r:Response)=>void;let requestId='',operationId='',sends=0,stops=0,requestGets=0,stopGets=0
 vi.stubGlobal('fetch',vi.fn(async(input:RequestInfo|URL,init?:RequestInit)=>{const url=String(input)
  if(url.endsWith('/hosts'))return Response.json({hosts:[{hostId:'m',isThisHost:true}]})
  if(url.endsWith('/machines/m/sessions'))return Response.json({machineId:'m',sessions:[{machineId:'m',sessionId:'s'}]})
  if(url.endsWith('/messages')){sends++;requestId=JSON.parse(String(init?.body)).requestId;return new Promise<Response>(resolve=>{finishSend=resolve})}
  if(url.endsWith('/interrupt-request')){stops++;operationId=JSON.parse(String(init?.body)).interruptOperationId;throw new TypeError('lost')}
  if(url.includes('/interrupt-operations/')){stopGets++;return Response.json({sessionId:'s',requestId,operationId,turnId:'t',state:'unknown',terminalStatus:null})}
  if(url.includes('/requests/')){requestGets++;return Response.json({sessionId:'s',requestId,state:'running',turn:null})}
  throw Error('unexpected fixture request')
 }))
 const connection={source:'node-owner' as const,endpoint:'http://127.0.0.1:1111',principalId:'p',hostId:'m',authorizationRevision:'r1',bearerToken:'synthetic'};const selection={machineId:'m',sessionId:'s'}
 render(<SessionWorkspace connection={connection} selection={selection} frameUrl="/dsh-session/index.html" />)
 const first=screen.getByTitle('Session') as HTMLIFrameElement;const post=vi.spyOn(first.contentWindow!,'postMessage');fireEvent.load(first);const nonce=(post.mock.calls[0][0] as {nonce:string}).nonce
 act(()=>{channels[0].port1.onmessage?.({data:{type:'ready',nonce}} as MessageEvent);channels[0].port1.onmessage?.({data:{type:'call',id:1,method:'sendMessage',args:['s','synthetic',{requestId:'request-a',mode:'queue'}]}} as MessageEvent)})
 await waitFor(()=>expect(sends).toBe(1))
 act(()=>channels[0].port1.onmessage?.({data:{type:'call',id:2,method:'stopSession',args:['s']}} as MessageEvent))
 await waitFor(()=>expect(screen.getByText('Stop outcome is unknown. Check the owner record.')).toBeTruthy());expect(stops).toBe(1)
 act(()=>channels[0].port1.onmessage?.({data:{type:'recovery-status',sessionId:'s',ok:false}} as MessageEvent));fireEvent.click(screen.getByRole('button',{name:'Retry'}))
 const second=screen.getByTitle('Session') as HTMLIFrameElement;expect(second).not.toBe(first);const post2=vi.spyOn(second.contentWindow!,'postMessage');fireEvent.load(second);const nonce2=(post2.mock.calls[0][0] as {nonce:string}).nonce
 act(()=>{channels[1].port1.onmessage?.({data:{type:'ready',nonce:nonce2}} as MessageEvent);channels[1].port1.onmessage?.({data:{type:'recovery-status',sessionId:'s',ok:true}} as MessageEvent)})
 await waitFor(()=>expect(screen.getByText('A previous submission is still uncertain.')).toBeTruthy());await waitFor(()=>expect(screen.getByText('Stop outcome is unknown. Check the owner record.')).toBeTruthy())
 expect(sends).toBe(1);expect(stops).toBe(1);expect(requestGets).toBeGreaterThan(0);expect(stopGets).toBeGreaterThan(1)
 expect(Object.values(localStorage).some(v=>String(v).includes('request-a'))).toBe(true);expect(Object.values(localStorage).some(v=>String(v).includes(operationId))).toBe(true)
 finishSend(Response.json({sessionId:'s',turnId:'t',status:'completed'}))
})
