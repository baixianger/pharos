import { useMemo, useState } from 'react'
import { Button } from '@/components/ui/button'
import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { Input } from '@/components/ui/input'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { formatAgentStatusLabel, toAgentDisplayState } from '@/data/agent-status'
import type { DiscoveredProject, LocalSession } from '@/data/machine-read'
import {
  parseColumns,
  parseSort,
  type MachineSessionsColumn,
  type MachineSessionsSortKey,
} from '@/data/machine-page-query'
import { MachineFrame } from '@/features/machine-frame'
import { ProviderIcon } from '@/features/provider-icon'
import { cn } from '@/lib/utils'

export type MachineSessionsFilters = {
  agent?: string
  project?: string
  status?: string
  q?: string
  sort?: string
  dir?: 'asc' | 'desc'
  cols?: string
}

export type MachineSessionsTableProps = {
  sessions: LocalSession[]
  projects: DiscoveredProject[]
  filters: MachineSessionsFilters
  onFiltersChange: (next: MachineSessionsFilters) => void
  onSelectSession: (nodeId: string, sessionId: string) => void
  onSelectProject?: (projectIdHint: string) => void
  /** Optional stop handler; omitted → no Stop control. */
  onStopSession?: (session: LocalSession) => void
  /** When set, an empty filtered/result list does not claim "None". */
  suppressEmpty?: boolean
}

type Row = LocalSession & {
  projectName?: string
  projectRemote?: string
  branch?: string
  worktree?: boolean
}

function relative(iso: string): string {
  const t = Date.parse(iso)
  if (!Number.isFinite(t)) return '—'
  const s = Math.round((Date.now() - t) / 1000)
  if (s < 60) return `${Math.max(0, s)}s`
  if (s < 3600) return `${Math.floor(s / 60)}m`
  if (s < 86400) return `${Math.floor(s / 3600)}h`
  return `${Math.floor(s / 86400)}d`
}

function statusDot(status: string): string {
  const d = toAgentDisplayState(status)
  if (d === 'working') return 'bg-chart-2'
  if (d === 'waiting_human') return 'bg-chart-4'
  if (d === 'idle') return 'bg-muted-foreground/50'
  if (d === 'offline') return 'bg-muted-foreground/30'
  return 'bg-destructive'
}

function statusLabel(status: string): string {
  const d = toAgentDisplayState(status)
  if (d === 'working') return 'running'
  if (d === 'waiting_human') return 'waiting approval'
  if (d === 'offline') return 'done'
  return formatAgentStatusLabel(d)
}

function joinProjects(sessions: LocalSession[], projects: DiscoveredProject[]): Row[] {
  return sessions.map(session => {
    const path = session.workspacePath
    const match = path
      ? projects.find(p => path === p.path || path.startsWith(p.path.endsWith('/') ? p.path : `${p.path}/`))
      : undefined
    return {
      ...session,
      projectName: match?.name,
      projectRemote: match?.remoteKey,
      branch: match?.branch,
      worktree: match?.kind === 'worktree',
    }
  })
}

function compare(a: Row, b: Row, key: MachineSessionsSortKey): number {
  const str = (v?: string) => (v ?? '').toLowerCase()
  switch (key) {
    case 'provider': return str(a.agentType).localeCompare(str(b.agentType))
    case 'project': return str(a.projectName ?? a.projectRemote).localeCompare(str(b.projectName ?? b.projectRemote))
    case 'title': return str(a.title).localeCompare(str(b.title))
    case 'status': return str(a.status).localeCompare(str(b.status))
    case 'started':
    case 'updated': return Date.parse(a.updatedAt) - Date.parse(b.updatedAt)
    case 'duration': return Date.parse(a.updatedAt) - Date.parse(b.updatedAt)
    case 'tokens': return (a.tokensUsed ?? -1) - (b.tokensUsed ?? -1)
    case 'model': return str(a.model).localeCompare(str(b.model))
    case 'branch': return str(a.branch).localeCompare(str(b.branch))
    case 'messages':
    case 'approvals': return 0
    default: return 0
  }
}

export function MachineSessionsTable({
  sessions,
  projects,
  filters,
  onFiltersChange,
  onSelectSession,
  onSelectProject,
  onStopSession,
  suppressEmpty = false,
}: MachineSessionsTableProps) {
  const { key: sortKey, dir } = parseSort(filters.sort, filters.dir)
  const columns = parseColumns(filters.cols)
  const [confirmStop, setConfirmStop] = useState<string | null>(null)

  const rows = useMemo(() => {
    let list = joinProjects(sessions, projects)
    if (filters.agent) {
      const want = filters.agent.toLowerCase()
      list = list.filter(r => r.agentType.toLowerCase() === want || r.agentType.toLowerCase().includes(want))
    }
    if (filters.project) {
      const want = filters.project.toLowerCase()
      list = list.filter(r =>
        (r.projectName ?? '').toLowerCase().includes(want)
        || (r.projectRemote ?? '').toLowerCase().includes(want)
        || (r.workspacePath ?? '').toLowerCase().includes(want),
      )
    }
    if (filters.status) {
      const want = filters.status.toLowerCase()
      list = list.filter(r => statusLabel(r.status).toLowerCase().includes(want) || r.status.toLowerCase() === want)
    }
    if (filters.q) {
      const q = filters.q.toLowerCase()
      list = list.filter(r =>
        r.title.toLowerCase().includes(q)
        || r.agentType.toLowerCase().includes(q)
        || (r.model ?? '').toLowerCase().includes(q)
        || (r.workspacePath ?? '').toLowerCase().includes(q)
        || (r.projectName ?? '').toLowerCase().includes(q),
      )
    }
    list = [...list].sort((a, b) => {
      const c = compare(a, b, sortKey)
      return dir === 'asc' ? c : -c
    })
    return list
  }, [sessions, projects, filters.agent, filters.project, filters.status, filters.q, sortKey, dir])

  function toggleSort(next: MachineSessionsSortKey) {
    if (sortKey === next) {
      onFiltersChange({ ...filters, sort: next, dir: dir === 'asc' ? 'desc' : 'asc' })
    } else {
      onFiltersChange({ ...filters, sort: next, dir: next === 'title' || next === 'provider' || next === 'project' ? 'asc' : 'desc' })
    }
  }

  function head(col: MachineSessionsColumn, label: string, sortable = true) {
    if (!columns.includes(col)) return null
    if (!sortable || col === 'actions') {
      return <TableHead key={col} className="border-border border">{label}</TableHead>
    }
    const active = sortKey === col
    return (
      <TableHead key={col} className="border-border border p-0">
        <button
          type="button"
          className={cn('hover:bg-muted/40 flex w-full items-center gap-1 px-2 py-2 text-start text-xs font-medium', active && 'text-foreground')}
          aria-sort={active ? (dir === 'asc' ? 'ascending' : 'descending') : 'none'}
          onClick={() => toggleSort(col as MachineSessionsSortKey)}
        >
          {label}
          {active ? <span aria-hidden>{dir === 'asc' ? '↑' : '↓'}</span> : null}
        </button>
      </TableHead>
    )
  }

  const agents = useMemo(() => [...new Set(sessions.map(s => s.agentType))].sort(), [sessions])
  const projectOptions = useMemo(
    () => [...new Set(projects.map(p => p.remoteKey ?? p.name).filter(Boolean))].sort() as string[],
    [projects],
  )

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center gap-2">
        <label className="flex items-center gap-1 text-xs">
          <span className="text-muted-foreground">Agent</span>
          <select
            className="border-border bg-background h-8 border px-2 text-xs"
            aria-label="Filter agent"
            value={filters.agent ?? ''}
            onChange={e => onFiltersChange({ ...filters, agent: e.target.value || undefined })}
          >
            <option value="">All</option>
            {agents.map(a => <option key={a} value={a}>{a}</option>)}
          </select>
        </label>
        <label className="flex items-center gap-1 text-xs">
          <span className="text-muted-foreground">Project</span>
          <select
            className="border-border bg-background h-8 max-w-40 border px-2 text-xs"
            aria-label="Filter project"
            value={filters.project ?? ''}
            onChange={e => onFiltersChange({ ...filters, project: e.target.value || undefined })}
          >
            <option value="">All</option>
            {projectOptions.map(p => <option key={p} value={p}>{p}</option>)}
          </select>
        </label>
        <label className="flex items-center gap-1 text-xs">
          <span className="text-muted-foreground">Status</span>
          <select
            className="border-border bg-background h-8 border px-2 text-xs"
            aria-label="Filter status"
            value={filters.status ?? ''}
            onChange={e => onFiltersChange({ ...filters, status: e.target.value || undefined })}
          >
            <option value="">All</option>
            <option value="running">running</option>
            <option value="idle">idle</option>
            <option value="waiting approval">waiting approval</option>
            <option value="done">done</option>
            <option value="error">error</option>
          </select>
        </label>
        <Input
          className="h-8 max-w-48 rounded-none text-xs"
          aria-label="Search sessions"
          placeholder="Search"
          value={filters.q ?? ''}
          onChange={e => onFiltersChange({ ...filters, q: e.target.value || undefined })}
        />
      </div>

      <MachineFrame className="overflow-x-auto">
        {rows.length === 0 ? (
          suppressEmpty ? null : (
            <Empty className="py-8">
              <EmptyHeader>
                <EmptyTitle>None</EmptyTitle>
              </EmptyHeader>
            </Empty>
          )
        ) : (
          <Table className="border-separate border-spacing-0">
            <TableHeader>
              <TableRow className="hover:bg-transparent">
                {head('provider', 'Provider')}
                {head('project', 'Project')}
                {head('title', 'Title')}
                {head('status', 'Status')}
                {head('started', 'Started')}
                {head('updated', 'Last active')}
                {head('duration', 'Duration')}
                {head('tokens', 'Tokens')}
                {head('model', 'Model')}
                {head('branch', 'Branch')}
                {head('messages', 'Messages')}
                {head('approvals', 'Approvals')}
                {head('actions', '', false)}
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.map(row => (
                <TableRow key={row.sessionId} className="hover:bg-muted/20">
                  {columns.includes('provider') ? (
                    <TableCell className="border-border border">
                      <span className="inline-flex items-center gap-1.5">
                        <ProviderIcon provider={row.agentType} />
                        <span className="text-xs">{row.agentType}</span>
                      </span>
                    </TableCell>
                  ) : null}
                  {columns.includes('project') ? (
                    <TableCell className="border-border max-w-36 truncate border text-xs">
                      {row.projectName || row.projectRemote ? (
                        <button
                          type="button"
                          className="hover:underline"
                          title={row.workspacePath}
                          onClick={() => onSelectProject?.(row.projectRemote ?? row.projectName!)}
                        >
                          {row.projectName ?? row.projectRemote}
                        </button>
                      ) : '—'}
                    </TableCell>
                  ) : null}
                  {columns.includes('title') ? (
                    <TableCell className="border-border max-w-48 truncate border" title={row.latestMessagePreview ?? row.title}>
                      {row.title || '—'}
                    </TableCell>
                  ) : null}
                  {columns.includes('status') ? (
                    <TableCell className="border-border border">
                      <span className="inline-flex items-center gap-1.5 text-xs">
                        <span className={cn('size-1.5 shrink-0 rounded-full', statusDot(row.status))} aria-hidden />
                        {statusLabel(row.status)}
                        {row.inventoryStale ? ' · stale' : ''}
                      </span>
                    </TableCell>
                  ) : null}
                  {columns.includes('started') ? (
                    <TableCell className="border-border border text-xs tabular-nums" title={undefined}>—</TableCell>
                  ) : null}
                  {columns.includes('updated') ? (
                    <TableCell className="border-border border text-xs tabular-nums" title={new Date(row.updatedAt).toLocaleString()}>
                      {relative(row.updatedAt)}
                    </TableCell>
                  ) : null}
                  {columns.includes('duration') ? (
                    <TableCell className="border-border border text-xs">—</TableCell>
                  ) : null}
                  {columns.includes('tokens') ? (
                    <TableCell className="border-border border text-xs tabular-nums">
                      {row.tokensUsed != null ? row.tokensUsed.toLocaleString() : '—'}
                    </TableCell>
                  ) : null}
                  {columns.includes('model') ? (
                    <TableCell className="border-border max-w-28 truncate border text-xs" title={row.model}>{row.model ?? '—'}</TableCell>
                  ) : null}
                  {columns.includes('branch') ? (
                    <TableCell className="border-border max-w-28 truncate border text-xs">
                      {row.branch ? (row.worktree ? `${row.branch} · worktree` : row.branch) : '—'}
                    </TableCell>
                  ) : null}
                  {columns.includes('messages') ? (
                    <TableCell className="border-border border text-xs">—</TableCell>
                  ) : null}
                  {columns.includes('approvals') ? (
                    <TableCell className="border-border border text-xs">—</TableCell>
                  ) : null}
                  {columns.includes('actions') ? (
                    <TableCell className="border-border border">
                      <div className="flex flex-wrap items-center justify-end gap-1">
                        <Button size="sm" variant="ghost" onClick={() => onSelectSession(row.nodeId, row.sessionId)}>Open</Button>
                        {row.resumeCommand ? (
                          <Button
                            size="sm"
                            variant="ghost"
                            title={row.resumeCommand}
                            onClick={() => onSelectSession(row.nodeId, row.sessionId)}
                          >
                            Resume
                          </Button>
                        ) : null}
                        {onStopSession && toAgentDisplayState(row.status) === 'working' ? (
                          confirmStop === row.sessionId ? (
                            <>
                              <Button size="sm" variant="destructive" onClick={() => { onStopSession(row); setConfirmStop(null) }}>Confirm</Button>
                              <Button size="sm" variant="ghost" onClick={() => setConfirmStop(null)}>Cancel</Button>
                            </>
                          ) : (
                            <Button size="sm" variant="ghost" onClick={() => setConfirmStop(row.sessionId)}>Stop</Button>
                          )
                        ) : null}
                      </div>
                    </TableCell>
                  ) : null}
                </TableRow>
              ))}
            </TableBody>
          </Table>
        )}
      </MachineFrame>
      <span className="sr-only" role="status">Sorted by {sortKey}, {dir === 'asc' ? 'ascending' : 'descending'}</span>
    </div>
  )
}
