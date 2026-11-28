import { createIdentityClient } from "./identity"
import {
  createHostedDirectoryClient,
  type DirectoryNode,
} from "./hosted-directory"
import {
  createOwnerMachineReader,
  MachineReadError,
  type MachineReader,
  type OwnerConnection,
} from "./machine-read"

export type MachineScope = {
  principal: string
  tenant: string
  node: DirectoryNode
  connection: OwnerConnection
}
const object = (v: unknown): Record<string, unknown> => {
  if (!v || typeof v !== "object" || Array.isArray(v))
    throw new MachineReadError("invalid-response", "Invalid owner response")
  return v as Record<string, unknown>
}
const denied = () =>
  new MachineReadError("forbidden", "Machine access unavailable")
/** Every check is fresh: a Node owner's device credential is not the browser user's Server authorization. */
export async function verifyMachineVisibility(
  scope: MachineScope,
  signal: AbortSignal,
  fetcher: typeof fetch = fetch
) {
  const { principal, tenant, node, connection } = scope
  if (
    !principal ||
    !tenant ||
    node.ownerPrincipalId !== principal ||
    connection.principalId !== principal
  )
    throw denied()
  const identity = createIdentityClient(fetcher),
    directory = createHostedDirectoryClient(fetcher)
  const check = (value: Awaited<ReturnType<typeof identity.refresh>>) =>
    value.principal.id === principal &&
    value.tenants.some((t) => t.tenantId === tenant)
  if (!check(await identity.refresh(signal)) || signal.aborted) throw denied()
  const nodes = await directory.nodes(tenant, signal)
  const matching = nodes.filter(
    (n) => n.nodeId === node.nodeId && n.ownerPrincipalId === principal
  )
  if (
    matching.length !== 1 ||
    signal.aborted ||
    !check(await identity.refresh(signal)) ||
    signal.aborted
  )
    throw denied()
}
/** Never send a directory-derived destination: Server origin is the current verified browser origin. */
export async function resolveOwnerDirectoryMachine(
  scope: MachineScope,
  signal: AbortSignal,
  fetcher: typeof fetch = fetch
): Promise<string> {
  createOwnerMachineReader(scope.connection, fetcher)
  const origin = window.location.origin
  if (
    !["http:", "https:"].includes(window.location.protocol) ||
    origin === "null"
  )
    throw denied()
  const timeout = new AbortController(),
    timer = setTimeout(() => timeout.abort(), 15000)
  const combined = AbortSignal.any([signal, timeout.signal])
  const request = async (path: string, init: RequestInit) => {
    let r: Response
    try {
      r = await fetcher(
        `${scope.connection.endpoint.replace(/\/$/, "")}${path}`,
        {
          ...init,
          signal: combined,
          credentials: "omit",
          cache: "no-store",
          redirect: "error",
          headers: {
            Authorization: `Bearer ${scope.connection.bearerToken}`,
            ...init.headers,
          },
        }
      )
    } catch (e) {
      if (signal.aborted) throw e
      throw new MachineReadError("offline", "Owner could not be reached")
    }
    if (!r.ok)
      throw new MachineReadError(
        r.status === 401
          ? "unauthorized"
          : r.status === 403
            ? "forbidden"
            : r.status === 503
              ? "offline"
              : "http",
        `HTTP ${r.status}`
      )
    try {
      return object(await r.json())
    } catch {
      throw new MachineReadError("invalid-response", "Invalid owner response")
    }
  }
  try {
    await verifyMachineVisibility(scope, combined, fetcher)
    if (combined.aborted) throw denied()
    const result = await request("/api/v1/node/directory/resolve-node", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        serverOrigin: origin,
        tenantId: scope.tenant,
        serverNodeId: scope.node.nodeId,
      }),
    })
    if (
      Object.keys(result).length !== 1 ||
      typeof result.localNodeId !== "string" ||
      !result.localNodeId.trim() ||
      result.localNodeId !== scope.connection.hostId
    )
      throw denied()
    await verifyMachineVisibility(scope, combined, fetcher)
    if (combined.aborted) throw denied()
    const hosts = (await request("/api/v1/hosts", { method: "GET" })).hosts
    if (!Array.isArray(hosts)) throw denied()
    const rows = hosts.map(object),
      local = rows.filter((h) => h.isThisHost === true),
      same = rows.filter((h) => h.hostId === result.localNodeId)
    if (
      local.length !== 1 ||
      same.length !== 1 ||
      local[0] !== same[0] ||
      combined.aborted
    )
      throw denied()
    await verifyMachineVisibility(scope, combined, fetcher)
    if (combined.aborted) throw denied()
    return result.localNodeId
  } finally {
    clearTimeout(timer)
  }
}
/** Revalidate before and after each owner read. Revocation aborts other in-flight reads. */
export function createGuardedMachineReader(
  scope: MachineScope,
  onAccessLost: () => void,
  fetcher: typeof fetch = fetch
) {
  const lifetime = new AbortController()
  const owner = createOwnerMachineReader(scope.connection, fetcher)
  let lost = false
  const lose = () => {
    if (!lost) {
      lost = true
      lifetime.abort()
      onAccessLost()
    }
  }
  const guarded = async <T>(
    signal: AbortSignal | undefined,
    read: (signal: AbortSignal) => Promise<T>
  ): Promise<T> => {
    const timeout = new AbortController(),
      timer = setTimeout(() => timeout.abort(), 15000)
    const combined = AbortSignal.any([
      ...(signal ? [signal] : []),
      lifetime.signal,
      timeout.signal,
    ])
    try {
      try {
        await verifyMachineVisibility(scope, combined, fetcher)
      } catch (e) {
        if (!signal?.aborted) lose()
        throw e
      }
      if (combined.aborted) throw denied()
      let result: T
      try {
        result = await read(combined)
      } catch (e) {
        if (
          !signal?.aborted &&
          (timeout.signal.aborted ||
            (e instanceof MachineReadError &&
              (e.kind === "unauthorized" || e.kind === "forbidden")))
        )
          lose()
        throw e
      }
      try {
        await verifyMachineVisibility(scope, combined, fetcher)
      } catch (e) {
        if (!signal?.aborted) lose()
        throw e
      }
      if (combined.aborted) throw denied()
      return result
    } finally {
      clearTimeout(timer)
    }
  }
  const reader: MachineReader = {
    scopeKey: JSON.stringify([
      scope.principal,
      scope.tenant,
      scope.node.nodeId,
      scope.connection.hostId,
      scope.connection.authorizationRevision,
    ]),
    hostId: owner.hostId,
    usage: (refresh, signal) => guarded(signal, (s) => owner.usage(refresh, s)),
    sessions: (signal, query) =>
      guarded(signal, (s) => owner.sessions(s, query)),
  }
  return {
    reader,
    authorize: (signal: AbortSignal) => guarded(signal, async () => true),
    close: () => lifetime.abort(),
  }
}
