import { useMemo, useState } from 'react'
import { Button } from '@/components/ui/button'
import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { Table, TableBody, TableActions, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import {
  DataTableHeaderFilter,
  StatusBadge,
  type StatusTone,
} from '@/components/ui'
import { formatAgentStatusLabel, toAgentDisplayState } from '@/data/agent-status'
import type { DiscoveredProject, InventoryQuery, LocalSession } from '@/data/machine-read'
import {
  parseColumns,
  decodeHeaderFilter,
  encodeHeaderFilter,
  parseSort,
  type MachineSessionsColumn,
  type MachineSessionsSortKey,
} from '@/data/machine-page-query'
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

const archiveOptions = ['Active', 'Archived']

export function sessionArchiveQuery(status?: string): InventoryQuery['archived'] {
  const selected = decodeHeaderFilter(status)
  const active = selected.includes('Active')
  const archived = selected.includes('Archived')
  if (active === archived) return 'include'
  return archived ? 'only' : 'hide'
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
  /** Render only the table body (no outer frame; for flush card grid shells). */
  tableOnly?: boolean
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

function statusTone(status: string): StatusTone {
  const d = toAgentDisplayState(status)
  if (d === 'working') return 'ok'
  if (d === 'waiting_human') return 'warn'
  if (d === 'idle') return 'idle'
  if (d === 'offline') return 'muted'
  return 'danger'
}

function statusLabel(status: string): string {
  const d = toAgentDisplayState(status)
  if (d === 'working') return 'running'
  if (d === 'waiting_human') return 'waiting approval'
  if (d === 'offline') return 'done'
  return formatAgentStatusLabel(d)
}

function providerKey(value: string): string {
  const key = value.toLowerCase()
  return key === 'cursor-acp' ? 'cursor' : key === 'antigravity' ? 'agy' : key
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
  tableOnly = false,
}: MachineSessionsTableProps) {
  const { key: sortKey, dir } = parseSort(filters.sort, filters.dir)
  const columns = parseColumns(filters.cols)
  const [confirmStop, setConfirmStop] = useState<string | null>(null)

  const rows = useMemo(() => {
    let list = joinProjects(sessions, projects)
    const agents = decodeHeaderFilter(filters.agent)
    const selectedProjects = decodeHeaderFilter(filters.project)
    const statuses = decodeHeaderFilter(filters.status).filter(status => !archiveOptions.includes(status))
    if (agents.length) list = list.filter(r => agents.some(agent => providerKey(agent) === providerKey(r.agentType)))
    if (selectedProjects.length) list = list.filter(r => selectedProjects.some(project =>
      [r.projectRemote, r.projectName, r.workspacePath ?? '—'].includes(project)
      || ((project.startsWith('/') || /^[A-Za-z]:[\\/]/.test(project)) && r.workspacePath?.startsWith(project.replace(/[\\/]+$/, '') + (project.includes('\\') ? '\\' : '/'))),
    ))
    if (statuses.length) list = list.filter(r => statuses.includes(statusLabel(r.status)) || statuses.includes(r.status))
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

  const joined = useMemo(() => joinProjects(sessions, projects), [sessions, projects])
  const filterSpecs = {
    provider: { key: 'agent', values: joined.map(r => r.agentType) },
    project: { key: 'project', values: joined.map(r => r.projectRemote ?? r.projectName ?? r.workspacePath ?? '—') },
    status: { key: 'status', values: [...archiveOptions, ...joined.map(r => statusLabel(r.status))] },
  } as const

  function head(col: MachineSessionsColumn, label: string, sortable = true, align: 'start' | 'end' = 'start') {
    if (!columns.includes(col)) return null
    const alignClass = align === 'end' ? 'text-end' : 'text-start'
    if (!sortable || col === 'actions') {
      return (
        <TableHead key={col} className={cn(alignClass, col === 'provider' && 'ps-4 sm:ps-6', col === 'actions' && 'pe-4 sm:pe-6')}>
          {label}
        </TableHead>
      )
    }
    const active = sortKey === col
    return (
      <TableHead key={col} aria-sort={active ? (dir === 'asc' ? 'ascending' : 'descending') : 'none'} className={cn(alignClass, col === 'provider' && 'ps-4 sm:ps-6')}>
        <DataTableHeaderFilter
          label={label}
          active={active}
          dir={dir}
          onSort={dir => onFiltersChange({ ...filters, sort: col, dir })}
          {...(col === 'provider' || col === 'project' || col === 'status' ? {
            options: [...new Set(filterSpecs[col].values)].sort(),
            selected: decodeHeaderFilter(filters[filterSpecs[col].key]),
            onSelectionChange: (values: string[]) => onFiltersChange({ ...filters, [filterSpecs[col].key]: encodeHeaderFilter(values) }),
          } : {})}
          {...(col === 'title' ? { search: filters.q, onSearchChange: (q: string) => onFiltersChange({ ...filters, q: q || undefined }) } : {})}
        />
      </TableHead>
    )
  }

  const tableBody = (
    <Table variant="hard">
      <TableHeader>
        <TableRow className="hover:bg-transparent border-0">
          {head('provider', 'Provider')}
          {head('project', 'Project')}
          {head('title', 'Title')}
          {head('status', 'Status')}
          {head('started', 'Started', false, 'end')}
          {head('updated', 'Last active', true, 'end')}
          {head('duration', 'Duration', false, 'end')}
          {head('tokens', 'Tokens', true, 'end')}
          {head('model', 'Model')}
          {head('branch', 'Branch')}
          {head('messages', 'Messages', false, 'end')}
          {head('approvals', 'Approvals', false, 'end')}
          {head('actions', '', false)}
        </TableRow>
      </TableHeader>
      <TableBody>
        {rows.length === 0 && !suppressEmpty && <TableRow><TableCell colSpan={columns.length}><Empty className="py-8"><EmptyHeader><EmptyTitle>None</EmptyTitle></EmptyHeader></Empty></TableCell></TableRow>}
        {rows.map(row => (
          <TableRow key={row.sessionId} >
            {columns.includes('provider') ? (
              <TableCell className={cn('ps-4 sm:ps-6')}>
                <span className="inline-flex items-center gap-1.5">
                  <ProviderIcon provider={row.agentType} />
                  <span className="font-medium">{row.agentType}</span>
                </span>
              </TableCell>
            ) : null}
            {columns.includes('project') ? (
              <TableCell className={cn('max-w-36 truncate')}>
                {row.projectName || row.projectRemote ? (
                  <Button
                    variant="link"
                    size="xs"
                    title={row.workspacePath}
                    onClick={() => onSelectProject?.(row.projectRemote ?? row.projectName!)}
                  >
                    {row.projectName ?? row.projectRemote}
                  </Button>
                ) : '—'}
              </TableCell>
            ) : null}
            {columns.includes('title') ? (
              <TableCell className={cn('max-w-48 truncate')} title={row.latestMessagePreview ?? row.title}>
                {row.title || '—'}
              </TableCell>
            ) : null}
            {columns.includes('status') ? (
              <TableCell>
                <StatusBadge tone={statusTone(row.status)}>
                  {statusLabel(row.status)}
                  {row.inventoryStale ? ' · stale' : ''}
                </StatusBadge>
              </TableCell>
            ) : null}
            {columns.includes('started') ? (
              <TableCell className="text-end tabular-nums">—</TableCell>
            ) : null}
            {columns.includes('updated') ? (
              <TableCell className="text-end tabular-nums" title={new Date(row.updatedAt).toLocaleString()}>
                {relative(row.updatedAt)}
              </TableCell>
            ) : null}
            {columns.includes('duration') ? (
              <TableCell className="text-end tabular-nums">—</TableCell>
            ) : null}
            {columns.includes('tokens') ? (
              <TableCell className="text-end tabular-nums">
                {row.tokensUsed != null ? <bdi className="font-medium">{row.tokensUsed.toLocaleString()}</bdi> : '—'}
              </TableCell>
            ) : null}
            {columns.includes('model') ? (
              <TableCell className={cn('max-w-28 truncate')} title={row.model}>{row.model ?? '—'}</TableCell>
            ) : null}
            {columns.includes('branch') ? (
              <TableCell className={cn('max-w-28 truncate')}>
                {row.branch ? (row.worktree ? `${row.branch} · worktree` : row.branch) : '—'}
              </TableCell>
            ) : null}
            {columns.includes('messages') ? (
              <TableCell className="text-end tabular-nums">—</TableCell>
            ) : null}
            {columns.includes('approvals') ? (
              <TableCell className="text-end tabular-nums">—</TableCell>
            ) : null}
            {columns.includes('actions') ? (
              <TableCell className={cn('pe-4 sm:pe-6')}>
                <TableActions>
                  <Button shape="square" size="sm" variant="ghost" onClick={() => onSelectSession(row.nodeId, row.sessionId)}>Open</Button>
                  {row.resumeCommand ? (
                    <Button shape="square"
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
                        <Button shape="square" size="sm" variant="destructive" onClick={() => { onStopSession(row); setConfirmStop(null) }}>Confirm</Button>
                        <Button shape="square" size="sm" variant="ghost" onClick={() => setConfirmStop(null)}>Cancel</Button>
                      </>
                    ) : (
                      <Button shape="square" size="sm" variant="ghost" onClick={() => setConfirmStop(row.sessionId)}>Stop</Button>
                    )
                  ) : null}
                </TableActions>
              </TableCell>
            ) : null}
          </TableRow>
        ))}
      </TableBody>
    </Table>
  )

  const status = (
    <span className="sr-only" role="status">Sorted by {sortKey}, {dir === 'asc' ? 'ascending' : 'descending'}</span>
  )

  if (tableOnly) {
    return (
      <>
        {tableBody}
        {status}
      </>
    )
  }

  return (
    <div className="flex flex-col gap-0">
      <div className="overflow-x-auto">{tableBody}</div>
      {status}
    </div>
  )
}
