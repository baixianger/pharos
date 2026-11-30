import { useMemo, useState } from 'react'
import { Button } from '@/components/ui/button'
import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { Input } from '@/components/ui/input'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import {
  DataTableSortButton,
  StatusBadge,
  type StatusTone,
  dataTableCellClass,
  dataTableHeadClass,
  dataTableNumClass,
  dataTableRowClass,
  frameTokens,
} from '@/components/frame'
import { formatAgentStatusLabel, toAgentDisplayState } from '@/data/agent-status'
import type { DiscoveredProject, LocalSession } from '@/data/machine-read'
import {
  parseColumns,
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
  /** Render only the filter row (for flush card grid shells). */
  filtersOnly?: boolean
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

const hardControl = cn(frameTokens.radius, 'border-border bg-background h-8 border px-2 text-xs')

export function MachineSessionsTable({
  sessions,
  projects,
  filters,
  onFiltersChange,
  onSelectSession,
  onSelectProject,
  onStopSession,
  suppressEmpty = false,
  filtersOnly = false,
  tableOnly = false,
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

  function head(col: MachineSessionsColumn, label: string, sortable = true, align: 'start' | 'end' = 'start') {
    if (!columns.includes(col)) return null
    const alignClass = align === 'end' ? 'text-end' : 'text-start'
    if (!sortable || col === 'actions') {
      return (
        <TableHead key={col} className={cn(dataTableHeadClass, alignClass, col === 'provider' && 'ps-4 sm:ps-6', col === 'actions' && 'pe-4 sm:pe-6')}>
          {label}
        </TableHead>
      )
    }
    const active = sortKey === col
    return (
      <TableHead key={col} className={cn(dataTableHeadClass, alignClass, col === 'provider' && 'ps-4 sm:ps-6')}>
        <DataTableSortButton
          label={label}
          active={active}
          dir={dir}
          align={align}
          onClick={() => toggleSort(col as MachineSessionsSortKey)}
        />
      </TableHead>
    )
  }

  const agents = useMemo(() => [...new Set(sessions.map(s => s.agentType))].sort(), [sessions])
  const projectOptions = useMemo(
    () => [...new Set(projects.map(p => p.remoteKey ?? p.name).filter(Boolean))].sort() as string[],
    [projects],
  )

  const filtersRow = (
    <div className="flex flex-wrap items-center gap-2">
      <label className="flex items-center gap-1 text-xs">
        <span className="text-muted-foreground">Agent</span>
        <select
          className={hardControl}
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
          className={cn(hardControl, 'max-w-40')}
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
          className={hardControl}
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
        className={cn('h-8 max-w-48 text-xs', frameTokens.radius)}
        aria-label="Search sessions"
        placeholder="Search"
        value={filters.q ?? ''}
        onChange={e => onFiltersChange({ ...filters, q: e.target.value || undefined })}
      />
    </div>
  )

  const tableBody = rows.length === 0 ? (
    suppressEmpty ? null : (
      <Empty className="py-8">
        <EmptyHeader>
          <EmptyTitle>None</EmptyTitle>
        </EmptyHeader>
      </Empty>
    )
  ) : (
    <Table className={cn('w-full', frameTokens.tableBody)}>
      <TableHeader>
        <TableRow className="hover:bg-transparent border-0">
          {head('provider', 'Provider')}
          {head('project', 'Project')}
          {head('title', 'Title')}
          {head('status', 'Status')}
          {head('started', 'Started', true, 'end')}
          {head('updated', 'Last active', true, 'end')}
          {head('duration', 'Duration', true, 'end')}
          {head('tokens', 'Tokens', true, 'end')}
          {head('model', 'Model')}
          {head('branch', 'Branch')}
          {head('messages', 'Messages', true, 'end')}
          {head('approvals', 'Approvals', true, 'end')}
          {head('actions', '', false)}
        </TableRow>
      </TableHeader>
      <TableBody>
        {rows.map(row => (
          <TableRow key={row.sessionId} className={dataTableRowClass}>
            {columns.includes('provider') ? (
              <TableCell className={cn(dataTableCellClass, 'ps-4 sm:ps-6')}>
                <span className="inline-flex items-center gap-1.5">
                  <ProviderIcon provider={row.agentType} />
                  <span className="font-medium">{row.agentType}</span>
                </span>
              </TableCell>
            ) : null}
            {columns.includes('project') ? (
              <TableCell className={cn(dataTableCellClass, 'max-w-36 truncate')}>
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
              <TableCell className={cn(dataTableCellClass, 'max-w-48 truncate')} title={row.latestMessagePreview ?? row.title}>
                {row.title || '—'}
              </TableCell>
            ) : null}
            {columns.includes('status') ? (
              <TableCell className={dataTableCellClass}>
                <StatusBadge tone={statusTone(row.status)}>
                  {statusLabel(row.status)}
                  {row.inventoryStale ? ' · stale' : ''}
                </StatusBadge>
              </TableCell>
            ) : null}
            {columns.includes('started') ? (
              <TableCell className={dataTableNumClass}>—</TableCell>
            ) : null}
            {columns.includes('updated') ? (
              <TableCell className={dataTableNumClass} title={new Date(row.updatedAt).toLocaleString()}>
                {relative(row.updatedAt)}
              </TableCell>
            ) : null}
            {columns.includes('duration') ? (
              <TableCell className={dataTableNumClass}>—</TableCell>
            ) : null}
            {columns.includes('tokens') ? (
              <TableCell className={dataTableNumClass}>
                {row.tokensUsed != null ? <bdi className="font-medium">{row.tokensUsed.toLocaleString()}</bdi> : '—'}
              </TableCell>
            ) : null}
            {columns.includes('model') ? (
              <TableCell className={cn(dataTableCellClass, 'max-w-28 truncate')} title={row.model}>{row.model ?? '—'}</TableCell>
            ) : null}
            {columns.includes('branch') ? (
              <TableCell className={cn(dataTableCellClass, 'max-w-28 truncate')}>
                {row.branch ? (row.worktree ? `${row.branch} · worktree` : row.branch) : '—'}
              </TableCell>
            ) : null}
            {columns.includes('messages') ? (
              <TableCell className={dataTableNumClass}>—</TableCell>
            ) : null}
            {columns.includes('approvals') ? (
              <TableCell className={dataTableNumClass}>—</TableCell>
            ) : null}
            {columns.includes('actions') ? (
              <TableCell className={cn(dataTableCellClass, 'pe-4 sm:pe-6')}>
                <div className="flex flex-wrap items-center justify-end gap-1">
                  <Button size="sm" variant="ghost" className={frameTokens.radius} onClick={() => onSelectSession(row.nodeId, row.sessionId)}>Open</Button>
                  {row.resumeCommand ? (
                    <Button
                      size="sm"
                      variant="ghost"
                      className={frameTokens.radius}
                      title={row.resumeCommand}
                      onClick={() => onSelectSession(row.nodeId, row.sessionId)}
                    >
                      Resume
                    </Button>
                  ) : null}
                  {onStopSession && toAgentDisplayState(row.status) === 'working' ? (
                    confirmStop === row.sessionId ? (
                      <>
                        <Button size="sm" variant="destructive" className={frameTokens.radius} onClick={() => { onStopSession(row); setConfirmStop(null) }}>Confirm</Button>
                        <Button size="sm" variant="ghost" className={frameTokens.radius} onClick={() => setConfirmStop(null)}>Cancel</Button>
                      </>
                    ) : (
                      <Button size="sm" variant="ghost" className={frameTokens.radius} onClick={() => setConfirmStop(row.sessionId)}>Stop</Button>
                    )
                  ) : null}
                </div>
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

  if (filtersOnly) return filtersRow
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
      <div className="border-border border-b p-3">{filtersRow}</div>
      <div className="overflow-x-auto">{tableBody}</div>
      {status}
    </div>
  )
}
