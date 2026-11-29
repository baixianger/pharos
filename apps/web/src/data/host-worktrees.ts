import type { OwnerConnection } from '@/data/machine-read'

export type HostWorktree = {
  path: string
  branch?: string
  commit?: string
  linked: boolean
  baseCommit?: string
  repositoryRoot?: string
}

export class HostWorktreeError extends Error {
  readonly kind: 'unauthorized' | 'forbidden' | 'offline' | 'invalid-response' | 'http'
  readonly status?: number

  constructor(kind: HostWorktreeError['kind'], message: string, status?: number) {
    super(message)
    this.name = 'HostWorktreeError'
    this.kind = kind
    this.status = status
  }
}

const invalid = (): never => {
  throw new HostWorktreeError('invalid-response', 'Invalid worktree response')
}

function object(value: unknown): Record<string, unknown> {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return invalid()
  return value as Record<string, unknown>
}

function text(value: unknown): string {
  if (typeof value !== 'string' || !value.trim()) return invalid()
  return value
}

function optionalText(value: unknown): string | undefined {
  return value == null ? undefined : text(value)
}

function booleanValue(value: unknown): boolean {
  if (typeof value !== 'boolean') return invalid()
  return value
}

function parseWorktree(value: unknown): HostWorktree {
  const raw = object(value)
  return {
    path: text(raw.path),
    branch: optionalText(raw.branch),
    commit: optionalText(raw.commit),
    linked: booleanValue(raw.linked),
    baseCommit: optionalText(raw.baseCommit),
    repositoryRoot: optionalText(raw.repositoryRoot),
  }
}

export function createHostWorktreeClient(fetcher: typeof fetch = fetch) {
  return {
    async list(connection: OwnerConnection, signal?: AbortSignal, repoPath?: string): Promise<HostWorktree[]> {
      let base: URL
      try {
        base = new URL(connection.endpoint)
      } catch {
        return invalid()
      }
      const url = new URL(`${base.href.replace(/\/$/, '')}/api/v1/hosts/${encodeURIComponent(connection.nodeId)}/worktrees`)
      if (repoPath?.trim()) url.searchParams.set('repoPath', repoPath)
      let response: Response
      try {
        response = await fetcher(url.toString(), {
          method: 'GET',
          headers: { Authorization: `Bearer ${connection.bearerToken}` },
          credentials: 'omit',
          cache: 'no-store',
          redirect: 'error',
          signal,
        })
      } catch (error) {
        if (signal?.aborted) throw error
        throw new HostWorktreeError('offline', 'Worktree discovery unavailable')
      }
      if (!response.ok) {
        if (response.status === 401) throw new HostWorktreeError('unauthorized', 'Authentication required', 401)
        if (response.status === 403) throw new HostWorktreeError('forbidden', 'Access denied', 403)
        throw new HostWorktreeError('http', `HTTP ${response.status}`, response.status)
      }
      let payload: unknown
      try {
        payload = await response.json()
      } catch (error) {
        if (signal?.aborted) throw error
        return invalid()
      }
      if (Array.isArray(payload)) return payload.map(parseWorktree)
      const wrapped = object(payload)
      if (!Array.isArray(wrapped.worktrees)) return invalid()
      return wrapped.worktrees.map(parseWorktree)
    },
  }
}
