import { useEffect, useMemo, useRef, useState } from 'react'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { Field, FieldGroup, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { createProjectRegistryClient, ProjectRegistryError, type TenantProject } from '@/data/project-registry'

type Client = ReturnType<typeof createProjectRegistryClient>
export type ProjectScope = { principalId: string; tenantId: string }
export type ProjectIntent = { kind: 'create'; name: string; location: { hostId: string; path: string }; key: string } | { kind: 'attach'; projectId: string; location: { hostId: string; path: string } }
export type ProjectRecovery = { scope: ProjectScope; intent: ProjectIntent; projectId?: string }
const defaultClient = createProjectRegistryClient()

/** ProjectScope must come from the verified identity and accessible tenant, never user-entered values. */
export function ProjectRegistration({ scope, client = defaultClient, onAccessLost, onProjectsChanged, onIntentChange, recovery, onRecoveryChange, showHeading = true, prefill }: { showHeading?: boolean; scope: ProjectScope; client?: Client; onAccessLost?: (kind: 'unauthorized' | 'forbidden') => void; onProjectsChanged?: () => void; onIntentChange?: (locked: boolean) => void; recovery?: ProjectRecovery; onRecoveryChange?: (value: ProjectRecovery | null) => void; prefill?: Partial<{ kind: 'create' | 'attach'; name: string; projectId: string; hostId: string; path: string }> }) {
  return <Registration key={JSON.stringify([scope.principalId, scope.tenantId, prefill?.kind, prefill?.projectId, prefill?.hostId, prefill?.path, prefill?.name])} scope={scope} client={client} onAccessLost={onAccessLost} onProjectsChanged={onProjectsChanged} onIntentChange={onIntentChange} recovery={recovery} onRecoveryChange={onRecoveryChange} showHeading={showHeading} prefill={prefill} />
}
function Registration({ scope, client, onAccessLost, onProjectsChanged, onIntentChange, recovery, onRecoveryChange, showHeading, prefill }: { showHeading: boolean; scope: ProjectScope; client: Client; onAccessLost?: (kind: 'unauthorized' | 'forbidden') => void; onProjectsChanged?: () => void; onIntentChange?: (locked: boolean) => void; recovery?: ProjectRecovery; onRecoveryChange?: (value: ProjectRecovery | null) => void; prefill?: Partial<{ kind: 'create' | 'attach'; name: string; projectId: string; hostId: string; path: string }> }) {
  const [projects, setProjects] = useState<TenantProject[] | null>(null)
  const [loading, setLoading] = useState(true)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState('')
  const [conflict, setConflict] = useState(false)
  const [accessLost, setAccessLost] = useState(false)
  const [confirmed, setConfirmed] = useState('')
  const [kind, setKind] = useState<'create' | 'attach'>(recovery?.intent.kind ?? prefill?.kind ?? 'create')
  const [name, setName] = useState(recovery?.intent.kind === 'create' ? recovery.intent.name : prefill?.name ?? '')
  const [projectId, setProjectId] = useState(recovery?.intent.kind === 'attach' ? recovery.intent.projectId : prefill?.projectId ?? '')
  const [hostId, setHostId] = useState(recovery?.intent.location.hostId ?? prefill?.hostId ?? '')
  const [path, setPath] = useState(recovery?.intent.location.path ?? prefill?.path ?? '')
  const [intent, setProjectIntent] = useState<ProjectIntent | null>(recovery?.intent ?? null)
  const active = useRef<AbortController | null>(null)
  const alive = useRef(true)
  const accessLostCallback = useRef(onAccessLost)
  const reportReadFailure = (failure: unknown) => {
    setProjects(null)
    if (failure instanceof ProjectRegistryError && (failure.kind === 'unauthorized' || failure.kind === 'forbidden')) { setAccessLost(true); setProjectIntent(null); setProjectId(''); setName(''); setHostId(''); setPath(''); accessLostCallback.current?.(failure.kind) }
    setError(failure instanceof ProjectRegistryError ? failure.message : 'Project service unavailable.')
  }
  const canSubmit = useMemo(() => Boolean(hostId.trim() && path.trim() && (kind === 'create' ? name.trim() : projectId)), [hostId, path, kind, name, projectId])
  useEffect(() => {
    alive.current = true
    const controller = new AbortController(); active.current = controller
    client.listProjects(scope.tenantId, controller.signal).then(result => { if (alive.current && !controller.signal.aborted) { setProjects(result); if (recovery) { const intent = recovery.intent; const found = recovery.projectId && result.find(project => project.projectId === recovery.projectId && (intent.kind !== 'create' || project.name === intent.name) && project.locations.some(location => location.hostId === intent.location.hostId && location.path === intent.location.path)); if (found) { setConfirmed(`Confirmed: ${found.name}`); setProjectIntent(null); onRecoveryChange?.(null); onIntentChange?.(false); onProjectsChanged?.() } else setError(recovery.projectId ? 'Previous write was acknowledged but its location is not confirmed. Retry the same request or discard it.' : 'Previous request may have reached the server. Retry the same request or discard it.') } } }, failure => { if (alive.current && !controller.signal.aborted) { reportReadFailure(failure) } }).finally(() => { if (alive.current && !controller.signal.aborted) setLoading(false) })
    return () => { alive.current = false; controller.abort(); active.current?.abort() }
    // The keyed registration mounts with one scope and its recovery snapshot.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client, scope.tenantId])
  async function submit(request: ProjectIntent) {
    if (pending || conflict) return
    active.current?.abort()
    const controller = new AbortController(); active.current = controller
    setPending(true); setError(''); setConfirmed('')
    try {
      const written = request.kind === 'create'
        ? await client.createProject(scope.tenantId, { name: request.name, location: request.location }, request.key, controller.signal)
        : await client.attachLocation(scope.tenantId, request.projectId, request.location, controller.signal)
      if (!alive.current || controller.signal.aborted) return
      const id = request.kind === 'create' ? written.projectId : request.projectId
      if (request.kind === 'attach' && written.projectId !== id) throw new Error('Project confirmation did not match.')
      onRecoveryChange?.({ scope, intent: request, projectId: id })
      const current = await client.listProjects(scope.tenantId, controller.signal)
      const verified = current.find(project => project.projectId === id && (request.kind !== 'create' || project.name === request.name) && project.locations.some(location => location.hostId === request.location.hostId && location.path === request.location.path))
      if (!verified) throw new Error('The project location could not be confirmed. Retry this request.')
      if (!alive.current || controller.signal.aborted) return
      setProjects(current); onRecoveryChange?.(null); onIntentChange?.(false); onProjectsChanged?.(); setConfirmed(`Confirmed: ${verified.name}`); setProjectIntent(null); setName(''); setHostId(''); setPath(''); setProjectId('')
    } catch (failure) {
      if (!alive.current || controller.signal.aborted) return
      setProjects(null)
      const denied = failure instanceof ProjectRegistryError && (failure.kind === 'unauthorized' || failure.kind === 'forbidden')
      if (denied) { onIntentChange?.(false); setAccessLost(true); setProjectIntent(null); setProjectId(''); setName(''); setHostId(''); setPath(''); accessLostCallback.current?.(failure.kind) }
      const isConflict = failure instanceof ProjectRegistryError && (failure.status === 409 || failure.kind === 'idempotency-conflict' || failure.kind === 'location-conflict')
      setConflict(isConflict)
      setError(isConflict ? 'Conflict: this request was not changed or overwritten. Start a new request to change it.' : failure instanceof ProjectRegistryError ? `${failure.message}${denied ? '' : ' The result may be unknown; retry the same request.'}` : failure instanceof Error && failure.message === 'The project location could not be confirmed. Retry this request.' ? failure.message : 'The result could not be confirmed. Retry the same request.')
    } finally { if (alive.current && !controller.signal.aborted) setPending(false) }
  }
  const startNew = () => { onRecoveryChange?.(null); onIntentChange?.(false); setProjectIntent(null); setConflict(false); setError(''); setConfirmed(''); setProjectId(''); setProjects(null); setLoading(true); const controller = new AbortController(); active.current = controller; client.listProjects(scope.tenantId, controller.signal).then(result => { if (alive.current && !controller.signal.aborted) setProjects(result) }, failure => { if (alive.current && !controller.signal.aborted) reportReadFailure(failure) }).finally(() => { if (alive.current && !controller.signal.aborted) setLoading(false) }) }
  const discard = () => { onRecoveryChange?.(null); active.current?.abort(); setPending(false); onIntentChange?.(false); setProjectIntent(null); setConflict(false); setError('Request discarded; it may already have reached the server.'); setProjects(null) }
  return <section className="flex min-w-0 flex-col gap-4" aria-label="Projects">
    {showHeading && <h2>Projects</h2>}
    {loading && <p role="status">Loading projects…</p>}
    {error && <Alert variant="destructive"><AlertTitle>Project request</AlertTitle><AlertDescription>{error}</AlertDescription></Alert>}
    {confirmed && <p role="status">{confirmed}</p>}
    {projects && <div className="flex flex-col gap-2">{projects.length ? projects.map(project => <div key={project.projectId} className="min-w-0"><p className="break-all">{project.name}</p>{project.locations.map(location => <p key={JSON.stringify([location.hostId, location.path])} className="break-all">{location.hostId} · {location.path}</p>)}</div>) : <Empty><EmptyHeader><EmptyTitle>No projects.</EmptyTitle></EmptyHeader></Empty>}</div>}
    <form onSubmit={event => { event.preventDefault(); if (intent || !canSubmit) return; const request: ProjectIntent = kind === 'create' ? { kind, name, location: { hostId, path }, key: crypto.randomUUID() } : { kind, projectId, location: { hostId, path } }; onRecoveryChange?.({ scope, intent: request }); onIntentChange?.(true); setProjectIntent(request); void submit(request) }}>
      <FieldGroup><Field><FieldLabel>Registration type</FieldLabel><ToggleGroup type="single" aria-label="Registration type" value={kind} disabled={pending || Boolean(intent)} onValueChange={value => { if (value === 'create' || value === 'attach') setKind(value) }}><ToggleGroupItem value="create">New project</ToggleGroupItem><ToggleGroupItem value="attach">Existing project</ToggleGroupItem></ToggleGroup></Field>
        {kind === 'create' ? <Field><FieldLabel htmlFor="project-name">Project name</FieldLabel><Input id="project-name" value={name} disabled={pending || Boolean(intent)} onChange={event => setName(event.target.value)} /></Field> : <Field><FieldLabel>Choose a project</FieldLabel><div className="flex flex-col gap-2">{projects?.map(project => <Button type="button" key={project.projectId} variant={projectId === project.projectId ? 'secondary' : 'outline'} aria-pressed={projectId === project.projectId} disabled={pending || Boolean(intent)} onClick={() => setProjectId(project.projectId)}>{project.name}</Button>)}</div></Field>}
        <Field><FieldLabel htmlFor="project-host">Machine ID</FieldLabel><Input id="project-host" value={hostId} disabled={pending || Boolean(intent)} onChange={event => setHostId(event.target.value)} /></Field><Field><FieldLabel htmlFor="project-path">Path</FieldLabel><Input id="project-path" value={path} disabled={pending || Boolean(intent)} onChange={event => setPath(event.target.value)} /></Field>
        {!intent ? <Button type="submit" disabled={accessLost || loading || pending || !projects || !canSubmit}>Register</Button> : <div className="flex flex-wrap gap-2">{!conflict && <Button type="button" disabled={pending} onClick={() => void submit(intent)}>Retry same request</Button>}<Button type="button" variant="outline" disabled={pending} onClick={startNew}>Start a new request</Button><Button type="button" variant="outline" onClick={discard}>Discard request</Button></div>}
      </FieldGroup>
    </form>
  </section>
}
