/** Session-only opaque operation references; never stores card or answer data. */
type Entry={account:string;tenant:string;channel:string;operationId:string}
const key='pharos.native-human.operations.v1'
function read(storage:Storage):Entry[]{const raw=storage.getItem(key);if(raw===null)return [];const value:unknown=JSON.parse(raw);if(!Array.isArray(value)||value.length>64)throw new Error('Operation storage unavailable');return value.map(v=>{if(!v||typeof v!=='object'||Array.isArray(v))throw new Error('Operation storage unavailable');const x=v as Record<string,unknown>;if(Object.keys(x).sort().join(',')!=='account,channel,operationId,tenant'||!['account','tenant','channel','operationId'].every(k=>typeof x[k]==='string'&&(x[k] as string).length>0))throw new Error('Operation storage unavailable');return {account:x.account as string,tenant:x.tenant as string,channel:x.channel as string,operationId:x.operationId as string}})}
function write(storage:Storage,items:Entry[]){const value=JSON.stringify(items);storage.setItem(key,value);if(storage.getItem(key)!==value)throw new Error('Operation storage unavailable')}
export function getNativeOperation(storage:Storage,account:string,tenant:string,channel:string){return read(storage).find(e=>e.account===account&&e.tenant===tenant&&e.channel===channel)?.operationId??null}
export function putNativeOperation(storage:Storage,account:string,tenant:string,channel:string,operationId:string){const items=read(storage);if(items.some(e=>e.account===account&&e.tenant===tenant&&e.channel===channel)||items.length>=64)throw new Error('Operation pending');write(storage,[...items,{account,tenant,channel,operationId}])}
export function reconcileNativeOperations(storage:Storage,account:string){const items=read(storage);write(storage,items.filter(e=>e.account===account))}
export function clearNativeOperations(storage:Storage){storage.removeItem(key)}

export function clearNativeOperation(storage:Storage,account:string,tenant:string,channel:string,operationId:string){const items=read(storage);write(storage,items.filter(e=>!(e.account===account&&e.tenant===tenant&&e.channel===channel&&e.operationId===operationId)))}
