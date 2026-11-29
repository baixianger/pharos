/** Tenant-scoped cookie API; tenantId selects a resource and does not grant access. */
/** Location host is always an enrolled `nodeId` (Server wire still names the field hostId). */
export type TenantProjectLocation = { nodeId: string; path: string }
export type TenantProject = {
  projectId: string
  name: string
  locations: TenantProjectLocation[]
}
export type ProjectRegistryErrorKind =
  | "unauthorized"
  | "forbidden"
  | "unavailable"
  | "invalid-response"
  | "offline"
  | "request-failed"
  | "location-conflict"
  | "idempotency-conflict"
export class ProjectRegistryError extends Error {
  readonly kind: ProjectRegistryErrorKind
  readonly status?: number
  constructor(
    kind: ProjectRegistryErrorKind,
    message: string,
    status?: number
  ) {
    super(message)
    this.name = "ProjectRegistryError"
    this.kind = kind
    this.status = status
  }
}
function invalid(): never {
  throw new ProjectRegistryError("invalid-response", "Invalid Project response")
}
function record(value: unknown): Record<string, unknown> {
  if (value === null || typeof value !== "object" || Array.isArray(value))
    return invalid()
  return value as Record<string, unknown>
}
function nonblank(value: unknown): string {
  if (typeof value !== "string" || !value.trim()) return invalid()
  return value
}
function location(value: unknown): TenantProjectLocation {
  const v = record(value)
  return { nodeId: nonblank(v.nodeId ?? v.hostId), path: nonblank(v.path) }
}
function project(value: unknown): TenantProject {
  const v = record(value)
  if (!Array.isArray(v.locations)) return invalid()
  return {
    projectId: nonblank(v.projectId),
    name: nonblank(v.name),
    locations: v.locations.map(location),
  }
}
function segment(value: string): string {
  if (!value.trim() || value === "." || value === "..")
    throw new ProjectRegistryError("request-failed", "Invalid resource ID")
  return encodeURIComponent(value)
}
export function createProjectRegistryClient(
  fetcher: typeof fetch = globalThis.fetch
) {
  async function request(
    path: string,
    method: "GET" | "POST" | "PUT",
    expectedStatus: number,
    signal?: AbortSignal,
    body?: object,
    key?: string
  ): Promise<unknown> {
    let response: Response
    try {
      response = await fetcher(path, {
        method,
        signal,
        credentials: "include",
        cache: "no-store",
        redirect: "error",
        ...(body === undefined
          ? {}
          : {
              headers: {
                "Content-Type": "application/json",
                ...(key === undefined ? {} : { "Idempotency-Key": key }),
              },
              body: JSON.stringify(body),
            }),
      })
    } catch (error) {
      if (signal?.aborted) throw error
      throw new ProjectRegistryError(
        "offline",
        "Project service could not be reached"
      )
    }
    if (!response.ok) {
      if (response.status === 401)
        throw new ProjectRegistryError(
          "unauthorized",
          "Authentication required",
          401
        )
      if (response.status === 403)
        throw new ProjectRegistryError("forbidden", "Access denied", 403)
      if (response.status === 503)
        throw new ProjectRegistryError(
          "unavailable",
          "Project service unavailable",
          503
        )
      if (response.status === 409) {
        let code: unknown
        try {
          code = record(record(await response.json()).error).code
        } catch (error) {
          if (signal?.aborted) throw error
          /* unknown error envelope */
        }
        if (code === "locationConflict")
          throw new ProjectRegistryError(
            "location-conflict",
            "Location already belongs to another Project",
            409
          )
        if (code === "idempotencyConflict")
          throw new ProjectRegistryError(
            "idempotency-conflict",
            "Idempotency key was used for another request",
            409
          )
      }
      throw new ProjectRegistryError(
        "request-failed",
        "Project request failed",
        response.status
      )
    }
    if (response.status !== expectedStatus) return invalid()
    try {
      return await response.json()
    } catch (error) {
      if (signal?.aborted) throw error
      return invalid()
    }
  }
  return {
    async listProjects(
      tenantId: string,
      signal?: AbortSignal
    ): Promise<TenantProject[]> {
      const data = record(
        await request(
          `/api/v1/tenants/${segment(tenantId)}/projects`,
          "GET",
          200,
          signal
        )
      )
      if (!Array.isArray(data.projects)) return invalid()
      return data.projects.map(project)
    },
    async createProject(
      tenantId: string,
      input: { name: string; location: TenantProjectLocation },
      idempotencyKey: string,
      signal?: AbortSignal
    ): Promise<TenantProject> {
      if (!idempotencyKey.trim())
        throw new ProjectRegistryError(
          "request-failed",
          "Idempotency key is required"
        )
      return project(
        await request(
          `/api/v1/tenants/${segment(tenantId)}/projects`,
          "POST",
          201,
          signal,
          {
            name: input.name,
            location: {
              hostId: input.location.nodeId,
              path: input.location.path,
            },
          },
          idempotencyKey
        )
      )
    },
    async attachLocation(
      tenantId: string,
      projectId: string,
      input: TenantProjectLocation,
      signal?: AbortSignal
    ): Promise<TenantProject> {
      const result = project(
        await request(
          `/api/v1/tenants/${segment(tenantId)}/projects/${segment(projectId)}/locations`,
          "PUT",
          200,
          signal,
          { hostId: input.nodeId, path: input.path }
        )
      )
      if (result.projectId !== projectId) return invalid()
      return result
    },
  }
}
