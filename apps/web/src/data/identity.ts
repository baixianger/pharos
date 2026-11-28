/** Cookie-backed Server identity. All endpoints are relative to this origin. */
export type IdentityPrincipal = { id: string }
export type Tenant = { tenantId: string; orgId: string }
export type Identity = { principal: IdentityPrincipal; tenants: Tenant[] }
export type IdentityDisplay = { name: string; email: string; organizations: { id: string; name: string; slug: string }[] }
export type IdentityErrorKind =
  | "unauthorized"
  | "forbidden"
  | "unavailable"
  | "invalid-response"
  | "offline"
  | "request-failed"
export class IdentityError extends Error {
  readonly kind: IdentityErrorKind
  readonly status?: number
  constructor(kind: IdentityErrorKind, message: string, status?: number) {
    super(message)
    this.name = "IdentityError"
    this.kind = kind
    this.status = status
  }
}
function record(value: unknown): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value))
    throw new IdentityError("invalid-response", "Invalid identity response")
  return value as Record<string, unknown>
}
function id(value: unknown): string {
  if (typeof value !== "string" || !value.trim())
    throw new IdentityError("invalid-response", "Invalid identity response")
  return value
}
function tenant(value: unknown): Tenant {
  const v = record(value)
  return { tenantId: id(v.tenantId), orgId: id(v.orgId) }
}
export function createIdentityClient(fetcher: typeof fetch = globalThis.fetch) {
  async function request(
    path: string,
    method: "GET" | "POST",
    signal?: AbortSignal,
    body?: object
  ): Promise<Response> {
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
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify(body),
            }),
      })
    } catch (error) {
      if (signal?.aborted) throw error
      throw new IdentityError(
        "offline",
        "Identity service could not be reached"
      )
    }
    if (!response.ok) {
      if (response.status === 401)
        throw new IdentityError("unauthorized", "Authentication required", 401)
      if (response.status === 403)
        throw new IdentityError("forbidden", "Access denied", 403)
      if (response.status === 503)
        throw new IdentityError(
          "unavailable",
          "Identity service unavailable",
          503
        )
      throw new IdentityError(
        "request-failed",
        "Identity request failed",
        response.status
      )
    }
    return response
  }
  async function json(
    response: Response,
    signal?: AbortSignal
  ): Promise<unknown> {
    try {
      return await response.json()
    } catch (error) {
      if (signal?.aborted) throw error
      throw new IdentityError("invalid-response", "Invalid identity response")
    }
  }
  async function loadIdentity(signal?: AbortSignal): Promise<Identity> {
    const principal = {
      id: id(
        record(await json(await request("/api/v1/me", "GET", signal), signal))
          .id
      ),
    }
    const data = record(
      await json(await request("/api/v1/tenants", "GET", signal), signal)
    )
    if (!Array.isArray(data.tenants))
      throw new IdentityError("invalid-response", "Invalid identity response")
    return { principal, tenants: data.tenants.map(tenant) }
  }
  return {
    async getDisplayMetadata(principalId: string, allowedOrgIds: string[], signal?: AbortSignal): Promise<IdentityDisplay> {
      const session = record(await json(await request("/auth/get-session", "GET", signal), signal))
      const user = record(session.user)
      if (id(user.id) !== principalId) throw new IdentityError("invalid-response", "Identity changed during lookup")
      const name = id(user.name), email = id(user.email)
      const raw = await json(await request("/auth/organization/list", "GET", signal), signal)
      if (!Array.isArray(raw)) throw new IdentityError("invalid-response", "Invalid organization response")
      const allowed = new Set(allowedOrgIds)
      const organizations = raw.map(value => { const org = record(value); return { id: id(org.id), name: id(org.name), slug: id(org.slug) } }).filter(org => allowed.has(org.id))
      return { name, email, organizations }
    },
    async signIn(
      input: { email: string; password: string },
      signal?: AbortSignal
    ): Promise<Identity> {
      await request("/auth/sign-in/email", "POST", signal, {
        email: input.email,
        password: input.password,
      })
      return loadIdentity(signal)
    },
    async signUp(
      input: { email: string; password: string; name: string },
      signal?: AbortSignal
    ): Promise<Identity> {
      await request("/auth/sign-up/email", "POST", signal, {
        email: input.email,
        password: input.password,
        name: input.name,
      })
      return loadIdentity(signal)
    },
    async refresh(signal?: AbortSignal): Promise<Identity> {
      await request("/auth/get-session", "GET", signal)
      return loadIdentity(signal)
    },
    async signOut(signal?: AbortSignal): Promise<void> {
      await request("/auth/sign-out", "POST", signal)
    },
    async getTenant(tenantId: string, signal?: AbortSignal): Promise<Tenant> {
      if (!tenantId.trim() || tenantId === "." || tenantId === "..")
        throw new IdentityError("invalid-response", "Invalid tenant ID")
      const result = tenant(
        await json(
          await request(
            `/api/v1/tenants/${encodeURIComponent(tenantId)}`,
            "GET",
            signal
          ),
          signal
        )
      )
      if (result.tenantId !== tenantId)
        throw new IdentityError("invalid-response", "Invalid identity response")
      return result
    },
  }
}
