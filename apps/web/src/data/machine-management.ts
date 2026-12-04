export class MachineManagementError extends Error {
  readonly status?: number
  constructor(status?: number) {
    super(
      status
        ? `Machine removal failed (${status})`
        : "Machine removal unconfirmed"
    )
    this.status = status
  }
}

/** Revoke the current owner's device credential. Never touches local files. */
export async function removeMachine(
  tenant: string,
  nodeId: string,
  signal?: AbortSignal,
  fetcher: typeof fetch = globalThis.fetch
): Promise<void> {
  if ([tenant, nodeId].some((id) => !id.trim() || id === "." || id === ".."))
    throw new MachineManagementError()
  let response: Response
  try {
    response = await fetcher(
      `/api/v1/tenants/${encodeURIComponent(tenant)}/nodes/${encodeURIComponent(nodeId)}`,
      {
        method: "DELETE",
        credentials: "include",
        cache: "no-store",
        redirect: "error",
        signal,
      }
    )
  } catch {
    throw new MachineManagementError()
  }
  if (!response.ok) throw new MachineManagementError(response.status)
  try {
    const result = await response.json()
    if (result?.revoked !== true) throw new Error()
  } catch {
    throw new MachineManagementError()
  }
}
