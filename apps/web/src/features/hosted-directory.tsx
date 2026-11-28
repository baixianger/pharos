import { Alert, AlertDescription, AlertAction } from '@/components/ui/alert'
import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { useMemo, useState } from 'react'
import { ChevronDown, Monitor } from 'lucide-react'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { useQuery } from '@tanstack/react-query'
import { ProviderIcon } from '@/features/provider-icon'
import { HostedAgentStatusDot } from '@/features/agent-status-dot'
import { SessionContextRing } from '@/features/session-context-ring'
import { Button } from '@/components/ui/button'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { createOwnerMachineReader, readAllOwnerSessions, type LocalSession, type OwnerConnection } from '@/data/machine-read'
import { createHostedDirectoryClient, type DirectoryNode, type DirectorySession } from '@/data/hosted-directory'
const client=createHostedDirectoryClient((input, init) => globalThis.fetch(input, init))
type Project={projectId:string;name:string;locations?:{hostId:string;path:string}[]}
type Props={tenant:string;principal:string;revision:number;projects:Project[];mode:'sessions'|'machines';dense?:boolean;owner?:OwnerConnection;ownerScope?:string;onSelectLocal?:(sessionId:string)=>void;onSelectNode?:(node:DirectoryNode)=>void;onSelectSession?:(session:DirectorySession)=>void}
type Row={key:string;name:string;provider:string|null;machineKey:string;machineLabel:string;projectId:string|null;select:()=>void;nodeId?:string;sessionId?:string}
export function HostedDirectory({tenant,principal,revision,projects,mode,dense=false,owner,ownerScope,onSelectLocal,onSelectNode,onSelectSession}:Props){
 const [group,setGroup]=useState<'machine'|'project'>('machine')
 const reader=useMemo(()=>owner?createOwnerMachineReader(owner):null,[owner])
 const local=useQuery({queryKey:['owner-session-navigation',ownerScope,reader?.scopeKey],enabled:mode==='sessions' && !!reader,queryFn:({signal})=>readAllOwnerSessions(reader!,signal),retry:false})
 const nodes=useQuery({queryKey:['directory-nodes',principal,tenant,revision],queryFn:({signal})=>client.nodes(tenant,signal),retry:false})
 const sessions=useQuery({queryKey:['directory-sessions',principal,tenant,revision],queryFn:({signal})=>client.sessions(tenant,signal),retry:false})
 const ns=nodes.error?[]:nodes.data??[], ss=sessions.error?[]:sessions.data??[]
 const localRows=local.error?[]:local.data?.sessions??[]
 const localProject=(s:LocalSession):string|null=>{if(!s.workspacePath)return null;const matches=projects.filter(p=>p.locations?.some(l=>l.hostId===s.machineId&&l.path===s.workspacePath));return matches.length===1?matches[0].projectId:null}
 const projectName=(id:string|null)=>id===null?'Unknown project':projects.find(p=>p.projectId===id)?.name??'Unknown project'
 const machineName=(id:string)=>ns.find(n=>n.nodeId===id)?.displayName??'Unknown machine'
 const rows:Row[]=[...ss.map(s=>({key:JSON.stringify(['shared',s.nodeId,s.sessionRef]),name:s.name,provider:s.providerType,machineKey:JSON.stringify(['shared',s.nodeId]),machineLabel:machineName(s.nodeId),projectId:s.projectRef,select:()=>onSelectSession?.(s),nodeId:s.nodeId,sessionId:s.sessionRef})),...localRows.map(s=>({key:JSON.stringify(['local',s.machineId,s.sessionId]),name:s.title||'Untitled session',provider:s.agentType,machineKey:JSON.stringify(['local',s.machineId]),machineLabel:s.machineId,projectId:localProject(s),select:()=>onSelectLocal?.(s.sessionId)}))]
 const nodeKeys=[...new Set([...ns.map(n=>JSON.stringify(['shared',n.nodeId])),...rows.map(r=>r.machineKey)])]
 const projectKeys=[...new Set(rows.map(r=>r.projectId))]
 function machineLabel(key:string){const row=rows.find(r=>r.machineKey===key);if(row)return row.machineLabel;const node=ns.find(n=>JSON.stringify(['shared',n.nodeId])===key);return node?.displayName??'Unknown machine'}
 function machineButton(key:string){const node=ns.find(n=>JSON.stringify(['shared',n.nodeId])===key);return node?<Button variant="ghost" size="sm" className="h-8 w-full min-w-0 justify-start px-2 text-xs" title={node.displayName} onClick={()=>onSelectNode?.(node)}><Monitor data-icon="inline-start"/><span className="truncate">{node.displayName}</span></Button>:<span className="block truncate px-2 text-xs" title={machineLabel(key)}>{machineLabel(key)}</span>}
 function sessionRows(list:Row[]){return <ul className="flex flex-col gap-0.5">{list.map(r=><li key={r.key} className="flex min-w-0 items-center gap-1"><Button variant="ghost" size="sm" className="h-8 min-w-0 flex-1 justify-start gap-2 px-2 text-xs" title={r.name} onClick={r.select}><ProviderIcon provider={r.provider}/><span className="min-w-0 flex-1 truncate text-left">{r.name}</span></Button>{mode==='sessions'&&r.nodeId&&r.sessionId?<span className="flex shrink-0 items-center gap-1 pe-1"><HostedAgentStatusDot tenant={tenant} nodeId={r.nodeId} sessionId={r.sessionId}/><SessionContextRing tenant={tenant} nodeId={r.nodeId} sessionId={r.sessionId}/></span>:null}</li>)}</ul>}
 const heading=mode==='sessions'?'Sessions':'Machines'
 return <section aria-label="Shared directory" className={dense?'flex min-w-0 flex-col gap-2 text-xs':'flex min-w-0 flex-col gap-2 text-sm'}>
  {!dense&&<div className="flex items-center gap-2"><h2 className="text-sm font-medium">{heading}</h2><Button size="sm" variant="outline" className="h-7" onClick={()=>{void nodes.refetch();void sessions.refetch();if(reader&&mode==='sessions')void local.refetch()}}>Refresh</Button></div>}
  <div className="flex items-center gap-1">
   <ToggleGroup type="single" size="sm" spacing={0} aria-label="Group shared directory" value={group} onValueChange={v=>{if(v==='machine'||v==='project')setGroup(v)}}>
    <ToggleGroupItem value="machine" className="h-7 px-2 text-xs">Machine</ToggleGroupItem>
    <ToggleGroupItem value="project" className="h-7 px-2 text-xs">Project</ToggleGroupItem>
   </ToggleGroup>
   {dense&&<Button size="sm" variant="ghost" className="ms-auto h-7 px-2 text-xs" onClick={()=>{void nodes.refetch();void sessions.refetch();if(reader&&mode==='sessions')void local.refetch()}}>Refresh</Button>}
  </div>
 {(nodes.isLoading||sessions.isLoading||local.isLoading)&&<p role="status" className="px-2 text-xs text-muted-foreground">Loading…</p>}{(nodes.error||sessions.error)&&<Alert variant="destructive"><AlertDescription>Shared directory unavailable.</AlertDescription><AlertAction><Button variant="outline" size="sm" className="h-7" onClick={()=>{void nodes.refetch();void sessions.refetch()}}>Retry</Button></AlertAction></Alert>}{local.error&&<Alert variant="destructive"><AlertDescription>Local sessions unavailable.</AlertDescription><AlertAction><Button variant="outline" size="sm" className="h-7" onClick={()=>void local.refetch()}>Retry local</Button></AlertAction></Alert>}{local.data && !local.error && (local.data.inventoryStale||local.data.sourceComplete===false)&&<p className="px-2 text-xs text-muted-foreground">Partial inventory</p>}{!nodes.error&&!sessions.error&&!nodes.isLoading&&!sessions.isLoading&&(mode!=='sessions'||!reader||(local.isSuccess&&!local.data.inventoryStale&&local.data.sourceComplete===true))&&!ns.length&&!rows.length&&<Empty className="border-0 p-2"><EmptyHeader><EmptyTitle className="text-sm">{mode==='sessions'?'No sessions.':'No machines.'}</EmptyTitle></EmptyHeader></Empty>}
 {group==='machine'?nodeKeys.map(key=><Collapsible key={key} defaultOpen><div className="flex min-w-0 items-center"><CollapsibleTrigger asChild><Button variant="ghost" size="icon-sm" className="size-7" aria-label={`Toggle machine ${machineLabel(key)}`}><ChevronDown /></Button></CollapsibleTrigger>{machineButton(key)}</div><CollapsibleContent>{[...new Set(rows.filter(r=>r.machineKey===key).map(r=>r.projectId))].map(project=><Collapsible key={JSON.stringify(project)} defaultOpen><CollapsibleTrigger asChild><Button variant="ghost" size="sm" className="h-7 w-full min-w-0 justify-start px-2 text-xs" title={projectName(project)}><ChevronDown data-icon="inline-start"/><span className="truncate">{projectName(project)}</span></Button></CollapsibleTrigger><CollapsibleContent>{sessionRows(rows.filter(r=>r.machineKey===key&&r.projectId===project))}</CollapsibleContent></Collapsible>)}</CollapsibleContent></Collapsible>):projectKeys.map(project=><Collapsible key={JSON.stringify(project)} defaultOpen><CollapsibleTrigger asChild><Button variant="ghost" size="sm" className="h-7 w-full min-w-0 justify-start px-2 text-xs" title={projectName(project)}><ChevronDown data-icon="inline-start"/><span className="truncate">{projectName(project)}</span></Button></CollapsibleTrigger><CollapsibleContent>{[...new Set(rows.filter(r=>r.projectId===project).map(r=>r.machineKey))].map(key=><Collapsible key={key} defaultOpen><div className="flex min-w-0 items-center"><CollapsibleTrigger asChild><Button variant="ghost" size="icon-sm" className="size-7" aria-label={`Toggle machine ${machineLabel(key)}`}><ChevronDown /></Button></CollapsibleTrigger>{machineButton(key)}</div><CollapsibleContent>{sessionRows(rows.filter(r=>r.projectId===project&&r.machineKey===key))}</CollapsibleContent></Collapsible>)}</CollapsibleContent></Collapsible>)}
 </section>
}
