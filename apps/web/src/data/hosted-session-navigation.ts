import { queryOptions } from "@tanstack/react-query"
import { createHostedMachineReader, MachineReadError, type LocalSession, type MachineInventory, type MachineReader } from "./machine-read"

export const SIDEBAR_SESSION_LIMIT = 3

/** A URL-selected Session may be archived or absent from every recent list. */
export function hostedSessionMetadata(
  tenant: string,
  principal: string,
  nodeId: string,
  sessionId: string,
  revision: number
) {
  return queryOptions({
    queryKey: ['hosted-session-metadata', tenant, principal, nodeId, sessionId, revision],
    queryFn: ({ signal }) => createHostedMachineReader(tenant, nodeId).session(sessionId, signal),
    retry: false,
    staleTime: 30_000,
  })
}

/** One small business page; a cursor is never drained for the Machine sidebar. */
export function hostedRecentSessions(
  tenant: string,
  principal: string,
  nodeId: string,
  revision: number
) {
  return queryOptions({
    queryKey: [
      "hosted-recent-sessions",
      tenant,
      principal,
      nodeId,
      revision,
    ],
    queryFn: ({ signal }) => createHostedMachineReader(tenant, nodeId).sessions(signal, { archived: 'hide', limit: SIDEBAR_SESSION_LIMIT }),
    retry: false,
    staleTime: 30_000,
  })
}

/**
 * A location query includes nested workspaces. Skip rows assigned to another
 * canonical Project, stopping as soon as this location has three matches.
 * The scan cap prevents a broad parent location from draining an entire mirror.
 */
export async function readRecentProjectSessions(
  reader: MachineReader,
  workspacePath: string,
  matches: (session: LocalSession) => boolean,
  signal: AbortSignal,
): Promise<MachineInventory> {
  let first: MachineInventory | undefined
  const rows: LocalSession[] = []
  const ids = new Set<string>()
  const cursors = new Set<string>()
  let cursor: string | undefined
  for (let pageIndex = 0; pageIndex < 20; pageIndex++) {
    const page = await reader.sessions(signal, { archived: 'hide', limit: SIDEBAR_SESSION_LIMIT, workspacePath, ...(cursor ? { cursor } : {}) })
    signal.throwIfAborted()
    if (first && (page.snapshotId !== first.snapshotId || page.asOf !== first.asOf || page.sourceComplete !== first.sourceComplete || page.inventoryStale !== first.inventoryStale || page.transportTruncated !== first.transportTruncated || page.snapshotRows !== first.snapshotRows)) {
      throw new MachineReadError('invalid-response', 'Inventory snapshot changed')
    }
    first ??= page
    for (const session of page.sessions) {
      if (ids.has(session.sessionId)) throw new MachineReadError('invalid-response', 'Duplicate session')
      ids.add(session.sessionId)
      if (!session.archived && matches(session)) rows.push(session)
    }
    if (rows.length >= SIDEBAR_SESSION_LIMIT || !page.nextCursor) return { ...first, sessions: rows.slice(0, SIDEBAR_SESSION_LIMIT), nextCursor: page.nextCursor }
    if (cursors.has(page.nextCursor)) throw new MachineReadError('invalid-response', 'Invalid inventory cursor')
    cursors.add(page.nextCursor)
    cursor = page.nextCursor
  }
  throw new MachineReadError('unsupported', 'Project summary scan limit reached')
}
