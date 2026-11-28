import { describe, expect, it, vi } from "vitest"
import { createIdentityClient } from "./identity"

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  })
const principal = { id: "person", ignoredToken: "must-not-return" }
const tenants = {
  tenants: [{ tenantId: "tenant", orgId: "org", ignored: "value" }],
}

describe("cookie identity client", () => {
  it("discards auth response and derives identity solely from server reads", async () => {
    const authResponse = json({ token: "secret", user: { id: "forged" } })
    const readBody = vi.spyOn(authResponse, "json")
    const fetcher = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(authResponse)
      .mockResolvedValueOnce(json(principal))
      .mockResolvedValueOnce(json(tenants))
    const controller = new AbortController()
    const result = await createIdentityClient(fetcher).signIn(
      { email: "person@example.test", password: "password" },
      controller.signal
    )
    expect(result).toEqual({
      principal: { id: "person" },
      tenants: [{ tenantId: "tenant", orgId: "org" }],
    })
    expect(readBody).not.toHaveBeenCalled()
    expect(fetcher.mock.calls.map(([path]) => path)).toEqual([
      "/auth/sign-in/email",
      "/api/v1/me",
      "/api/v1/tenants",
    ])
    for (const [, options] of fetcher.mock.calls)
      expect(options).toMatchObject({
        credentials: "include",
        cache: "no-store",
        redirect: "error",
        signal: controller.signal,
      })
    expect(fetcher.mock.calls[0][1]?.body).toBe(
      JSON.stringify({ email: "person@example.test", password: "password" })
    )
  })
  it("does not persist credentials or response data in browser storage", async () => {
    const write = vi.fn()
    vi.stubGlobal("localStorage", { setItem: write })
    vi.stubGlobal("sessionStorage", { setItem: write })
    try {
      const fetcher = vi
        .fn<typeof fetch>()
        .mockResolvedValueOnce(json({ token: "secret" }))
        .mockResolvedValueOnce(json(principal))
        .mockResolvedValueOnce(json(tenants))
      await createIdentityClient(fetcher).signIn({ email: "a", password: "b" })
      expect(write).not.toHaveBeenCalled()
    } finally {
      vi.unstubAllGlobals()
    }
  })
  it("signs up using explicit fields, then reads actual principal and tenants", async () => {
    const fetcher = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(json({ token: "secret" }))
      .mockResolvedValueOnce(json(principal))
      .mockResolvedValueOnce(json(tenants))
    await createIdentityClient(fetcher).signUp({
      email: "a",
      password: "b",
      name: "c",
    })
    expect(fetcher.mock.calls[0][0]).toBe("/auth/sign-up/email")
    expect(fetcher.mock.calls[0][1]?.body).toBe(
      JSON.stringify({ email: "a", password: "b", name: "c" })
    )
  })
  it("refreshes using cookie and me/tenants and signs out without exposing bodies", async () => {
    const fetcher = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(json({ token: "secret" }))
      .mockResolvedValueOnce(json(principal))
      .mockResolvedValueOnce(json(tenants))
      .mockResolvedValueOnce(json({ token: "secret" }))
    const client = createIdentityClient(fetcher)
    expect((await client.refresh()).principal.id).toBe("person")
    expect(await client.signOut()).toBeUndefined()
    expect(fetcher.mock.calls.map(([path]) => path)).toEqual([
      "/auth/get-session",
      "/api/v1/me",
      "/api/v1/tenants",
      "/auth/sign-out",
    ])
    expect(fetcher.mock.calls[3][1]).toMatchObject({
      method: "POST",
      credentials: "include",
      cache: "no-store",
    })
  })
  it("checks tenant response identity and URL-encodes the ID", async () => {
    const fetcher = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(json({ tenantId: "wrong", orgId: "org" }))
    await expect(
      createIdentityClient(fetcher).getTenant("a/b")
    ).rejects.toMatchObject({ kind: "invalid-response" })
    expect(fetcher.mock.calls[0][0]).toBe("/api/v1/tenants/a%2Fb")
  })
  it.each([
    [401, "unauthorized"],
    [403, "forbidden"],
    [503, "unavailable"],
    [400, "request-failed"],
  ] as const)(
    "maps %i errors without exposing untrusted text",
    async (status, kind) => {
      const fetcher = vi
        .fn<typeof fetch>()
        .mockResolvedValue(
          new Response("<html>secret password token</html>", { status })
        )
      const result = createIdentityClient(fetcher).refresh()
      await expect(result).rejects.toMatchObject({ kind, status })
      await expect(result).rejects.not.toThrow(/secret|password|token|html/i)
    }
  )
  it("rejects malformed principal and tenant fields", async () => {
    const client = createIdentityClient(
      vi
        .fn<typeof fetch>()
        .mockResolvedValueOnce(json(null))
        .mockResolvedValueOnce(json({ id: " " }))
    )
    await expect(client.refresh()).rejects.toMatchObject({
      kind: "invalid-response",
    })
    const other = createIdentityClient(
      vi
        .fn<typeof fetch>()
        .mockResolvedValueOnce(json(null))
        .mockResolvedValueOnce(json(principal))
        .mockResolvedValueOnce(json({ tenants: [{ tenantId: "x", orgId: 7 }] }))
    )
    await expect(other.refresh()).rejects.toMatchObject({
      kind: "invalid-response",
    })
  })
  it("propagates cancellation and classifies network failure", async () => {
    const controller = new AbortController()
    controller.abort()
    const aborted = new DOMException("aborted", "AbortError")
    await expect(
      createIdentityClient(
        vi.fn<typeof fetch>().mockRejectedValue(aborted)
      ).refresh(controller.signal)
    ).rejects.toBe(aborted)
    await expect(
      createIdentityClient(
        vi.fn<typeof fetch>().mockRejectedValue(new TypeError("network"))
      ).refresh()
    ).rejects.toMatchObject({ kind: "offline" })
  })
})

describe('display metadata', () => {
  it('uses only matching user and authorized organization fields', async () => {
    const fetcher = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(json({ user: { id: 'person', name: 'Ada', email: 'ada@example.test' }, session: { token: 'discard' } }))
      .mockResolvedValueOnce(json([{ id: 'org', name: 'Personal', slug: 'personal', extra: 'discard' }, { id: 'other', name: 'Other', slug: 'other' }]))
    expect(await createIdentityClient(fetcher).getDisplayMetadata('person', ['org'])).toEqual({ name: 'Ada', email: 'ada@example.test', organizations: [{ id: 'org', name: 'Personal', slug: 'personal' }] })
    expect(fetcher.mock.calls.map(([path]) => path)).toEqual(['/auth/get-session', '/auth/organization/list'])
  })
  it('rejects a session whose user differs from the authorized principal', async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValueOnce(json({ user: { id: 'other', name: 'Other', email: 'other@example.test' } }))
    await expect(createIdentityClient(fetcher).getDisplayMetadata('person', ['org'])).rejects.toMatchObject({ kind: 'invalid-response' })
    expect(fetcher).toHaveBeenCalledTimes(1)
  })
})
