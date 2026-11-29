import { createOwnerMachineReader, MachineReadError, type OwnerConnection } from './machine-read'
export type ResolveDirectoryInput = {serverOrigin:string;tenantId:string;serverNodeId:string;sessionRef:string}
export type ResolvedOwnerSession = {localNodeId:string;sessionId:string;revision:number}
function record(v:unknown):Record<string,unknown>{if(!v||typeof v!=='object'||Array.isArray(v))throw new MachineReadError('invalid-response','Invalid owner response');return v as Record<string,unknown>}
function nonblank(v:unknown):string{if(typeof v!=='string'||!v.trim())throw new MachineReadError('invalid-response','Invalid owner response');return v}
export async function resolveOwnerDirectorySession(connection:OwnerConnection,input:ResolveDirectoryInput,signal:AbortSignal,fetcher:typeof fetch=fetch):Promise<ResolvedOwnerSession>{
 createOwnerMachineReader(connection,fetcher)
 let origin:URL;try{origin=new URL(input.serverOrigin)}catch{throw new MachineReadError('invalid-response','Invalid server origin')}
 if(!['http:','https:'].includes(origin.protocol)||origin.origin!==input.serverOrigin||origin.username||origin.password)throw new MachineReadError('invalid-response','Invalid server origin')
 for(const value of [input.tenantId,input.serverNodeId,input.sessionRef])nonblank(value)
 const base=connection.endpoint.replace(/\/$/,'')
 async function request(path:string,init:RequestInit){let r:Response;try{r=await fetcher(`${base}${path}`,{...init,signal,credentials:'omit',redirect:'error',headers:{Authorization:`Bearer ${connection.bearerToken}`,...init.headers}})}catch(e){if(signal.aborted)throw e;throw new MachineReadError('offline','Owner could not be reached')}if(!r.ok)throw new MachineReadError(r.status===403?'forbidden':r.status===401?'unauthorized':r.status===503?'offline':'http',`HTTP ${r.status}`);try{return await r.json()}catch{throw new MachineReadError('invalid-response','Invalid owner response')}}
 const result=record(await request('/api/v1/node/directory/resolve',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(input)}))
 const localNodeId=nonblank(result.localNodeId),sessionId=nonblank(result.sessionId),revision=result.revision
 if(typeof revision!=='number'||!Number.isSafeInteger(revision)||revision<1)throw new MachineReadError('invalid-response','Invalid owner revision')
 const hosts=record(await request('/api/v1/hosts',{method:'GET'})).hosts
 if(!Array.isArray(hosts)||!hosts.some(host=>{const h=record(host);return (h.hostId??h.nodeId)===localNodeId})||localNodeId!==connection.nodeId)throw new MachineReadError('forbidden','Machine is not authorized by this connection')
 return {localNodeId,sessionId,revision}
}
