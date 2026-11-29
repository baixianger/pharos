import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { useEffect, useRef, useState } from 'react'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Field, FieldGroup, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { createInvitationClient, InvitationError, type Invitation, type InvitationRole } from '@/data/invitations'

const defaultClient = createInvitationClient()
type Client = ReturnType<typeof createInvitationClient>
export function Invitations({ tenantId, client = defaultClient, onAccessLost, onUncertain, onSettled, uncertain }: { tenantId: string; client?: Client; onAccessLost?: (kind: 'unauthorized' | 'forbidden') => void; onUncertain: () => void; onSettled: () => void; uncertain: boolean }) {
  const [email, setEmail] = useState(''); const [role, setRole] = useState<InvitationRole>('member')
  const [pending, setPending] = useState(false); const [forbidden, setForbidden] = useState(false)
  const [link, setLink] = useState(''); const [error, setError] = useState(''); const [items, setItems] = useState<Invitation[] | null>(null)
  const active = useRef<AbortController | null>(null)
  function fail(failure: unknown, mutation: boolean) {
    if (failure instanceof InvitationError && (failure.kind === 'unauthorized' || failure.kind === 'forbidden')) { setItems(null); if (failure.kind === 'forbidden') setForbidden(true); onAccessLost?.(failure.kind) }
    const unknown = mutation && (!(failure instanceof InvitationError) || ['offline', 'unavailable', 'invalid-response'].includes(failure.kind) || (failure.status ?? 0) >= 500)
    if (unknown) onUncertain()
    setError(unknown ? 'The request may have succeeded. Refresh the list before taking further action.' : failure instanceof InvitationError ? failure.message : 'Invitation request failed.')
  }
  async function load(controller: AbortController): Promise<Invitation[] | null> {
    try { const result = await client.list(tenantId, controller.signal); if (!controller.signal.aborted) setItems(result); return result }
    catch (failure) { if (!controller.signal.aborted) { setItems(null); fail(failure, false) }; return null }
  }
  // The effect starts an asynchronous network request for the current scope.
  // eslint-disable-next-line react-hooks/set-state-in-effect
  useEffect(() => { const controller = new AbortController(); active.current = controller; void load(controller); return () => { controller.abort(); active.current?.abort() } // scope is fixed for this keyed component
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tenantId, client])
  async function create() {
    if (pending || uncertain) return
    const controller = new AbortController(); active.current = controller; setPending(true); onUncertain(); setError(''); setLink('')
    try { const created = await client.create(tenantId, { email, role }, controller.signal); if (!controller.signal.aborted) { setLink(created.acceptLink); setEmail(''); onSettled(); await load(controller) } }
    catch (failure) { if (!controller.signal.aborted) { fail(failure, true); if (failure instanceof InvitationError && failure.status && failure.status < 500) onSettled() } }
    finally { if (!controller.signal.aborted) setPending(false) }
  }
  async function revoke(id: string) {
    if (pending) return
    const controller = new AbortController(); active.current = controller; setPending(true); onUncertain(); setError('')
    try { await client.revoke(tenantId, id, controller.signal); if (!controller.signal.aborted) { const result = await load(controller); if (result?.some(item => item.id === id && item.status === 'revoked')) { if (!uncertain) onSettled() } else setError('Revocation could not be confirmed. Refresh the list.') } }
    catch (failure) { if (!controller.signal.aborted) { fail(failure, true); if (!uncertain && failure instanceof InvitationError && failure.status && failure.status < 500) onSettled() } }
    finally { if (!controller.signal.aborted) setPending(false) }
  }
  return <section aria-label="Invitations" className="flex flex-col gap-4"><h2>Invitations</h2>
    {error && <Alert variant="destructive"><AlertTitle>Invitation request</AlertTitle><AlertDescription>{error}</AlertDescription></Alert>}
    {link && <Alert><AlertTitle>Invitation link</AlertTitle><AlertDescription><span className="break-all">{link}</span><p>Copy this link now. It is only shown once.</p></AlertDescription></Alert>}
    {items && (items.length ? items.map(item => <div key={item.id} className="flex flex-wrap items-center gap-2"><span>{item.email} · {item.role} · {item.status} · {item.expiresAt}</span>{item.status === 'pending' && <Button variant="outline" disabled={pending || forbidden} onClick={() => void revoke(item.id)}>Revoke</Button>}</div>) : <Empty><EmptyHeader><EmptyTitle>No invitations.</EmptyTitle></EmptyHeader></Empty>)}
    <Button variant="outline" disabled={pending} onClick={() => { const controller = new AbortController(); active.current?.abort(); active.current = controller; setError(''); void load(controller) }}>Refresh invitations</Button>
    <form onSubmit={event => { event.preventDefault(); void create() }}><FieldGroup>
      <Field><FieldLabel htmlFor="invite-email">Email</FieldLabel><Input id="invite-email" type="email" required value={email} disabled={pending || uncertain || forbidden} onChange={event => setEmail(event.target.value)} /></Field>
      <Field><FieldLabel>Role</FieldLabel><ToggleGroup type="single" aria-label="Invitation role" value={role} disabled={pending || uncertain || forbidden} onValueChange={value => { if (value === 'member' || value === 'admin') setRole(value) }}><ToggleGroupItem value="member">Member</ToggleGroupItem><ToggleGroupItem value="admin">Admin</ToggleGroupItem></ToggleGroup></Field>
      <Button type="submit" disabled={pending || uncertain || forbidden || !email.trim()}>{pending ? 'Creating…' : 'Create invitation'}</Button>
    </FieldGroup></form>
  </section>
}
export function AcceptInvitationPage({ token, signedIn, onAccepted, onSignIn, uncertain, onUncertain, client = defaultClient }: { token: string; signedIn: boolean; onAccepted: () => void; onSignIn: () => void; uncertain: boolean; onUncertain: () => void; client?: Client }) {
  const [name, setName] = useState(''); const [password, setPassword] = useState(''); const [pending, setPending] = useState(false); const [done, setDone] = useState(false); const [requiresSignIn, setRequiresSignIn] = useState(false); const [error, setError] = useState('')
  const active = useRef<AbortController | null>(null)
  useEffect(() => () => active.current?.abort(), [])
  async function submit() {
    if (pending || uncertain || !token) return
    const controller = new AbortController(); active.current = controller; setPending(true); setError('')
    try { await client.accept(signedIn ? { token } : { token, name, password }, controller.signal); if (!controller.signal.aborted) { setPassword(''); setDone(true); onAccepted() } }
    catch (failure) { if (!controller.signal.aborted) { setPassword(''); if (failure instanceof InvitationError && failure.code === 'invitationAcceptanceInProgress' && !signedIn) setRequiresSignIn(true); const unknown = !(failure instanceof InvitationError) || ['offline', 'unavailable', 'invalid-response'].includes(failure.kind) || (failure.status ?? 0) >= 500; if (unknown) onUncertain(); setError(unknown ? 'Acceptance may have succeeded. Sign in and check your organizations before trying again.' : failure instanceof InvitationError && failure.code === 'invitationAcceptanceInProgress' ? 'Sign in with the invited email to continue this invitation.' : failure instanceof InvitationError && failure.code === 'invitationExpired' ? 'This invitation has expired.' : failure instanceof InvitationError && failure.code === 'invitationConsumed' ? 'This invitation has already been used.' : failure instanceof InvitationError && failure.code === 'invitationInvalid' ? 'This invitation is invalid.' : 'The invitation could not be accepted.') } }
    finally { if (!controller.signal.aborted) setPending(false) }
  }
  return <main className="flex min-w-0 flex-1 flex-col gap-4 overflow-auto p-6"><h1>Accept invitation</h1>{!token && !done && <Alert><AlertTitle>Invitation link missing</AlertTitle></Alert>}{error && <Alert variant="destructive"><AlertTitle>Invitation request</AlertTitle><AlertDescription>{error}</AlertDescription></Alert>}{done ? <><p role="status">Invitation accepted. Sign in to continue.</p><Button onClick={onSignIn} type="submit">Sign in</Button></> : <><form onSubmit={event => { event.preventDefault(); void submit() }}><FieldGroup>{!signedIn && <><Field><FieldLabel htmlFor="invite-name">Name</FieldLabel><Input id="invite-name" required autoComplete="name" value={name} onChange={event => setName(event.target.value)} /></Field><Field><FieldLabel htmlFor="invite-password">Password</FieldLabel><Input id="invite-password" type="password" required autoComplete="new-password" value={password} onChange={event => setPassword(event.target.value)} /></Field></>}<Button type="submit" disabled={!token || pending || uncertain || requiresSignIn}>Accept invitation</Button></FieldGroup></form>{!signedIn && <Button variant="outline" disabled={pending} onClick={onSignIn}>Sign in to an existing account</Button>}</>}</main>
}
