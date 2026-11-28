export type DirectoryPresence = 'recent' | 'stale' | 'unknown'
export type DirectoryNode = {nodeId:string;displayName:string;ownerPrincipalId:string;presence:DirectoryPresence;lastSeenAt:number|null}
export type DirectorySession = {sessionRef:string;nodeId:string;name:string;providerType:string|null;projectRef:string|null;ownerPrincipalId:string;channelIds:string[];presence:DirectoryPresence;lastSeenAt:number|null}
export class DirectoryError extends Error { readonly status?:number; constructor(status?:number) { super('Directory unavailable'); this.status=status } }
function object(v:unknown):Record<string,unknown>{if(!v||typeof v!=='object'||Array.isArray(v))throw new DirectoryError();return v as Record<string,unknown>}
function text(v:unknown):string{if(typeof v!=='string'||!v.trim())throw new DirectoryError();return v}
function nullable(v:unknown):string|null{return v===null?null:text(v)}
function presence(v:unknown):DirectoryPresence{if(v!=='recent'&&v!=='stale'&&v!=='unknown')throw new DirectoryError();return v}
function timestamp(v:unknown):number|null{if(v===null)return null;if(typeof v!=='number'||!Number.isSafeInteger(v)||v<0)throw new DirectoryError();return v}
function node(v:unknown):DirectoryNode{const x=object(v);return {nodeId:text(x.nodeId),displayName:text(x.displayName),ownerPrincipalId:text(x.ownerPrincipalId),presence:presence(x.presence),lastSeenAt:timestamp(x.lastSeenAt)}}
function session(v:unknown):DirectorySession{const x=object(v);if(!Array.isArray(x.channelIds))throw new DirectoryError();return {sessionRef:text(x.sessionRef),nodeId:text(x.nodeId),name:text(x.name),providerType:nullable(x.providerType),projectRef:nullable(x.projectRef),ownerPrincipalId:text(x.ownerPrincipalId),channelIds:x.channelIds.map(text),presence:presence(x.presence),lastSeenAt:timestamp(x.lastSeenAt)}}
export function createHostedDirectoryClient(fetcher:typeof fetch=fetch){
 async function list<T>(tenant:string,path:string,key:string,parse:(v:unknown)=>T,signal:AbortSignal):Promise<T[]>{if(!tenant||tenant==='.'||tenant==='..')throw new DirectoryError();let response:Response;try{response=await fetcher(`/api/v1/tenants/${encodeURIComponent(tenant)}/${path}`,{credentials:'include',cache:'no-store',redirect:'error',signal})}catch(e){if(signal.aborted)throw e;throw new DirectoryError()}if(!response.ok)throw new DirectoryError(response.status);try{const x=object(await response.json());if(!Array.isArray(x[key]))throw new DirectoryError();return (x[key] as unknown[]).map(parse)}catch{throw new DirectoryError()}}
 return {nodes:(tenant:string,signal:AbortSignal)=>list(tenant,'nodes','nodes',node,signal),sessions:(tenant:string,signal:AbortSignal)=>list(tenant,'sessions','sessions',session,signal)}
}

/** Owner-authorized resolution is a separate capability from directory visibility. */
export type DirectorySessionSelection = { tenantId: string; nodeId: string; sessionRef: string }
export type OwnerSessionSelection = { machineId: string; sessionId: string }
export interface OwnerSessionResolver {
  resolve(selection: DirectorySessionSelection, signal: AbortSignal): Promise<OwnerSessionSelection>
}
