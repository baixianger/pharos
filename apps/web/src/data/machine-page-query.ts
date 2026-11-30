/** URL-persisted Machine page tab / Sessions table state (shareable "More" links). */

export type MachinePageTab = 'usage' | 'sessions' | 'projects'

export type MachineSessionsSortKey =
  | 'provider'
  | 'project'
  | 'title'
  | 'status'
  | 'started'
  | 'updated'
  | 'duration'
  | 'tokens'
  | 'model'
  | 'branch'
  | 'messages'
  | 'approvals'

export type MachineSessionsColumn =
  | 'provider'
  | 'project'
  | 'title'
  | 'status'
  | 'started'
  | 'updated'
  | 'duration'
  | 'tokens'
  | 'model'
  | 'branch'
  | 'messages'
  | 'approvals'
  | 'actions'

export const DEFAULT_MACHINE_SESSION_COLUMNS: MachineSessionsColumn[] = [
  'provider',
  'project',
  'title',
  'status',
  'updated',
  'tokens',
  'model',
  'branch',
  'actions',
]

export type MachinePageQuery = {
  mtab?: MachinePageTab
  magent?: string
  mproject?: string
  mstatus?: string
  mq?: string
  msort?: string
  mdir?: 'asc' | 'desc'
  mcols?: string
}

const TABS = new Set<MachinePageTab>(['usage', 'sessions', 'projects'])
const SORTS = new Set<string>([
  'provider', 'project', 'title', 'status', 'started', 'updated', 'duration', 'tokens', 'model', 'branch', 'messages', 'approvals',
])
const COLS = new Set<string>([
  'provider', 'project', 'title', 'status', 'started', 'updated', 'duration', 'tokens', 'model', 'branch', 'messages', 'approvals', 'actions',
])

export function parseMachinePageQuery(search: Record<string, unknown>): MachinePageQuery {
  const mtab = typeof search.mtab === 'string' && TABS.has(search.mtab as MachinePageTab) ? (search.mtab as MachinePageTab) : undefined
  const magent = typeof search.magent === 'string' && search.magent.trim() ? search.magent.trim() : undefined
  const mproject = typeof search.mproject === 'string' && search.mproject.trim() ? search.mproject.trim() : undefined
  const mstatus = typeof search.mstatus === 'string' && search.mstatus.trim() ? search.mstatus.trim() : undefined
  const mq = typeof search.mq === 'string' && search.mq.trim() ? search.mq.trim() : undefined
  const msort = typeof search.msort === 'string' && SORTS.has(search.msort) ? search.msort : undefined
  const mdir = search.mdir === 'asc' || search.mdir === 'desc' ? search.mdir : undefined
  const mcols = typeof search.mcols === 'string' && search.mcols.trim() ? search.mcols.trim() : undefined
  return { mtab, magent, mproject, mstatus, mq, msort, mdir, mcols }
}

export function parseSort(msort?: string, mdir?: 'asc' | 'desc'): { key: MachineSessionsSortKey; dir: 'asc' | 'desc' } {
  const key = (msort && SORTS.has(msort) ? msort : 'updated') as MachineSessionsSortKey
  return { key, dir: mdir ?? 'desc' }
}

export function parseColumns(mcols?: string): MachineSessionsColumn[] {
  if (!mcols) return [...DEFAULT_MACHINE_SESSION_COLUMNS]
  const cols = mcols.split(',').map(s => s.trim()).filter((c): c is MachineSessionsColumn => COLS.has(c))
  return cols.length ? cols : [...DEFAULT_MACHINE_SESSION_COLUMNS]
}

export function encodeColumns(cols: MachineSessionsColumn[]): string | undefined {
  const def = DEFAULT_MACHINE_SESSION_COLUMNS.join(',')
  const next = cols.join(',')
  return next === def ? undefined : next
}

/** Arrays support punctuation in values; legacy single-value links still work. */
export function decodeHeaderFilter(value?: string): string[] {
  if (!value) return []
  try {
    const parsed: unknown = JSON.parse(value)
    if (Array.isArray(parsed) && parsed.every(item => typeof item === 'string')) return [...new Set(parsed)]
  } catch { /* single value URL */ }
  return [value]
}

export function encodeHeaderFilter(values: string[]): string | undefined {
  return values.length ? JSON.stringify([...new Set(values)]) : undefined
}
