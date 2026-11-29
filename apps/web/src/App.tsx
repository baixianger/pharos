import { clearNativeOperations, reconcileNativeOperations } from '@/data/native-human-pending'
import { createContext, lazy, Suspense, useCallback, useContext, useEffect, useMemo, useRef, useState, type CSSProperties } from 'react'
import { createRootRoute, createRoute, createRouter, Link, Navigate, Outlet, RouterProvider, useLocation, useNavigate, useParams, useSearch } from '@tanstack/react-router'
import { QueryClient, QueryClientProvider, useQueries, useQuery } from '@tanstack/react-query'
import { Bot, ChevronRight, FileIcon, FolderKanban, Home, KanbanIcon, Menu, MessagesSquare, Monitor, Settings, Terminal } from 'lucide-react'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { ProductionAppSidebar } from '@/components/production-app-sidebar'
import { ProductionTeamSwitcher } from '@/components/production-team-switcher'
import { ProductionNavUser } from '@/components/production-nav-user'
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { Skeleton } from '@/components/ui/skeleton'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Dialog, DialogContent, DialogDescription, DialogTitle, DialogTrigger } from '@/components/ui/dialog'
import { Field, FieldGroup, FieldLabel } from '@/components/ui/field'
import { Separator } from '@/components/ui/separator'
import {
  SidebarProvider,
  Sidebar,
  SidebarContent,
  SidebarGroup,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarInset,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarMenuSub,
  SidebarMenuSubButton,
  SidebarMenuSubItem,
  SidebarTrigger,
} from '@/components/ui/sidebar'
import { Sheet, SheetContent, SheetTitle, SheetTrigger } from '@/components/ui/sheet'
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from '@/components/ui/tooltip'
import { Avatar, AvatarFallback } from '@/components/ui/avatar'
import { DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel, DropdownMenuSeparator, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { createPharosClient } from '@/data/client'
import { DEMO_FIXTURE_OPTIONS, type DemoFixtureId } from '@/demo/client'
import { createHostedClient, HostedError } from '@/data/hosted-collaboration'
import { createProjectRegistryClient, ProjectRegistryError, type TenantProject } from '@/data/project-registry'
import { ProjectRegistration, type ProjectRecovery } from '@/features/project-registration'
import { createIdentityClient, IdentityError, type Identity, type Tenant } from '@/data/identity'
import { WorkspaceView, type WorkspaceSection, type WorkspaceSelection } from '@/features/workspace'
import { Invitations, AcceptInvitationPage } from '@/features/invitations'
import { SuperAgentDesk } from '@/features/superagent-desk'
import { MachineDetails } from '@/features/machine-details'
import { SessionWorkspace } from '@/features/session-workspace'
import { createOwnerMachineReader, type OwnerConnection } from '@/data/machine-read'
import { HostedWorkspace, type ChannelDetailPanel, type HostedIntent } from '@/features/hosted-workspace'
import { HostedDirectory } from '@/features/hosted-directory'
import { OpenDirectorySession } from '@/features/open-directory-session'
import { OpenDirectoryMachine } from '@/features/open-directory-machine'
import { AgentStatusLabel } from '@/features/agent-status-label'
import { ChannelAgentDots } from '@/features/channel-agent-dots'
import { readWorkspaceNavMemory, rememberChannelNav, rememberMachineNav, rememberSessionNav } from '@/data/workspace-nav-memory'
import { createHostedDirectoryClient, type DirectoryNode, type DirectorySession } from '@/data/hosted-directory'
import { LoginForm } from '../registry-blocks/login-03/login-form'
import { SettingsDialog } from '../registry-blocks/sidebar-13/settings-dialog'

const sections = [
  { id: 'home', label: 'Home', icon: Home },
  { id: 'sessions', label: 'Sessions', icon: Terminal },
  { id: 'channels', label: 'Channels', icon: MessagesSquare },
  { id: 'machines', label: 'Machines', icon: Monitor },
] as const
const productionProjectItem = { id: 'home', label: 'Projects', icon: FolderKanban } as const
const productionChannelItem = { id: 'channels', label: 'Channels', icon: MessagesSquare } as const
const productionItems = [{ id: 'sessions', label: 'Sessions', icon: Terminal }, productionChannelItem, { id: 'superagent', label: 'SuperAgent', icon: Bot }, productionProjectItem, { id: 'machines', label: 'Machines', icon: Monitor }] as const
const settingsItem = { id: 'settings', label: 'Settings', icon: Settings } as const
const queryClient = new QueryClient()
export type AppProfile = 'development' | 'production'
export const BUILD_PROFILE: AppProfile = import.meta.env.VITE_PHAROS_PROFILE === 'production' ? 'production' : 'development'
const ProfileContext = createContext<AppProfile>('development')
type OwnerState = { scope: string; connection: OwnerConnection; sessionId?: string }
const OwnerContext = createContext<{ owner: OwnerState | null; setOwner: (owner: OwnerState | null) => void }>({ owner: null, setOwner: () => {} })
const ownerScope = (principal: string | undefined, tenant: string | undefined, revision: number) => JSON.stringify([principal, tenant, revision])
const HostedIntentContext = createContext<{ intent: HostedIntent | null; setIntent: (value: HostedIntent | null) => void }>({ intent: null, setIntent: () => {} })
const InvitationContext = createContext<{ token: string; clearToken: () => void; locked: string; setLocked: (value: string) => void; acceptUncertain: boolean; setAcceptUncertain: (value: boolean) => void }>({ token: '', clearToken: () => {}, locked: '', setLocked: () => {}, acceptUncertain: false, setAcceptUncertain: () => {} })
const OpenProductionSettings = createContext<(section?: 'account' | 'owner') => void>(() => {})

function Rail({ close }: { close?: () => void }) {
  const path = useLocation({ select: location => location.pathname })
  const profile = useContext(ProfileContext)
  const openSettings = useContext(OpenProductionSettings)
  function item({ id, label, icon: Icon }: typeof sections[number] | typeof settingsItem | typeof productionProjectItem | typeof productionChannelItem | typeof productionItems[number]) {
    return <SidebarMenuItem key={id}><Tooltip><TooltipTrigger render={<SidebarMenuButton render={<Link to="/$section" params={{ section: id }} search={{}} aria-label={label} aria-current={path === `/${id}` ? 'page' : undefined} onClick={close} />} isActive={path === `/${id}`} className="size-8 justify-center p-0" />}><Icon /></TooltipTrigger><TooltipContent side="right">{label}</TooltipContent></Tooltip></SidebarMenuItem>
  }
  const account = useContext(IdentityContext)!
  const ownerState = useContext(OwnerContext)
  const recovery = useContext(RecoveryContext)!
  const invitations = useContext(InvitationContext)
  const hosted = useContext(HostedIntentContext)
  const display = useDisplayMetadata()
  const matching = recovery.items.some(item => item.scope.principalId === account.identity?.principal.id && item.scope.tenantId === account.tenant?.tenantId)
  const switchLocked = account.pending || Boolean(invitations.locked) || Boolean(hosted.intent) || matching
  const activeOrg = display.data?.organizations.find(org => org.id === account.tenant?.orgId)
  const name = display.data?.name ?? ''
  return <nav aria-label="Workspaces" className="flex h-full flex-col items-center gap-2 p-2">
    {account.identity && <DropdownMenu><DropdownMenuTrigger asChild><Button variant="outline" size="icon" aria-label="Switch organization" title={activeOrg?.name ?? 'Select organization'} disabled={switchLocked}><span>{(activeOrg?.name ?? 'O').slice(0, 1).toUpperCase()}</span></Button></DropdownMenuTrigger><DropdownMenuContent side="right" align="start"><DropdownMenuGroup><DropdownMenuLabel>Organizations</DropdownMenuLabel>{account.identity.tenants.map(item => <DropdownMenuItem key={item.tenantId} disabled={switchLocked} onSelect={() => { if (item.tenantId !== account.tenant?.tenantId) ownerState.setOwner(null); void account.selectTenant(item.tenantId); close?.() }}>{display.data?.organizations.find(org => org.id === item.orgId)?.name ?? 'Organization details unavailable'}</DropdownMenuItem>)}</DropdownMenuGroup></DropdownMenuContent></DropdownMenu>}
    <SidebarMenu className="flex-1 justify-center">{profile === 'development' ? sections.map(item) : productionItems.map(item)}</SidebarMenu>
    <SidebarMenu>{profile === 'production' ? <SidebarMenuItem><Tooltip><TooltipTrigger asChild><SidebarMenuButton aria-label="Settings" className="size-8 justify-center p-0" onClick={() => { close?.(); openSettings() }}><Settings /></SidebarMenuButton></TooltipTrigger><TooltipContent side="right">Settings</TooltipContent></Tooltip></SidebarMenuItem> : item(settingsItem)}</SidebarMenu>
    {account.identity && <DropdownMenu><DropdownMenuTrigger asChild><Button variant="ghost" size="icon" aria-label="Account menu"><Avatar><AvatarFallback>{name ? name.slice(0, 1).toUpperCase() : '?'}</AvatarFallback></Avatar></Button></DropdownMenuTrigger><DropdownMenuContent side="right" align="end"><DropdownMenuGroup><DropdownMenuLabel>{name || 'Account'}</DropdownMenuLabel></DropdownMenuGroup><DropdownMenuSeparator /><DropdownMenuGroup><DropdownMenuItem onSelect={() => { void account.signOut(); close?.() }}>Sign out</DropdownMenuItem></DropdownMenuGroup></DropdownMenuContent></DropdownMenu>}
  </nav>
}
function Layout() {
  const [open, setOpen] = useState(false)
  const [settingsSection, setSettingsSection] = useState<'account' | 'owner' | null>(null)
  const path = useLocation({ select: location => location.pathname })
  const profile = useContext(ProfileContext)
  const nestedSidebar = profile === 'production' && ['/home', '/channels', '/sessions', '/superagent', '/machines'].includes(path)
  const authPage = profile === 'production' && ['/login', '/signup', '/invite', '/device'].includes(path)
  return <OpenProductionSettings.Provider value={(section = 'account') => setSettingsSection(section)}><SidebarProvider><div className="flex h-svh min-w-0 flex-1 overflow-hidden">{!nestedSidebar && !authPage && <div className="hidden border-r md:block"><Rail /></div>}<div className="flex min-w-0 flex-1 flex-col">{!authPage && <header className="flex shrink-0 items-center gap-2 border-b p-2 md:hidden"><Sheet open={open} onOpenChange={setOpen}><SheetTrigger asChild><Button variant="ghost" size="icon" aria-label="Open workspaces"><Menu /></Button></SheetTrigger><SheetContent side="left" className="w-24"><SheetTitle className="sr-only">Workspaces</SheetTitle><Rail close={() => setOpen(false)} /></SheetContent></Sheet></header>}<Outlet /></div></div>{settingsSection && <ProductionAccount initialSection={settingsSection} onClose={() => setSettingsSection(null)} />}</SidebarProvider></OpenProductionSettings.Provider>
}
function useWorkspaceSettings() {
  const [mode, setMode] = useState<'demo' | 'real'>('demo')
  const [demoFixture, setDemoFixtureState] = useState<DemoFixtureId>('populated')
  const [server, setServer] = useState('http://127.0.0.1:5173/owner')
  const [ownerRevision, setOwnerRevision] = useState(0)
  const [tenant, setTenant] = useState('')
  const [principal, setPrincipal] = useState('')
  const [bearerToken, setBearerToken] = useState('')
  const [applied, setApplied] = useState({ server: '', tenant: '', principal: '', bearerToken: '' })
  const scope = useMemo(() => ({ server: applied.server, tenant: applied.tenant, principal: applied.principal }), [applied])
  const client = useMemo(() => createPharosClient({ ...applied, bearerToken: applied.bearerToken || undefined }), [applied])
  let validServer = false
  try { const url = new URL(server); validServer = ['http:', 'https:'].includes(url.protocol) && !url.username && !url.password && !url.search && !url.hash } catch { /* Invalid draft */ }
  const useDemo = () => { queryClient.clear(); setOwnerRevision(value => value + 1); setMode('demo') }
  const setDemoFixture = (fixture: DemoFixtureId) => { setDemoFixtureState(fixture); queryClient.clear(); setOwnerRevision(value => value + 1); setMode('demo') }
  const apply = () => { if (!validServer || !tenant.trim() || !principal.trim()) return; queryClient.clear(); setApplied({ server, tenant, principal, bearerToken }); setOwnerRevision(value => value + 1); setMode('real') }
  const demoFixtureLabel = DEMO_FIXTURE_OPTIONS.find(option => option.id === demoFixture)?.label ?? 'Demo data'
  return { mode, demoFixture, demoFixtureLabel, setDemoFixture, useDemo, server, setServer, tenant, setTenant, principal, setPrincipal, bearerToken, setBearerToken, client, scope, ownerRevision, validServer, apply }
}
const identityClient = createIdentityClient()
const TENANT_SELECTION_KEY = 'pharos.active-tenant.v1'
function clearSavedTenant() { try { sessionStorage.removeItem(TENANT_SELECTION_KEY) } catch { /* Storage is optional. */ } }
function saveTenant(principal: string, tenantId: string) { try { sessionStorage.setItem(TENANT_SELECTION_KEY, JSON.stringify({ principal, tenantId })) } catch { /* Storage is optional. */ } }
function savedTenant(identity: Identity): string | null {
  try {
    const raw = sessionStorage.getItem(TENANT_SELECTION_KEY)
    if (!raw) return null
    const value: unknown = JSON.parse(raw)
    if (typeof value !== 'object' || value === null || Array.isArray(value)) { clearSavedTenant(); return null }
    const record = value as Record<string, unknown>
    if (Object.keys(record).length !== 2 || record.principal !== identity.principal.id || typeof record.tenantId !== 'string' || !identity.tenants.some(t => t.tenantId === record.tenantId)) { clearSavedTenant(); return null }
    return record.tenantId
  } catch { clearSavedTenant(); return null }
}

function useIdentityState(onVerified: (principalId: string) => void, onExplicitSignOut: () => void) {
  const [identity, setIdentity] = useState<Identity | null>(null)
  const [identityRevision, setIdentityRevision] = useState(0)
  const [initialSettled, setInitialSettled] = useState(false)
  const [tenant, setTenant] = useState<Tenant | null>(null)
  const [pending, setPending] = useState(true)
  const [error, setError] = useState('')
  const request = useRef<AbortController | null>(null)
  const generation = useRef(0)
  const begin = () => {
    request.current?.abort()
    const controller = new AbortController()
    request.current = controller
    const id = ++generation.current
    setPending(true); setError('')
    return { controller, id }
  }
  const clear = (forgetSelection = true) => { if (forgetSelection) clearSavedTenant(); setIdentityRevision(value => value + 1); void queryClient.cancelQueries(); queryClient.clear(); setIdentity(null); setTenant(null) }
  const message = (failure: unknown) => failure instanceof IdentityError ? failure.message : 'Identity service unavailable.'
  const authenticate = async (kind: 'login' | 'signup', values: { name: string; email: string; password: string }) => {
    const { controller, id } = begin(); clear(); clearSavedTenant()
    try {
      const next = kind === 'login' ? await identityClient.signIn({ email: values.email, password: values.password }, controller.signal) : await identityClient.signUp(values, controller.signal)
      if (generation.current !== id) return false
      onVerified(next.principal.id); setIdentity(next); return true
    } catch (failure) { if (generation.current === id) setError(message(failure)); return false }
    finally { if (generation.current === id) setPending(false) }
  }
  const refresh = async () => {
    const { controller, id } = begin()
    try {
      const next = await identityClient.refresh(controller.signal)
      const keepTenant = identity?.principal.id === next.principal.id && tenant && next.tenants.some(item => item.tenantId === tenant.tenantId) ? await identityClient.getTenant(tenant.tenantId, controller.signal) : null
      if (generation.current === id) {
        if (identity?.principal.id !== next.principal.id || (tenant && !keepTenant)) clear()
        onVerified(next.principal.id); setIdentity(next); setTenant(keepTenant)
      }
    } catch (failure) { if (generation.current === id) { clear(); if (!(failure instanceof IdentityError && failure.kind === 'unauthorized')) setError(message(failure)) } }
    finally { if (generation.current === id) setPending(false) }
  }
  const signOut = async () => {
    onExplicitSignOut()
    const { controller, id } = begin(); clear(false)
    try { await identityClient.signOut(controller.signal); if (generation.current === id) clearSavedTenant() }
    catch (failure) { if (generation.current === id) setError(message(failure)) }
    finally { if (generation.current === id) setPending(false) }
  }
  const selectTenant = async (tenantId: string) => {
    if (!identity?.tenants.some(item => item.tenantId === tenantId)) return
    const { controller, id } = begin(); if (tenant?.tenantId !== tenantId) { setIdentityRevision(value => value + 1); void queryClient.cancelQueries(); queryClient.clear(); setTenant(null) }
    try { const next = await identityClient.getTenant(tenantId, controller.signal); if (generation.current === id) { if (next.tenantId !== tenantId || !identity.tenants.some(item => item.tenantId === next.tenantId && item.orgId === next.orgId)) throw new IdentityError('invalid-response', 'Invalid organization response'); setTenant(next); saveTenant(identity.principal.id, next.tenantId) } }
    catch (failure) {
      if (generation.current === id) {
        if (failure instanceof IdentityError && failure.kind === 'unauthorized') {
          clear(); setError('')
        } else if (failure instanceof IdentityError && (failure.kind === 'forbidden' || failure.status === 404)) {
          clearSavedTenant(); clear()
          try {
            const next = await identityClient.refresh(controller.signal)
            if (generation.current === id) { onVerified(next.principal.id); setIdentity(next); setError(message(failure)) }
          } catch (refreshFailure) {
            if (generation.current === id) {
              if (refreshFailure instanceof IdentityError && refreshFailure.kind === 'unauthorized') setError('')
              else setError(message(refreshFailure))
            }
          }
        } else setError(message(failure))
      }
    } finally { if (generation.current === id) setPending(false) }
  }
  useEffect(() => {
    const controller = new AbortController(); request.current = controller
    const id = ++generation.current
    identityClient.refresh(controller.signal).then(async next => {
      if (generation.current !== id) return
      const selected = savedTenant(next)
      let restored: Tenant | null = null
      if (selected) {
        try {
          const verified = await identityClient.getTenant(selected, controller.signal)
          if (verified.tenantId !== selected || !next.tenants.some(item => item.tenantId === verified.tenantId && item.orgId === verified.orgId)) throw new IdentityError('invalid-response', 'Invalid organization response')
          restored = verified
        } catch (failure) {
          if (controller.signal.aborted || generation.current !== id) return
          if (failure instanceof IdentityError && (failure.kind === 'unauthorized' || failure.kind === 'forbidden' || failure.kind === 'invalid-response' || failure.status === 404)) clearSavedTenant()
          if (failure instanceof IdentityError && failure.kind === 'unauthorized') throw failure
          if (!(failure instanceof IdentityError && (failure.kind === 'forbidden' || failure.status === 404))) throw failure
        }
      }
      if (generation.current === id) { onVerified(next.principal.id); setIdentity(next); setTenant(restored) }
    }).catch(failure => { if (generation.current === id) { if (failure instanceof IdentityError && (failure.kind === 'unauthorized' || failure.kind === 'invalid-response')) clearSavedTenant(); if (!(failure instanceof IdentityError && failure.kind === 'unauthorized')) setError(message(failure)) } }).finally(() => { if (generation.current === id) { setPending(false); setInitialSettled(true) } })
    const sequence = generation
    return () => { ++sequence.current; controller.abort() }
    // Initial session check runs once; later identity changes use explicit actions.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])
  const invalidateTenant = () => { clearSavedTenant(); setIdentityRevision(value => value + 1); void queryClient.cancelQueries(); queryClient.clear(); setTenant(null) }
  return { identity, tenant, identityRevision, initialSettled, pending, error, authenticate, refresh, signOut, selectTenant, invalidateNow: clear, invalidateTenant }
}
const RecoveryContext = createContext<{ items: ProjectRecovery[]; update: (scope: { principalId: string; tenantId: string }, value: ProjectRecovery | null) => void } | null>(null)
const IdentityContext = createContext<ReturnType<typeof useIdentityState> | null>(null)
const registryClient = createProjectRegistryClient()
const hostedDirectoryClient = createHostedClient()
const hostedNodesClient = createHostedDirectoryClient()
type Projection = { enabled: boolean; available: boolean; loading: boolean; projects?: TenantProject[]; error?: string; contextKey: string; setEnabled: (value: boolean) => void; refresh: () => void }
const ProjectionContext = createContext<Projection | null>(null)
function ProjectionRoot({ children, contextKey }: { children: React.ReactNode; contextKey: string }) {
  const { identity, tenant, refresh: refreshIdentity } = useContext(IdentityContext)!
  const { mode } = useContext(SettingsContext)!
  const available = mode === 'real' && Boolean(identity && tenant)
  const [state, setState] = useState<{ key: string; enabled: boolean; loading: boolean; projects?: TenantProject[]; error?: string }>({ key: contextKey, enabled: false, loading: false })
  const request = useRef<AbortController | null>(null)
  if (state.key !== contextKey) setState({ key: contextKey, enabled: false, loading: false })
  const current = state.key === contextKey ? state : { key: contextKey, enabled: false, loading: false }
  const load = () => {
    if (!available || !tenant) return
    request.current?.abort(); const controller = new AbortController(); request.current = controller
    setState({ key: contextKey, enabled: true, loading: true })
    registryClient.listProjects(tenant.tenantId, controller.signal).then(projects => {
      if (!controller.signal.aborted) setState(previous => previous.key === contextKey && previous.enabled ? { key: contextKey, enabled: true, loading: false, projects } : previous)
    }, failure => {
      if (controller.signal.aborted) return
      setState(previous => previous.key === contextKey && previous.enabled ? { key: contextKey, enabled: true, loading: false, error: failure instanceof ProjectRegistryError ? failure.message : 'Project service unavailable.' } : previous)
      if (failure instanceof ProjectRegistryError && (failure.kind === 'unauthorized' || failure.kind === 'forbidden')) void refreshIdentity()
    })
  }
  const refresh = () => { if (current.enabled) load() }
  const setEnabled = (value: boolean) => {
    request.current?.abort()
    if (value && available) load()
    else setState({ key: contextKey, enabled: false, loading: false })
  }
  useEffect(() => () => { request.current?.abort() }, [contextKey])
  return <ProjectionContext.Provider value={{ ...current, available, contextKey, setEnabled, refresh }}>{children}</ProjectionContext.Provider>
}
function Account({ display, showProjects = true }: { showProjects?: boolean; display?: { name: string; email: string; organizations: { id: string; name: string; slug: string }[] } }) {
  const profile = useContext(ProfileContext)
  const ownerState = useContext(OwnerContext)
  const { identity, tenant, identityRevision, pending, error, refresh, signOut, selectTenant, invalidateNow } = useContext(IdentityContext)!
  const projection = useContext(ProjectionContext)!
  const invites = useContext(InvitationContext)
  const recovery = useContext(RecoveryContext)!
  const [lockedFor, setLockedFor] = useState<string | null>(null)
  const lockKey = JSON.stringify([identity?.principal.id, tenant?.tenantId])
  const matchingRecovery = recovery.items.find(item => item.scope.principalId === identity?.principal.id && item.scope.tenantId === tenant?.tenantId)
  const projectLocked = lockedFor === lockKey || Boolean(matchingRecovery)
  return <div className="flex flex-col gap-4"><h2>Account</h2>{pending && <p role="status">Checking identity…</p>}{error && <Alert variant="destructive"><AlertTitle>Identity request failed</AlertTitle><AlertDescription>{error}</AlertDescription></Alert>}
    {identity ? <><p className="break-all" title={identity.principal.id}>{display ? `Signed in: ${display.name} · ${display.email}` : profile === 'production' ? 'Account details unavailable' : `Signed in: ${identity.principal.id}`}</p>{tenant && showProjects && <Dialog onOpenChange={(open, details) => { if (!open && projectLocked) details.cancel() }}><DialogTrigger render={<Button variant="outline" />}>Projects</DialogTrigger><DialogContent showCloseButton={!projectLocked} className="max-h-[85vh] grid-cols-[minmax(0,1fr)] overflow-y-auto sm:max-w-2xl"><DialogTitle>Tenant projects</DialogTitle><DialogDescription>Manage project locations for the selected tenant.</DialogDescription><ProjectRegistration key={JSON.stringify([lockKey, identityRevision])} scope={{ principalId: identity.principal.id, tenantId: tenant.tenantId }} onAccessLost={() => { void refresh(); invalidateNow() }} onProjectsChanged={projection.refresh} recovery={matchingRecovery} onRecoveryChange={value => recovery.update({ principalId: identity.principal.id, tenantId: tenant.tenantId }, value)} onIntentChange={locked => setLockedFor(locked ? lockKey : null)} /></DialogContent></Dialog>}{identity.tenants.length ? <><h3>Accessible tenants</h3>{identity.tenants.map(item => <Button key={item.tenantId} className="w-full min-w-0 justify-start" title={`${item.tenantId} · ${item.orgId}`} variant={tenant?.tenantId === item.tenantId ? 'secondary' : 'outline'} disabled={pending || Boolean(invites.locked) || (profile === 'production' && projectLocked)} aria-pressed={tenant?.tenantId === item.tenantId} onClick={() => { if (item.tenantId !== tenant?.tenantId) ownerState.setOwner(null); void selectTenant(item.tenantId) }}><span className="truncate">{profile === 'production' ? display?.organizations.find(org => org.id === item.orgId)?.name ?? 'Organization details unavailable' : item.tenantId}</span></Button>)}</> : <p>No accessible tenants.</p>}<div className="flex flex-wrap gap-2"><Button variant="outline" disabled={pending} onClick={() => void refresh()}>Refresh identity</Button><Button variant="outline" disabled={pending} onClick={() => void signOut()}>Sign out</Button></div></> : <>{!pending && <p>{error ? 'Identity could not be verified.' : 'Not signed in.'}</p>}<div className="flex flex-wrap gap-2"><Button asChild variant="outline"><Link to="/$section" params={{ section: 'login' }}>Sign in</Link></Button>{profile === 'development' && <Button asChild variant="outline"><Link to="/$section" params={{ section: 'signup' }}>Sign up</Link></Button>}<Button variant="outline" disabled={pending} onClick={() => void refresh()}>Refresh identity</Button></div></>}
  </div>
}
function AuthPage({ kind, userCode }: { kind: 'login' | 'signup'; userCode?: string }) {
  const { authenticate, pending, error } = useContext(IdentityContext)!
  const invites = useContext(InvitationContext)
  const navigate = useNavigate()
  const profile = useContext(ProfileContext)
  const [name, setName] = useState('')
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  return <main className="flex min-w-0 flex-1 items-center justify-center overflow-auto bg-muted p-6 md:p-10"><LoginForm title={kind === 'login' ? 'Sign in' : 'Sign up'} description="Use your account to view accessible tenants."><form onSubmit={event => { event.preventDefault(); const input = { name, email, password }; setPassword(''); void authenticate(kind, input).then(ok => { if (ok) void navigate({ to: '/$section', params: { section: userCode ? 'device' : invites.token ? 'invite' : profile === 'production' ? 'home' : 'settings' }, search: userCode ? { user_code: userCode } : {} }) }) }}><FieldGroup>
    {kind === 'signup' && <Field><FieldLabel htmlFor="name">Name</FieldLabel><Input id="name" autoComplete="name" required value={name} onChange={event => setName(event.target.value)} /></Field>}
    <Field><FieldLabel htmlFor="email">Email</FieldLabel><Input id="email" type="email" autoComplete="email" required value={email} onChange={event => setEmail(event.target.value)} /></Field>
    <Field><FieldLabel htmlFor="password">Password</FieldLabel><Input id="password" type="password" autoComplete={kind === 'signup' ? 'new-password' : 'current-password'} required value={password} onChange={event => setPassword(event.target.value)} /></Field>
    {error && <Alert variant="destructive"><AlertDescription>{error}</AlertDescription></Alert>}
    <Button type="submit" disabled={pending}>{pending ? 'Please wait…' : kind === 'login' ? 'Sign in' : 'Create account'}</Button>{profile === 'development' && <Button variant="link" render={<Link to="/$section" params={{ section: kind === 'login' ? 'signup' : 'login' }} search={userCode ? { user_code: userCode } : {}} />}>{kind === 'login' ? 'Sign up' : 'Sign in'}</Button>}
  </FieldGroup></form></LoginForm></main>
}
type DeviceClaim = { user_code: string; status: string; client_id?: string; scope?: string | null }
function deviceError(status: number, code: unknown) {
  if (code === 'expired_token') return 'This code has expired. Start again in the CLI.'
  if (code === 'access_denied') return 'This request cannot be approved by this account.'
  if (code === 'INVALID_ORIGIN' || code === 'MISSING_OR_NULL_ORIGIN') return 'The request origin was rejected.'
  if (status === 401 || code === 'unauthorized') return 'Sign in to continue.'
  if (code === 'invalid_request') return 'This code is invalid or has already been processed.'
  return 'The device request could not be verified.'
}
async function deviceResponse(response: Response) {
  const data: unknown = await response.json().catch(() => null)
  const object = typeof data === 'object' && data !== null && !Array.isArray(data) ? data as Record<string, unknown> : {}
  if (!response.ok) throw new Error(deviceError(response.status, object.error ?? object.code))
  return object
}
function DevicePage({ userCode }: { userCode?: string }) {
  const navigate = useNavigate()
  const [enteredCode, setEnteredCode] = useState('')
  const { identity, initialSettled, pending: identityPending } = useContext(IdentityContext)!
  const [claim, setClaim] = useState<DeviceClaim | null>(null)
  const [loading, setLoading] = useState(true)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState('')
  const [decision, setDecision] = useState<'approved' | 'denied' | null>(null)
  const operation = useRef<AbortController | null>(null)
  useEffect(() => {
    if (!identity || !userCode) return
    const controller = new AbortController(); operation.current = controller
    fetch(`/auth/device?user_code=${encodeURIComponent(userCode)}`, { credentials: 'include', cache: 'no-store', redirect: 'error', signal: controller.signal }).then(deviceResponse).then(data => {
      if (controller.signal.aborted) return
      if (data.user_code !== userCode || typeof data.status !== 'string') throw new Error('The device response was invalid.')
      setClaim(data as DeviceClaim)
    }).catch(failure => { if (!controller.signal.aborted) setError(failure instanceof Error ? failure.message : 'The device request could not be verified.') }).finally(() => { if (!controller.signal.aborted) setLoading(false) })
    return () => { controller.abort(); operation.current?.abort() }
  }, [identity, userCode])
  const ready = Boolean(identity && !identityPending && claim?.status === 'pending' && claim.client_id === 'pharos-cli' && Object.hasOwn(claim, 'scope') && (claim.scope === null || typeof claim.scope === 'string'))
  async function decide(action: 'approve' | 'deny') {
    if (!ready || !userCode || pending) return
    const controller = new AbortController(); operation.current = controller; setPending(true); setError('')
    try {
      const data = await deviceResponse(await fetch(`/auth/device/${action}`, { method: 'POST', credentials: 'include', cache: 'no-store', redirect: 'error', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ userCode }), signal: controller.signal }))
      if (data.success !== true) throw new Error('The device response was invalid.')
      if (!controller.signal.aborted) setDecision(action === 'approve' ? 'approved' : 'denied')
    } catch (failure) { if (!controller.signal.aborted) { setClaim(null); setError(failure instanceof Error ? failure.message : 'The device request could not be completed.') } }
    finally { if (!controller.signal.aborted) setPending(false) }
  }
  return <main className="flex min-w-0 flex-1 items-center justify-center overflow-auto p-6"><Card className="w-full max-w-md"><CardHeader><CardTitle>Pharos CLI sign in</CardTitle><CardDescription>Check that this code matches the CLI you started.</CardDescription></CardHeader><CardContent><div className="flex flex-col gap-4">
    {!userCode ? <form onSubmit={event => { event.preventDefault(); const code = enteredCode.trim().toUpperCase(); if (/^[A-Z0-9-]{1,32}$/.test(code)) void navigate({ to: '/$section', params: { section: 'device' }, search: { user_code: code } }) }}><FieldGroup><Field><FieldLabel htmlFor="device-code">Code from your CLI</FieldLabel><Input id="device-code" autoComplete="off" required maxLength={32} pattern="[A-Za-z0-9-]+" value={enteredCode} onChange={event => setEnteredCode(event.target.value)} /></Field><Button type="submit">Continue</Button></FieldGroup></form> : <p>Code: <strong>{userCode}</strong></p>}
    {!initialSettled ? <p role="status">Checking identity…</p> : !identity && userCode ? <Button render={<Link to="/$section" params={{ section: 'login' }} search={{ user_code: userCode }} />}>Sign in</Button> : null}
    {identity && <p className="break-all">Sign Pharos CLI in as {identity.principal.id}</p>}
    {identity && userCode && loading && !error && <p role="status">Checking request…</p>}
    {error && <Alert variant="destructive"><AlertTitle>Device request</AlertTitle><AlertDescription>{error}</AlertDescription></Alert>}
    {claim && !ready && !decision && <Alert><AlertTitle>Cannot approve this request</AlertTitle><AlertDescription>{claim.status === 'approved' || claim.status === 'denied' ? `This request is already ${claim.status}.` : 'The requesting client or permissions could not be verified for this account.'}</AlertDescription></Alert>}
    {ready && !decision && <><p>Client: {claim!.client_id}</p><p>Permissions: {claim!.scope || 'Full user session'}</p><p>Approval grants the CLI your full user session. It does not connect or enroll a machine.</p><div className="flex gap-2"><Button disabled={pending} onClick={() => void decide('approve')}>Approve</Button><Button variant="outline" disabled={pending} onClick={() => void decide('deny')}>Deny</Button></div></>}
    {decision && <p role="status">{decision === 'approved' ? 'Approved' : 'Denied'}.</p>}
  </div></CardContent></Card></main>
}
const SettingsContext = createContext<ReturnType<typeof useWorkspaceSettings> | null>(null)
function useDisplayMetadata() {
  const { identity, identityRevision, invalidateNow } = useContext(IdentityContext)!
  const orgIds = identity?.tenants.map(item => item.orgId) ?? []
  const query = useQuery({ queryKey: ['identity-display', identity?.principal.id, identityRevision, orgIds], enabled: Boolean(identity), retry: false,
    queryFn: ({ signal }) => identityClient.getDisplayMetadata(identity!.principal.id, orgIds, signal) })
  const handled = useRef<unknown>(null)
  useEffect(() => {
    if (query.error instanceof IdentityError && query.error.kind === 'unauthorized' && handled.current !== query.error) {
      handled.current = query.error; invalidateNow()
    }
  }, [query.error, invalidateNow])
  return query
}
function OwnerConnectionSettings() {
  const { identity, tenant, identityRevision } = useContext(IdentityContext)!
  const { owner, setOwner } = useContext(OwnerContext)
  const [endpoint, setEndpoint] = useState(''); const [hostId, setHostId] = useState(''); const [token, setToken] = useState(''); const [error, setError] = useState('')
  const scope = ownerScope(identity?.principal.id, tenant?.tenantId, identityRevision)
  const configured = owner?.scope === scope ? owner.connection : null
  function configure() {
    if (!identity || !tenant) return
    const connection: OwnerConnection = { source: 'node-owner', endpoint, hostId, bearerToken: token, principalId: identity.principal.id, authorizationRevision: crypto.randomUUID() }
    try { createOwnerMachineReader(connection); setOwner({ scope, connection }); setToken(''); setError('') }
    catch { setToken(''); setError('Enter a valid node endpoint, machine ID and access token.') }
  }
  return <section className="flex flex-col gap-4"><h2>Node connection</h2><p>The access token stays in this browser session.</p>{configured && <><p>Configured machine: {configured.hostId}</p><Button variant="outline" onClick={() => setOwner(null)}>Remove connection</Button></>}{error && <Alert variant="destructive"><AlertTitle>Connection settings</AlertTitle><AlertDescription>{error}</AlertDescription></Alert>}<form onSubmit={event => { event.preventDefault(); configure() }}><FieldGroup><Field><FieldLabel htmlFor="owner-endpoint">Node endpoint</FieldLabel><Input id="owner-endpoint" type="url" required value={endpoint} onChange={event => setEndpoint(event.target.value)} /></Field><Field><FieldLabel htmlFor="owner-machine">Node machine ID</FieldLabel><Input id="owner-machine" required value={hostId} onChange={event => setHostId(event.target.value)} /></Field><Field><FieldLabel htmlFor="owner-access-token">Node access token</FieldLabel><Input id="owner-access-token" type="password" autoComplete="off" required value={token} onChange={event => setToken(event.target.value)} /></Field><Button type="submit" disabled={!identity || !tenant}>Save node connection</Button></FieldGroup></form></section>
}
function OwnerMachineView({ owner, onSelectSession }: { owner: OwnerState; onSelectSession: (machineId: string, sessionId: string) => void }) {
  const reader = useMemo(() => createOwnerMachineReader(owner.connection), [owner.connection])
  return <MachineDetails reader={reader} displayName={owner.connection.hostId} onSelectSession={onSelectSession} />
}
function ProductionAccount({ onClose, initialSection }: { onClose?: () => void; initialSection?: 'account' | 'owner' }) {
  const display = useDisplayMetadata()
  const navigate = useNavigate()
  const { identity, tenant, identityRevision, invalidateNow, invalidateTenant } = useContext(IdentityContext)!
  const recovery = useContext(RecoveryContext)!
  const [locked, setLocked] = useState(false)
  const matching = recovery.items.find(item => item.scope.principalId === identity?.principal.id && item.scope.tenantId === tenant?.tenantId)
  const projects = identity && tenant ? <ProjectRegistration key={JSON.stringify([identity.principal.id, tenant.tenantId, identityRevision])} scope={{ principalId: identity.principal.id, tenantId: tenant.tenantId }} recovery={matching} onIntentChange={setLocked} onRecoveryChange={value => recovery.update({ principalId: identity.principal.id, tenantId: tenant.tenantId }, value)} onAccessLost={kind => { if (kind === 'unauthorized') invalidateNow(); else invalidateTenant() }} onProjectsChanged={() => { void queryClient.invalidateQueries({ queryKey: ['tenant-projects'] }) }} /> : <p>Select an organization in Account.</p>
  return <SettingsDialog initialSection={initialSection} owner={<OwnerConnectionSettings />} locked={locked || Boolean(matching)} onClose={onClose ?? (() => void navigate({ to: '/$section', params: { section: 'home' }, search: {} }))} account={<><Account showProjects={false} display={display.error ? undefined : display.data} />{display.error && <Alert><AlertTitle>Account details unavailable</AlertTitle></Alert>}</>} projects={projects} />
}
function ProductionWorkspace({ section = 'home', selection }: { section?: 'home' | 'channels' | 'sessions' | 'superagent' | 'machines'; selection?: { channelId?: string; threadId?: string; panel?: ChannelDetailPanel } }) {
  const { identity, tenant, identityRevision, pending, error, selectTenant, signOut, invalidateNow, invalidateTenant, refresh: refreshIdentityForInvitation } = useContext(IdentityContext)!
  const recovery = useContext(RecoveryContext)!
  const navigate = useNavigate()
  const invites = useContext(InvitationContext)
  const hosted = useContext(HostedIntentContext)
  const ownerState = useContext(OwnerContext)
  const scopedOwner = ownerState.owner?.scope === ownerScope(identity?.principal.id, tenant?.tenantId, identityRevision) ? ownerState.owner : null
  const [open, setOpen] = useState(false)
  const [deskDesktopNav,setDeskDesktopNav]=useState<HTMLDivElement|null>(null)
  const [deskMobileNav,setDeskMobileNav]=useState<HTMLDivElement|null>(null)
  const openSettings = useContext(OpenProductionSettings)
  const [directorySelection, setDirectorySelection] = useState<{scope:string; node?:DirectoryNode; session?:DirectorySession} | null>(null)
  const directoryScope = ownerScope(identity?.principal.id, tenant?.tenantId, identityRevision)
  const selectedDirectory = directorySelection?.scope === directoryScope ? directorySelection : null
  const [, setIntentLockedFor] = useState<string | null>(null)
  const [autoBlocked, setAutoBlocked] = useState(false)
  const [accessError, setAccessError] = useState('')
  const attempted = useRef('')
  const restoredSections = useRef(new Set<string>())
  const single = identity?.tenants.length === 1 ? identity.tenants[0].tenantId : undefined
  const autoKey = JSON.stringify([identity?.principal.id, single, identityRevision])
  useEffect(() => {
    if (single && !tenant && !pending && !autoBlocked && attempted.current !== autoKey) { attempted.current = autoKey; void selectTenant(single) }
    // A scope is automatically selected only once per verified identity revision.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [autoKey, single, tenant, pending, autoBlocked])
  const projects = useQuery({ queryKey: ['tenant-projects', identity?.principal.id, tenant?.tenantId, identityRevision], enabled: Boolean(identity && tenant), retry: false,
    queryFn: ({ signal }) => registryClient.listProjects(tenant!.tenantId, signal) })
  const channelDirectory = useQuery({ queryKey: ['hosted-navigation', identity?.principal.id, tenant?.tenantId, identityRevision], enabled: (section === 'channels' || section === 'superagent') && Boolean(identity && tenant), retry: false, staleTime: 5000, refetchOnWindowFocus: false, queryFn: ({ signal }) => hostedDirectoryClient.channels(tenant!.tenantId, signal) })
  const selectedChannelId = section === 'channels' ? selection?.channelId : undefined
  const selectedChannelThreads = useQuery({
    queryKey: ['channel-nav-threads', identity?.principal.id, tenant?.tenantId, identityRevision, selectedChannelId],
    enabled: section === 'channels' && Boolean(identity && tenant && selectedChannelId),
    retry: false,
    staleTime: 5000,
    refetchOnWindowFocus: false,
    queryFn: ({ signal }) => hostedDirectoryClient.threads(tenant!.tenantId, selectedChannelId!, signal),
  })
  const deskChannels = section === 'superagent' && channelDirectory.isSuccess && !channelDirectory.error ? channelDirectory.data : []
  const deskThreads = useQueries({ queries: deskChannels.map(channel => ({ queryKey: ['desk-threads', identity?.principal.id, tenant?.tenantId, identityRevision, channel.id], retry: false, queryFn: ({ signal }: { signal: AbortSignal }) => hostedDirectoryClient.threads(tenant!.tenantId, channel.id, signal) })) })
  const deskChannelOptions = deskChannels.map((channel, index) => ({ id: channel.id, name: channel.name, threads: deskThreads[index]?.isSuccess && !deskThreads[index].error ? deskThreads[index].data?.map(thread => ({ id: thread.id, title: thread.title })) : undefined }))
  const invalidateRef = useRef(invalidateNow)
  useEffect(() => { invalidateRef.current = invalidateNow }, [invalidateNow])
  const onDeskUnauthorized = useCallback(() => invalidateRef.current(), [])
  const deskUnauthorized = section === 'superagent' && [channelDirectory.error, ...deskThreads.map(result => result.error)].some(error => error instanceof HostedError && error.status === 401)
  useEffect(() => { if (deskUnauthorized) onDeskUnauthorized() }, [deskUnauthorized, onDeskUnauthorized])
  const hostedScope = identity && tenant ? JSON.stringify(['hosted', identity.principal.id, tenant.tenantId]) : ''
  const navMemoryScope = identity && tenant ? `${identity.principal.id}:${tenant.tenantId}` : ''
  const rawSearch = useSearch({ from: '/$section' })
  const goChannels = useCallback((next: { channelId?: string; threadId?: string; panel?: ChannelDetailPanel }) => {
    if (!identity || !tenant) return
    rememberChannelNav(navMemoryScope, { channelId: next.channelId, threadId: next.threadId, panel: next.panel })
    void navigate({
      to: '/$section',
      params: { section: 'channels' },
      search: {
        ...(next.channelId ? { channelId: next.channelId } : {}),
        ...(next.threadId ? { threadId: next.threadId } : {}),
        ...(next.panel && !next.threadId ? { panel: next.panel } : {}),
      },
      state: previous => ({ ...previous, pharosHostedScope: hostedScope }),
    })
    setOpen(false)
  }, [hostedScope, identity, navMemoryScope, navigate, tenant])
  useEffect(() => { restoredSections.current = new Set() }, [identity?.principal.id, tenant?.tenantId])
  useEffect(() => {
    if (!identity || !tenant || restoredSections.current.has(section)) return
    const memory = readWorkspaceNavMemory(navMemoryScope)
    if (section === 'channels') {
      if (selection?.channelId) {
        restoredSections.current.add('channels')
        return
      }
      // URL carried a channel/thread without matching account scope — do not
      // promote those IDs (or last-opened memory) into a trusted selection.
      if (rawSearch.channelId || rawSearch.threadId) {
        restoredSections.current.add('channels')
        return
      }
      if (!memory.channels?.channelId) {
        restoredSections.current.add('channels')
        return
      }
      restoredSections.current.add('channels')
      goChannels({
        channelId: memory.channels.channelId,
        threadId: memory.channels.threadId,
        panel: memory.channels.panel,
      })
      return
    }
    if (section === 'sessions') {
      if (!memory.sessions?.sessionId) {
        restoredSections.current.add('sessions')
        return
      }
      if (selectedDirectory || scopedOwner?.sessionId) {
        restoredSections.current.add('sessions')
        return
      }
      if (!scopedOwner) return
      restoredSections.current.add('sessions')
      if (memory.sessions.machineId === scopedOwner.connection.hostId) {
        ownerState.setOwner({ ...scopedOwner, sessionId: memory.sessions.sessionId })
      }
      return
    }
    if (section === 'machines') {
      if (!memory.machines?.nodeId || selectedDirectory) {
        restoredSections.current.add('machines')
        return
      }
      restoredSections.current.add('machines')
      let cancelled = false
      void hostedNodesClient.nodes(tenant.tenantId, new AbortController().signal).then(nodes => {
        if (cancelled) return
        const node = nodes.find((item: DirectoryNode) => item.nodeId === memory.machines?.nodeId)
        if (node) setDirectorySelection({ scope: directoryScope, node })
      }, () => { /* Restore is best-effort. */ })
      return () => { cancelled = true }
    }
  }, [directoryScope, goChannels, identity, navMemoryScope, ownerState, rawSearch.channelId, rawSearch.threadId, scopedOwner, section, selectedDirectory, selection?.channelId, tenant])
  const matchingRecovery = recovery.items.find(item => item.scope.principalId === identity?.principal.id && item.scope.tenantId === tenant?.tenantId)
  const lockKey = JSON.stringify([identity?.principal.id, tenant?.tenantId])
  const channelPanel = selection?.panel === 'files' || selection?.panel === 'kanban' || selection?.panel === 'superagent'
    ? selection.panel
    : undefined
  const primaryItems = [
    { id: 'sessions' as const, label: 'Sessions', icon: Terminal },
    { id: 'channels' as const, label: 'Channels', icon: MessagesSquare },
    { id: 'machines' as const, label: 'Machines', icon: Monitor },
  ]
  const insetTitle = section === 'channels' ? 'Channels' : section === 'sessions' ? 'Sessions' : section === 'machines' ? 'Machines' : section === 'superagent' ? 'Super Agent' : 'Projects'
  const display = useDisplayMetadata()
  const homeOpen = section === 'home' || section === 'superagent'
  const switchLocked = pending || Boolean(invites?.locked) || Boolean(hosted.intent) || Boolean(matchingRecovery)
  const organizations = (identity?.tenants ?? []).map(item => ({
    tenantId: item.tenantId,
    name: display.data?.organizations.find(org => org.id === item.orgId)?.name ?? 'Organization details unavailable',
  }))
  const goSection = (id: 'home' | 'sessions' | 'channels' | 'superagent' | 'machines') => {
    void navigate({ to: '/$section', params: { section: id }, search: {} })
    setOpen(false)
  }
  const shellHeader = (
    <div className="flex items-center gap-1">
      <div className="min-w-0 flex-1">
        <ProductionTeamSwitcher
          organizations={organizations}
          activeTenantId={tenant?.tenantId}
          disabled={switchLocked || !identity}
          onSelect={tenantId => {
            if (tenantId !== tenant?.tenantId) ownerState.setOwner(null)
            void selectTenant(tenantId)
          }}
          onOpenSettings={() => { openSettings('account'); setOpen(false) }}
        />
      </div>
      {identity ? (
        <ProductionNavUser
          name={display.data?.name ?? ''}
          email={display.data?.email}
          onSignOut={() => { void signOut() }}
        />
      ) : null}
    </div>
  )
  const resources = (
    <>
      <SidebarGroup className="p-2 pt-1">
        <SidebarGroupContent>
          <SidebarMenu>
            <Collapsible defaultOpen className="group/collapsible">
              <SidebarMenuItem>
                <CollapsibleTrigger render={<SidebarMenuButton size="sm" isActive={homeOpen} />}>
                  <Home />
                  <span>Home</span>
                  <ChevronRight className="ml-auto transition-transform group-data-[panel-open]/collapsible:rotate-90" />
                </CollapsibleTrigger>
                <CollapsibleContent>
                  <SidebarMenuSub>
                    <SidebarMenuSubItem>
                      <SidebarMenuButton size="sm" isActive={section === 'superagent'} onClick={() => goSection('superagent')}>
                        <Bot />
                        <span>SuperAgent</span>
                      </SidebarMenuButton>
                    </SidebarMenuSubItem>
                    <SidebarMenuSubItem>
                      <SidebarMenuButton size="sm" isActive={section === 'home'} onClick={() => goSection('home')}>
                        <FolderKanban />
                        <span>Projects</span>
                      </SidebarMenuButton>
                    </SidebarMenuSubItem>
                  </SidebarMenuSub>
                </CollapsibleContent>
              </SidebarMenuItem>
            </Collapsible>
            {primaryItems.map(item => (
              <SidebarMenuItem key={item.id}>
                <SidebarMenuButton
                  size="sm"
                  isActive={section === item.id}
                  tooltip={item.label}
                  onClick={() => goSection(item.id)}
                >
                  <item.icon />
                  <span>{item.label}</span>
                </SidebarMenuButton>
              </SidebarMenuItem>
            ))}
          </SidebarMenu>
        </SidebarGroupContent>
      </SidebarGroup>
        {section === 'home' && (
          <SidebarGroup>
            <SidebarGroupLabel>Projects</SidebarGroupLabel>
            <SidebarGroupContent className="flex flex-col gap-1 px-2">
              {projects.isLoading && <Skeleton className="h-7 w-full" />}
              {projects.error && <p className="px-2 text-xs text-destructive">Projects unavailable</p>}
              {!projects.error && !projects.isFetching && projects.data?.map(project => (
                <p key={project.projectId} className="truncate px-2 text-xs" title={project.name}>{project.name}</p>
              ))}
            </SidebarGroupContent>
          </SidebarGroup>
        )}
        {section === 'channels' && (
          <SidebarGroup>
            <SidebarGroupLabel>Channels</SidebarGroupLabel>
            <SidebarGroupContent>
              {channelDirectory.isFetching && <div className="px-2"><Skeleton className="h-7 w-full" /></div>}
              {channelDirectory.error && <p className="px-2 text-xs text-destructive">Channels unavailable</p>}
              <SidebarMenu>
                {!channelDirectory.error && channelDirectory.data?.map(channel => {
                  const active = selection?.channelId === channel.id
                  return (
                    <SidebarMenuItem key={channel.id}>
                      <SidebarMenuButton
                        size="sm"
                        isActive={active}
                        disabled={channelDirectory.isFetching || Boolean(hosted.intent)}
                        tooltip={channel.name}
                        onClick={() => goChannels({ channelId: channel.id })}
                      >
                        <span className="min-w-0 flex-1 truncate">{channel.name}</span>
                        {identity && tenant ? <ChannelAgentDots tenant={tenant.tenantId} channelId={channel.id} principal={identity.principal.id} revision={identityRevision} /> : null}
                      </SidebarMenuButton>
                      {active && (
                        <SidebarMenuSub>
                          <SidebarMenuSubItem>
                            <SidebarMenuSubButton render={<button type="button" />} size="sm" isActive={!selection?.threadId && !channelPanel} onClick={() => goChannels({ channelId: channel.id })}>
                              <MessagesSquare />
                              <span>Chat</span>
                            </SidebarMenuSubButton>
                          </SidebarMenuSubItem>
                          <SidebarMenuSubItem>
                            <SidebarMenuSubButton render={<button type="button" />} size="sm" isActive={!selection?.threadId && channelPanel === 'superagent'} onClick={() => goChannels({ channelId: channel.id, panel: 'superagent' })}>
                              <Bot />
                              <span>Super Agent</span>
                            </SidebarMenuSubButton>
                          </SidebarMenuSubItem>
                          <SidebarMenuSubItem>
                            <SidebarGroupLabel className="h-6 px-2">Threads</SidebarGroupLabel>
                          </SidebarMenuSubItem>
                          {selectedChannelThreads.isFetching && <SidebarMenuSubItem><Skeleton className="mx-2 h-6 w-full" /></SidebarMenuSubItem>}
                          {selectedChannelThreads.error && <SidebarMenuSubItem><p className="px-2 text-xs text-destructive">Threads unavailable</p></SidebarMenuSubItem>}
                          {!selectedChannelThreads.error && selectedChannelThreads.data?.map(thread => (
                            <SidebarMenuSubItem key={thread.id}>
                              <SidebarMenuSubButton render={<button type="button" />} size="sm" isActive={selection?.threadId === thread.id} onClick={() => goChannels({ channelId: channel.id, threadId: thread.id })}>
                                <span>{thread.title}</span>
                              </SidebarMenuSubButton>
                            </SidebarMenuSubItem>
                          ))}
                          <SidebarMenuSubItem>
                            <SidebarMenuSubButton render={<button type="button" />} size="sm" isActive={!selection?.threadId && channelPanel === 'kanban'} onClick={() => goChannels({ channelId: channel.id, panel: 'kanban' })}>
                              <KanbanIcon />
                              <span>Human Kanban</span>
                            </SidebarMenuSubButton>
                          </SidebarMenuSubItem>
                          <SidebarMenuSubItem>
                            <SidebarMenuSubButton render={<button type="button" />} size="sm" isActive={!selection?.threadId && channelPanel === 'files'} onClick={() => goChannels({ channelId: channel.id, panel: 'files' })}>
                              <FileIcon />
                              <span>Files</span>
                            </SidebarMenuSubButton>
                          </SidebarMenuSubItem>
                        </SidebarMenuSub>
                      )}
                    </SidebarMenuItem>
                  )
                })}
              </SidebarMenu>
            </SidebarGroupContent>
          </SidebarGroup>
        )}
        {(section === 'sessions' || section === 'machines') && identity && tenant && (
          <SidebarGroup className="min-h-0 flex-1">
            <SidebarGroupLabel>{section === 'sessions' ? 'Sessions' : 'Machines'}</SidebarGroupLabel>
            <SidebarGroupContent className="min-h-0 overflow-auto">
              <HostedDirectory
                key={JSON.stringify([directoryScope, section])}
                tenant={tenant.tenantId}
                principal={identity.principal.id}
                revision={identityRevision}
                projects={!projects.error ? projects.data ?? [] : []}
                mode={section}
                dense
                owner={scopedOwner?.connection}
                ownerScope={scopedOwner?.scope}
                onSelectLocal={sessionId => { if (scopedOwner) { rememberSessionNav(navMemoryScope, { machineId: scopedOwner.connection.hostId, sessionId }); setDirectorySelection(null); ownerState.setOwner({ ...scopedOwner, sessionId }); setOpen(false) } }}
                onSelectNode={node => { rememberMachineNav(navMemoryScope, { nodeId: node.nodeId }); setDirectorySelection({ scope: directoryScope, node }); setOpen(false) }}
                onSelectSession={session => { rememberSessionNav(navMemoryScope, { machineId: session.nodeId, sessionId: session.sessionRef }); setDirectorySelection({ scope: directoryScope, session }); setOpen(false) }}
              />
            </SidebarGroupContent>
          </SidebarGroup>
        )}
        {section === 'superagent' && (
          <SidebarGroup>
            <SidebarGroupLabel>Super Agent</SidebarGroupLabel>
            <SidebarGroupContent className="px-2">
              <p className="text-muted-foreground text-xs">Cross-channel overview.</p>
              <div ref={setDeskDesktopNav} className="mt-1" />
            </SidebarGroupContent>
          </SidebarGroup>
        )}
    </>
  )
  const mainBody = section === 'superagent' && identity && tenant ? (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-2 overflow-auto p-3">
      <SuperAgentDesk navigationTarget={open ? deskMobileNav : deskDesktopNav} tenant={tenant.tenantId} account={identity.principal.id} principal={identity.principal.id} authRevision={identityRevision} channels={deskChannelOptions} onOpenThread={(channelId, threadId) => goChannels({ channelId, threadId })} onUnauthorized={onDeskUnauthorized} />
      {open ? <div ref={setDeskMobileNav} className="hidden" /> : null}
    </div>
  ) : section === 'sessions' || section === 'machines' ? (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-2 overflow-auto p-3 text-sm">
      <h2 className="text-sm font-medium">{section === 'sessions' ? 'Sessions' : 'Machines'}</h2>
      {selectedDirectory ? (
        <>
          <h2 className="text-sm font-medium">{selectedDirectory.node?.displayName ?? selectedDirectory.session?.name}</h2>
          <p className="text-muted-foreground text-xs">{selectedDirectory.node?.presence ?? selectedDirectory.session?.presence}</p>
          {selectedDirectory.session && tenant ? <AgentStatusLabel mode="hosted" tenant={tenant.tenantId} nodeId={selectedDirectory.session.nodeId} sessionId={selectedDirectory.session.sessionRef} /> : null}
          {selectedDirectory.node && scopedOwner && identity && tenant && selectedDirectory.node.ownerPrincipalId === identity.principal.id ? (
            <OpenDirectoryMachine
              key={JSON.stringify([directoryScope, scopedOwner.connection.authorizationRevision, selectedDirectory.node.nodeId, selectedDirectory.node.ownerPrincipalId])}
              connection={scopedOwner.connection}
              principal={identity.principal.id}
              tenant={tenant.tenantId}
              node={selectedDirectory.node}
              onSelectSession={(machineId, sessionId) => {
                if (machineId !== scopedOwner.connection.hostId) return
                rememberSessionNav(navMemoryScope, { machineId, sessionId })
                ownerState.setOwner({ ...scopedOwner, sessionId })
                setDirectorySelection(null)
                void navigate({ to: '/$section', params: { section: 'sessions' }, search: {} })
              }}
            />
          ) : selectedDirectory.node && identity && selectedDirectory.node.ownerPrincipalId !== identity.principal.id ? (
            <p className="text-muted-foreground text-xs">Machine details unavailable.</p>
          ) : selectedDirectory.session && scopedOwner ? (
            <OpenDirectorySession
              key={JSON.stringify([directoryScope, scopedOwner.connection.authorizationRevision, selectedDirectory.session.nodeId, selectedDirectory.session.sessionRef])}
              connection={scopedOwner.connection}
              tenant={tenant!.tenantId}
              session={selectedDirectory.session}
              onOpen={(machineId, sessionId) => {
                if (machineId !== scopedOwner.connection.hostId) return
                rememberSessionNav(navMemoryScope, { machineId, sessionId })
                ownerState.setOwner({ ...scopedOwner, sessionId })
                setDirectorySelection(null)
              }}
            />
          ) : (
            <Button size="sm" variant="outline" className="self-start" onClick={() => openSettings('owner')}>Connect machine</Button>
          )}
        </>
      ) : scopedOwner ? (
        section === 'sessions' ? (
          scopedOwner.sessionId ? (
            <SessionWorkspace connection={scopedOwner.connection} selection={{ machineId: scopedOwner.connection.hostId, sessionId: scopedOwner.sessionId }} frameUrl="/dsh-session/index.html" />
          ) : (
            <p className="text-muted-foreground text-xs">Select a session.</p>
          )
        ) : (
          <OwnerMachineView
            owner={scopedOwner}
            onSelectSession={(machineId, sessionId) => {
              if (machineId !== scopedOwner.connection.hostId) return
              rememberSessionNav(navMemoryScope, { machineId, sessionId })
              ownerState.setOwner({ ...scopedOwner, sessionId })
              void navigate({ to: '/$section', params: { section: 'sessions' }, search: {} })
            }}
          />
        )
      ) : (
        <>
          <p className="text-muted-foreground text-xs">{section === 'sessions' ? 'Select an authorized machine to view its sessions.' : 'Connect an authorized machine to view its details.'}</p>
          <Button size="sm" className="self-start" variant="outline" onClick={() => openSettings('owner')}>Connect machine</Button>
        </>
      )}
    </div>
  ) : section === 'channels' && identity && tenant ? (
    <HostedWorkspace
      key={JSON.stringify([identity.principal.id, tenant.tenantId, identityRevision])}
      tenant={tenant.tenantId}
      principal={identity.principal.id}
      accountRevision={identityRevision}
      intent={hosted.intent}
      setIntent={hosted.setIntent}
      onUnauthorized={invalidateNow}
      initialSelection={selection}
      onThreadChange={(channelId, threadId, panel) => goChannels({ channelId, threadId, panel })}
      onPanelChange={(channelId, panel) => goChannels({ channelId, panel })}
      externalNavigation
    />
  ) : (
    <div className="min-h-0 min-w-0 flex-1 overflow-auto p-3">
      <div className="flex max-w-4xl flex-col gap-3 text-sm">
        {accessError && <Alert variant="destructive"><AlertTitle>Access denied</AlertTitle><AlertDescription>{accessError}</AlertDescription></Alert>}
        {error && <Alert variant="destructive"><AlertTitle>Account request failed</AlertTitle><AlertDescription>{error}</AlertDescription></Alert>}
        {pending && <Skeleton className="h-8 w-full" />}
        {!pending && !identity?.tenants.length && <Empty><EmptyHeader><EmptyTitle>No accessible organizations</EmptyTitle><EmptyDescription>Your account has no available tenant.</EmptyDescription></EmptyHeader></Empty>}
        {!pending && identity?.tenants.length && !tenant ? <Empty><EmptyHeader><EmptyTitle>Select an organization</EmptyTitle></EmptyHeader></Empty> : null}
        {identity && tenant && <ProjectRegistration showHeading={false} key={JSON.stringify([identity.principal.id, tenant.tenantId, identityRevision])} scope={{ principalId: identity.principal.id, tenantId: tenant.tenantId }} recovery={matchingRecovery} onIntentChange={locked => setIntentLockedFor(locked ? lockKey : null)} onRecoveryChange={value => recovery.update({ principalId: identity.principal.id, tenantId: tenant.tenantId }, value)} onAccessLost={kind => { setAutoBlocked(true); if (kind === 'unauthorized') invalidateNow(); else { setAccessError('Project access is unavailable for this organization.'); invalidateTenant() } }} onProjectsChanged={() => { void queryClient.invalidateQueries({ queryKey: ['tenant-projects'] }) }} />}
        {identity && tenant && <Dialog><DialogTrigger render={<Button size="sm" className="self-start" variant="outline" />}>Manage invitations</DialogTrigger><DialogContent className="max-h-[85vh] overflow-y-auto"><DialogTitle>Manage invitations</DialogTitle><DialogDescription className="sr-only">Manage invitations for this organization.</DialogDescription><Invitations key={JSON.stringify(['invitations', identity.principal.id, tenant.tenantId, identityRevision])} tenantId={tenant.tenantId} uncertain={invites.locked === lockKey} onUncertain={() => invites.setLocked(lockKey)} onSettled={() => invites.setLocked('')} onAccessLost={kind => { if (kind === 'unauthorized') invalidateNow(); else { setAccessError('Invitation management is unavailable for this account.'); void refreshIdentityForInvitation() } }} /></DialogContent></Dialog>}
      </div>
    </div>
  )
  return (
    <SidebarProvider
      className="min-h-0 min-w-0 flex-1"
      style={{ '--sidebar-width': '16rem', '--header-height': '2.5rem' } as CSSProperties}
    >
      <ProductionAppSidebar header={shellHeader}>
        <div aria-label="Workspace navigation" className="flex min-h-0 min-w-0 flex-1 flex-col">
          {resources}
        </div>
      </ProductionAppSidebar>
      <SidebarInset className="min-h-0 overflow-hidden">
        <header className="flex h-9 shrink-0 items-center gap-2 border-b px-2">
          <SidebarTrigger className="-ms-0.5" />
          <Separator orientation="vertical" className="mr-1 data-vertical:h-4 data-vertical:self-auto" />
          <h1 className="text-sm font-medium">{insetTitle}</h1>
          <div className="ms-auto md:hidden">
            <Sheet open={open} onOpenChange={setOpen}>
              <SheetTrigger render={<Button size="sm" variant="outline" />}>Browse</SheetTrigger>
              <SheetContent side="left" className="w-72 p-0">
                <SheetTitle className="sr-only">Workspace navigation</SheetTitle>
                <div className="flex h-full flex-col overflow-auto p-2">
                  {shellHeader}
                  {resources}
                  {section === 'superagent' && <div ref={setDeskMobileNav} className="p-2" />}
                </div>
              </SheetContent>
            </Sheet>
          </div>
        </header>
        {mainBody}
      </SidebarInset>
    </SidebarProvider>
  )
}
function Page() {
  const { section } = useParams({ from: '/$section' })
  const selection = useSearch({ from: '/$section' })
  const navigationState = useLocation({ select: location => location.state }) as { pharosSelectionKey?: string; pharosHostedScope?: string }
  const navigate = useNavigate()
  const projection = useContext(ProjectionContext)!
  const account = useContext(IdentityContext)!
  const profile = useContext(ProfileContext)
  const invites = useContext(InvitationContext)
  const accountContextKey = JSON.stringify([account.identity?.principal.id, account.tenant?.tenantId, account.identityRevision])
  const { mode, demoFixture, demoFixtureLabel, setDemoFixture, useDemo, server, setServer, tenant, setTenant, principal, setPrincipal, bearerToken, setBearerToken, client, scope, ownerRevision, validServer, apply } = useContext(SettingsContext)!
  if (section === 'invite' && (!account.initialSettled || account.pending)) return <main className="p-6" role="status">Checking identity…</main>
  if (section === 'invite' && !account.identity && account.error) return <main className="p-6"><Alert variant="destructive"><AlertTitle>Identity unavailable</AlertTitle><AlertDescription>Verify your identity before accepting this invitation.</AlertDescription></Alert><Button onClick={() => void account.refresh()}>Retry identity</Button></main>
  if (section === 'invite') return <AcceptInvitationPage token={invites.token} signedIn={Boolean(account.identity)} uncertain={invites.acceptUncertain} onUncertain={() => invites.setAcceptUncertain(true)} onSignIn={() => void navigate({ to: '/$section', params: { section: 'login' }, search: {} })} onAccepted={() => { invites.clearToken(); void account.refresh(); void navigate({ to: '/$section', params: { section: 'login' }, search: {} }) }} />
  if (section === 'settings' && profile === 'production') return !account.initialSettled ? <main className="p-6" role="status">Checking identity…</main> : account.identity ? <ProductionAccount /> : <Navigate to="/$section" params={{ section: 'login' }} search={{}} replace />
  if (section === 'settings') return <main className="min-w-0 flex-1 overflow-auto p-6"><div className="flex max-w-md flex-col gap-4"><h1>Settings</h1><Dialog><DialogTrigger render={<Button variant="outline" />}>Account</DialogTrigger><DialogContent className="grid-cols-[minmax(0,1fr)] overflow-hidden p-0 sm:max-w-2xl"><DialogTitle className="sr-only">Account settings</DialogTitle><DialogDescription className="sr-only">Identity and accessible tenants</DialogDescription><SidebarProvider className="min-h-0 min-w-0"><div className="hidden w-36 shrink-0 sm:block"><Sidebar collapsible="none" className="w-full"><SidebarContent><SidebarGroup><SidebarGroupContent><SidebarMenu><SidebarMenuItem><SidebarMenuButton isActive>Account</SidebarMenuButton></SidebarMenuItem></SidebarMenu></SidebarGroupContent></SidebarGroup></SidebarContent></Sidebar></div><div className="min-w-0 flex-1 overflow-auto p-6"><Account /></div></SidebarProvider></DialogContent></Dialog>
    {profile === 'development' && <><Field orientation="horizontal"><Switch id="tenant-projection" checked={projection.enabled} disabled={!projection.available} onCheckedChange={projection.setEnabled} /><FieldLabel htmlFor="tenant-projection">Group connected sessions by tenant projects</FieldLabel></Field><h2>Legacy node access</h2><p>Demo and legacy node data are separate from account tenants. Tenant workspace is unavailable.</p><FieldGroup><Field><FieldLabel htmlFor="server">Legacy server URL</FieldLabel><Input id="server" value={server} onChange={e => setServer(e.target.value)} /></Field><Field><FieldLabel htmlFor="tenant">Legacy tenant scope (unverified)</FieldLabel><Input id="tenant" value={tenant} onChange={e => setTenant(e.target.value)} /></Field><Field><FieldLabel htmlFor="principal">Legacy principal scope (unverified)</FieldLabel><Input id="principal" value={principal} onChange={e => setPrincipal(e.target.value)} /></Field><Field><FieldLabel htmlFor="token">Legacy bearer token (memory only)</FieldLabel><Input id="token" type="password" autoComplete="off" value={bearerToken} onChange={e => setBearerToken(e.target.value)} /></Field></FieldGroup><p>Current source: {mode === 'demo' ? `Demo · ${demoFixtureLabel}` : 'Legacy owner server (read-only)'}</p><div className="flex gap-2"><Button variant={mode === 'demo' ? 'default' : 'outline'} onClick={useDemo}>Demo data</Button><Button variant={mode === 'real' ? 'default' : 'outline'} disabled={!validServer || !tenant.trim() || !principal.trim()} onClick={apply} type="submit">Apply legacy server</Button></div><Field><FieldLabel>Demo fixture</FieldLabel><ToggleGroup type="single" value={demoFixture} onValueChange={value => { if (value === 'empty' || value === 'populated') setDemoFixture(value) }} aria-label="Demo fixture"><ToggleGroupItem value="empty" aria-label={DEMO_FIXTURE_OPTIONS[0].label}>{DEMO_FIXTURE_OPTIONS[0].label}</ToggleGroupItem><ToggleGroupItem value="populated" aria-label={DEMO_FIXTURE_OPTIONS[1].label}>{DEMO_FIXTURE_OPTIONS[1].label}</ToggleGroupItem></ToggleGroup></Field></>}</div></main>
  if (section === 'signup' && profile === 'production') return <Navigate to="/$section" params={{ section: 'login' }} search={selection.user_code ? { user_code: selection.user_code } : {}} replace />
  if (section === 'login' || section === 'signup') return <AuthPage key={section} kind={section} userCode={selection.user_code} />
  if (section === 'device') return <DevicePage key={JSON.stringify([selection.user_code, account.identity?.principal.id, account.identityRevision])} userCode={selection.user_code} />
  if (profile === 'production') { if (!account.initialSettled) return <main className="p-6" role="status">Checking identity…</main>; if (!account.identity) return <Navigate to="/$section" params={{ section: 'login' }} search={{}} replace />; return section === 'home' || section === 'channels' || section === 'sessions' || section === 'superagent' || section === 'machines' ? <ProductionWorkspace section={section} selection={account.identity && account.tenant && navigationState.pharosHostedScope === JSON.stringify(['hosted', account.identity.principal.id, account.tenant.tenantId]) ? selection : undefined} /> : <main className="p-6"><h1>Workspace unavailable</h1></main> }
  if (!account.initialSettled) return <main className="p-6" role="status">Checking identity…</main>
  const selectionKey = JSON.stringify([accountContextKey, ownerRevision])
  const trustedSelection = navigationState.pharosSelectionKey === selectionKey || (!navigationState.pharosSelectionKey && account.identityRevision === 0 && ownerRevision === 0) ? selection : {}
  const selected = sections.find(item => item.id === section)
  if (!selected) return <main className="p-6">Workspace not found.</main>
  return <><div className="shrink-0 border-b px-4 py-2">{mode === 'demo' ? `Demo · ${demoFixtureLabel}` : 'Legacy node server · read-only'}</div><WorkspaceView accountContextKey={accountContextKey} onContextChange={() => { void navigate({ to: '/$section', params: { section }, search: {}, replace: true }) }} section={selected.id as WorkspaceSection} mode={mode} demoFixture={demoFixture} client={client} scope={scope} selection={trustedSelection} {...(projection.enabled && projection.available ? { projectProjection: { contextKey: projection.contextKey, projects: projection.projects, loading: projection.loading, error: projection.error } } : {})}
    onOpenSession={(machineId, sessionId) => { void navigate({ to: '/$section', params: { section: 'sessions' }, search: { machineId, sessionId }, state: previous => ({ ...previous, pharosSelectionKey: selectionKey }) }) }}
    onOpenChannel={(channelId, tab) => { void navigate({ to: '/$section', params: { section: 'channels' }, search: { channelId, tab }, state: previous => ({ ...previous, pharosSelectionKey: selectionKey }) }) }} /></>
}
const root = createRootRoute({ component: Layout })
function Index() { const profile = useContext(ProfileContext); const account = useContext(IdentityContext)!; if (profile === 'production' && !account.initialSettled) return <main className="p-6" role="status">Checking identity…</main>; return <Navigate to="/$section" params={{ section: profile === 'production' && !account.identity ? 'login' : 'home' }} replace /> }
const index = createRoute({ getParentRoute: () => root, path: '/', component: Index })
const workspace = createRoute({ getParentRoute: () => root, path: '$section', component: Page,
  validateSearch: (search: Record<string, unknown>): WorkspaceSelection & { user_code?: string; panel?: ChannelDetailPanel } => ({
    user_code: typeof search.user_code === 'string' && /^[A-Za-z0-9-]{1,32}$/.test(search.user_code) ? search.user_code : undefined,
    machineId: typeof search.machineId === 'string' ? search.machineId : undefined,
    sessionId: typeof search.sessionId === 'string' ? search.sessionId : undefined,
    channelId: typeof search.channelId === 'string' ? search.channelId : undefined,
    threadId: typeof search.threadId === 'string' ? search.threadId : undefined,
    tab: search.tab === 'discussion' || search.tab === 'tasks' || search.tab === 'superagent' ? search.tab : undefined,
    panel: search.panel === 'superagent' || search.panel === 'files' || search.panel === 'kanban' ? search.panel : undefined,
  }),
})
export const router = createRouter({ routeTree: root.addChildren([index, workspace]) })
declare module '@tanstack/react-router' { interface Register { router: typeof router } }
// Literal `import.meta.env.DEV` so Vite DCE drops the agentation chunk from production builds.
const DevAgentation = import.meta.env.DEV
  ? lazy(() => import('./dev/agentation-overlay').then(module => ({ default: module.AgentationOverlay })))
  : null
export default function App({ profile = BUILD_PROFILE }: { profile?: AppProfile }) {
  const [inviteToken, setInviteToken] = useState(() => window.location.pathname === '/invite' ? new URLSearchParams(window.location.hash.slice(1)).get('token') ?? '' : '')
  useEffect(() => { if (window.location.pathname === '/invite' && window.location.hash) window.history.replaceState(window.history.state, '', window.location.pathname + window.location.search) }, [])
  const [owner, setOwner] = useState<OwnerState | null>(null)
  const [hostedIntent, setHostedIntent] = useState<HostedIntent | null>(null)
  const [inviteLock, setInviteLock] = useState('')
  const [acceptUncertain, setAcceptUncertain] = useState(false)
  const [receipts, setReceipts] = useState<ProjectRecovery[]>([])
  const updateRecovery = (scope: { principalId: string; tenantId: string }, value: ProjectRecovery | null) => setReceipts(current => [...current.filter(item => item.scope.principalId !== scope.principalId || item.scope.tenantId !== scope.tenantId), ...(value ? [value] : [])])
  const settings = useWorkspaceSettings(); const identity = useIdentityState(principal => { try { reconcileNativeOperations(sessionStorage, principal) } catch { /* Native actions remain unavailable if storage cannot be verified. */ } setReceipts(current => current.filter(item => item.scope.principalId === principal)); setHostedIntent(current => current?.principal === principal ? current : null); setOwner(current => current?.connection.principalId === principal ? current : null) }, () => { try { clearNativeOperations(sessionStorage) } catch { /* Native actions remain unavailable if storage cannot be cleared. */ } setReceipts([]); setHostedIntent(null); setOwner(null) })
  const contextKey = JSON.stringify([identity.identity?.principal.id, identity.tenant?.tenantId, identity.identityRevision, settings.mode, settings.ownerRevision])
  const currentOwnerScope = ownerScope(identity.identity?.principal.id, identity.tenant?.tenantId, identity.identityRevision)
  useEffect(() => { let current = true; queueMicrotask(() => { if (current) setOwner(value => value && value.scope !== currentOwnerScope ? null : value) }); return () => { current = false } }, [currentOwnerScope])
  return <OwnerContext.Provider value={{ owner, setOwner }}><HostedIntentContext.Provider value={{ intent: hostedIntent, setIntent: setHostedIntent }}><InvitationContext.Provider value={{ token: inviteToken, clearToken: () => setInviteToken(''), locked: inviteLock, setLocked: setInviteLock, acceptUncertain, setAcceptUncertain }}><ProfileContext.Provider value={profile}><RecoveryContext.Provider value={{ items: receipts, update: updateRecovery }}><IdentityContext.Provider value={identity}><SettingsContext.Provider value={settings}><QueryClientProvider client={queryClient}><TooltipProvider><ProjectionRoot contextKey={contextKey}><RouterProvider router={router} />{DevAgentation ? <Suspense fallback={null}><DevAgentation /></Suspense> : null}</ProjectionRoot></TooltipProvider></QueryClientProvider></SettingsContext.Provider></IdentityContext.Provider></RecoveryContext.Provider></ProfileContext.Provider></InvitationContext.Provider></HostedIntentContext.Provider></OwnerContext.Provider>
}
