import { Alert, AlertDescription } from '@/components/ui/alert'
import { useEffect, useRef, useState } from 'react'
import { Button } from '@/components/ui/button'
import { MachineReadError, type OwnerConnection } from '@/data/machine-read'
import { resolveOwnerDirectorySession } from '@/data/owner-directory-resolver'
import type { DirectorySession } from '@/data/hosted-directory'
export function OpenDirectorySession({connection,tenant,session,onOpen}:{connection:OwnerConnection;tenant:string;session:DirectorySession;onOpen:(machineId:string,sessionId:string)=>void}){
 const [pending,setPending]=useState(false);const [error,setError]=useState('');const controller=useRef<AbortController|null>(null)
 useEffect(()=>()=>controller.current?.abort(),[])
 async function open(){if(pending)return;const c=new AbortController();controller.current=c;setPending(true);setError('');try{const result=await resolveOwnerDirectorySession(connection,{serverOrigin:window.location.origin,tenantId:tenant,serverNodeId:session.nodeId,sessionRef:session.sessionRef},c.signal);if(!c.signal.aborted)onOpen(result.localNodeId,result.sessionId)}catch(e){if(!c.signal.aborted)setError(e instanceof MachineReadError && e.kind==='forbidden'?'Access denied':e instanceof MachineReadError && e.kind==='offline'?'Connection unavailable. Try again.':'Could not open session.')}finally{if(!c.signal.aborted)setPending(false)}}
 return <><Button disabled={pending} onClick={()=>void open()}>Open session</Button>{error&&<Alert variant="destructive"><AlertDescription>{error}</AlertDescription></Alert>}</>
}
