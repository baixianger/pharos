import { useCallback, useEffect, useState } from 'react'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'

type Connection = { id: string; provider: 'github' | 'linear'; identity: Record<string, unknown>; revoked: boolean }
type Provider = 'github' | 'linear'
type Hook = { hookId: string; url: string; providerBinding: { provider: Provider; connectionId: string } | null; revokedAt: number | null }

export function ConnectionsPane({ tenantId }: { tenantId: string }) {
  const [connections, setConnections] = useState<Connection[]>([])
  const [provider, setProvider] = useState<Provider>('github')
  const [secret, setSecret] = useState('')
  const [repository, setRepository] = useState('')
  const [teamId, setTeamId] = useState('')
  const [projectId, setProjectId] = useState('')
  const [status, setStatus] = useState('')
  const [busy, setBusy] = useState(false)
  const [channelId, setChannelId] = useState('')
  const [hooks, setHooks] = useState<Hook[]>([])
  const [setup, setSetup] = useState<{ url: string; secret: string } | null>(null)
  const base = `/api/v1/tenants/${encodeURIComponent(tenantId)}/connections`
  const readConnections = useCallback(async (signal?: AbortSignal) => {
    const response = await fetch(base, { credentials: 'include', cache: 'no-store', redirect: 'error', signal })
    if (!response.ok) throw new Error('Connections unavailable')
    const data = await response.json() as { connections: Connection[] }
    return data.connections
  }, [base])
  const refresh = async () => { setConnections(await readConnections()) }
  useEffect(() => {
    const controller = new AbortController()
    void readConnections(controller.signal).then(data => { if (!controller.signal.aborted) setConnections(data) }, () => { if (!controller.signal.aborted) setStatus('Connections unavailable') })
    return () => controller.abort()
  }, [readConnections])
  async function create(event: React.FormEvent) {
    event.preventDefault(); setBusy(true); setStatus('')
    try {
      const response = await fetch(base, { method: 'POST', credentials: 'include', cache: 'no-store', redirect: 'error', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ provider, secret, ...(provider === 'github' ? { repository } : { ...(teamId ? { teamId } : {}), ...(projectId ? { projectId } : {}) }) }) })
      if (!response.ok) throw new Error('Verification failed')
      setSecret(''); setStatus('Credential saved')
      try { await refresh() } catch { setStatus('Credential saved; list unavailable') }
    } catch { setStatus('Verification or save outcome unknown') } finally { setBusy(false) }
  }
  async function action(id: string, verify: boolean) {
    setBusy(true); setStatus('')
    try {
      const response = await fetch(`${base}/${encodeURIComponent(id)}${verify ? '/verify' : ''}`, { method: verify ? 'POST' : 'DELETE', credentials: 'include', cache: 'no-store', redirect: 'error' })
      if (!response.ok) throw new Error()
      if (verify) {
        const result = await response.json() as { verification: string }
        setStatus(result.verification === 'verified' ? 'Credential verified' : result.verification === 'identityChanged' ? 'Provider identity changed' : 'Provider unavailable or access denied')
      } else { await refresh(); setStatus('Credential removed locally') }
    } catch { setStatus('Connection unavailable') } finally { setBusy(false) }
  }
  const hooksBase = `/api/v1/tenants/${encodeURIComponent(tenantId)}/channels/${encodeURIComponent(channelId)}/webhooks`
  async function loadHooks() {
    setBusy(true); setStatus('')
    try {
      const response = await fetch(hooksBase, { credentials: 'include', cache: 'no-store', redirect: 'error' })
      if (!response.ok) throw new Error()
      const result = await response.json() as { webhooks: Hook[] }
      setHooks(result.webhooks.filter(hook => hook.providerBinding))
    } catch { setStatus('Webhooks unavailable') } finally { setBusy(false) }
  }
  async function rotateHook(hook: Hook) {
    setBusy(true); setStatus(''); setSetup(null)
    try {
      const response = await fetch(`${hooksBase}/${encodeURIComponent(hook.hookId)}/rotate`, { method: 'POST', credentials: 'include', cache: 'no-store', redirect: 'error' })
      if (!response.ok) throw new Error()
      const result = await response.json() as { secret: string }
      setSetup({ url: hook.url, secret: result.secret }); setStatus('Signing secret rotated')
    } catch { setStatus('Rotation outcome unknown; check webhook') } finally { setBusy(false) }
  }
  async function createWebhook(id: string) {
    setBusy(true); setStatus(''); setSetup(null)
    try {
      const response = await fetch(`/api/v1/tenants/${encodeURIComponent(tenantId)}/channels/${encodeURIComponent(channelId)}/provider-webhooks`, { method: 'POST', credentials: 'include', cache: 'no-store', redirect: 'error', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ name: 'Provider webhook', connectionId: id }) })
      if (!response.ok) throw new Error()
      const result = await response.json() as { url: string; secret: string }
      setSetup({ url: result.url, secret: result.secret }); setStatus('Webhook created; readiness unknown')
    } catch { setStatus('Webhook creation outcome unknown; check existing hooks') } finally { setBusy(false) }
  }
  return <section className="space-y-4">
    <h2 className="text-lg font-semibold">Connections</h2>
    <form onSubmit={create} className="flex flex-wrap items-end gap-2">
      <Button type="button" variant={provider === 'github' ? 'default' : 'outline'} onClick={() => setProvider('github')}>GitHub</Button>
      <Button type="button" variant={provider === 'linear' ? 'default' : 'outline'} onClick={() => setProvider('linear')}>Linear</Button>
      {provider === 'github' ? <Input aria-label="Repository" placeholder="owner/repository" value={repository} onChange={event => setRepository(event.target.value)} required /> : <><Input aria-label="Team ID" placeholder="Team ID (optional)" value={teamId} onChange={event => setTeamId(event.target.value)} /><Input aria-label="Project ID" placeholder="Project ID (optional)" value={projectId} onChange={event => setProjectId(event.target.value)} /></>}
      <Input aria-label="Provider credential" type="password" autoComplete="off" placeholder="Credential" value={secret} onChange={event => setSecret(event.target.value)} required />
      <Button type="submit" disabled={busy}>Verify and save</Button>
    </form>
    <Input aria-label="Channel ID for webhook" placeholder="Channel ID" value={channelId} onChange={event => { setChannelId(event.target.value); setHooks([]) }} />
    <Button variant="outline" disabled={busy || !channelId} onClick={() => void loadHooks()}>Load webhooks</Button>
    <ul className="divide-y">{hooks.map(hook => <li key={hook.hookId} className="flex flex-wrap items-center gap-2 py-2"><span>{hook.providerBinding?.provider} · {hook.hookId}</span><span>{hook.revokedAt ? 'Revoked' : 'Readiness unknown'}</span>{!hook.revokedAt && <Button variant="outline" disabled={busy} onClick={() => void rotateHook(hook)}>Rotate signing secret</Button>}</li>)}</ul>
    {status && <div role="status">{status}</div>}
    {setup && <div className="space-y-2"><label>Webhook URL<Input readOnly value={setup.url} /></label><label>Signing secret<Input readOnly value={setup.secret} /></label><Button variant="outline" onClick={() => setSetup(null)}>Done</Button></div>}
    <ul className="divide-y">{connections.map(connection => <li key={connection.id} className="flex flex-wrap items-center gap-2 py-2"><span>{connection.provider === 'github' ? 'GitHub' : 'Linear'} · {String(connection.identity.repository ?? connection.identity.organizationName ?? connection.id)}</span><span>{connection.revoked ? 'Removed' : 'Webhook status unknown'}</span>{!connection.revoked && <><Button variant="outline" disabled={busy || !channelId} onClick={() => void createWebhook(connection.id)}>Create webhook</Button><Button variant="outline" disabled={busy} onClick={() => void action(connection.id, true)}>Verify</Button><Button variant="outline" disabled={busy} onClick={() => void action(connection.id, false)}>Remove credential</Button></>}</li>)}</ul>
  </section>
}
