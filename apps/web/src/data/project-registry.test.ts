import { describe, expect, it, vi } from "vitest"
import { createProjectRegistryClient } from "./project-registry"
const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
const location = { nodeId: "mac-a", path: "/work/a/../a" }
const row = { projectId: "p-1", name: "Project", locations: [location] }
describe("tenant Project registry", () => {
  it("reads the selected tenant using same-origin cookie options", async () => {
    const fetcher = vi
      .fn<typeof fetch>()
      .mockResolvedValue(json({ projects: [row] }))
    const signal = new AbortController().signal
    expect(
      await createProjectRegistryClient(fetcher).listProjects(
        "tenant/a",
        signal
      )
    ).toEqual([row])
    expect(fetcher.mock.calls[0]).toEqual([
      "/api/v1/tenants/tenant%2Fa/projects",
      expect.objectContaining({
        method: "GET",
        credentials: "include",
        cache: "no-store",
        redirect: "error",
        signal,
      }),
    ])
  })
  it("sends the exact create intent and supplied idempotency key", async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValue(json(row, 201))
    expect(
      await createProjectRegistryClient(fetcher).createProject(
        "t",
        { name: "Project", location },
        "intent-1"
      )
    ).toEqual(row)
    expect(fetcher).toHaveBeenCalledWith(
      "/api/v1/tenants/t/projects",
      expect.objectContaining({
        method: "POST",
        credentials: "include",
        headers: {
          "Content-Type": "application/json",
          "Idempotency-Key": "intent-1",
        },
        body: JSON.stringify({
          name: "Project",
          location: { hostId: location.nodeId, path: location.path },
        }),
      })
    )
  })
  it.each([
    ["locationConflict", "location-conflict"],
    ["idempotencyConflict", "idempotency-conflict"],
  ] as const)(
    "surfaces %s without retrying or changing the key",
    async (code, kind) => {
      const fetcher = vi
        .fn<typeof fetch>()
        .mockResolvedValue(
          json({ error: { code, message: "untrusted secret" } }, 409)
        )
      const result = createProjectRegistryClient(fetcher).createProject(
        "t",
        { name: "Project", location },
        "same-key"
      )
      await expect(result).rejects.toMatchObject({ kind, status: 409 })
      await expect(result).rejects.not.toThrow("untrusted secret")
      expect(fetcher).toHaveBeenCalledTimes(1)
      expect(fetcher.mock.calls[0][1]?.headers).toEqual({
        "Content-Type": "application/json",
        "Idempotency-Key": "same-key",
      })
    }
  )
  it("uses both IDs on attach and rejects a different returned Project", async () => {
    const fetcher = vi
      .fn<typeof fetch>()
      .mockResolvedValue(json({ ...row, projectId: "other" }))
    await expect(
      createProjectRegistryClient(fetcher).attachLocation(
        "tenant",
        "p/1",
        location
      )
    ).rejects.toMatchObject({ kind: "invalid-response" })
    expect(fetcher).toHaveBeenCalledWith(
      "/api/v1/tenants/tenant/projects/p%2F1/locations",
      expect.objectContaining({
        method: "PUT",
        body: JSON.stringify({ hostId: location.nodeId, path: location.path }),
      })
    )
  })
  it.each([
    [401, "unauthorized"],
    [403, "forbidden"],
    [503, "unavailable"],
    [409, "request-failed"],
  ] as const)(
    "safely classifies HTTP %i with malformed error body",
    async (status, kind) => {
      const fetcher = vi
        .fn<typeof fetch>()
        .mockResolvedValue(new Response("<html>secret</html>", { status }))
      const result = createProjectRegistryClient(fetcher).listProjects("t")
      await expect(result).rejects.toMatchObject({ kind, status })
      await expect(result).rejects.not.toThrow(/secret|html/)
    }
  )
  it("rejects malformed success bodies and wrong success status", async () => {
    const fetcher = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(
        json({
          projects: [{ ...row, locations: [{ nodeId: "", path: "/x" }] }],
        })
      )
      .mockResolvedValueOnce(json(row, 200))
    const client = createProjectRegistryClient(fetcher)
    await expect(client.listProjects("t")).rejects.toMatchObject({
      kind: "invalid-response",
    })
    await expect(
      client.createProject("t", { name: "Project", location }, "key")
    ).rejects.toMatchObject({ kind: "invalid-response" })
  })
  it("propagates cancellation and never invents an idempotency key", async () => {
    const controller = new AbortController()
    controller.abort()
    const aborted = new DOMException("aborted", "AbortError")
    const fetcher = vi.fn<typeof fetch>().mockRejectedValue(aborted)
    const client = createProjectRegistryClient(fetcher)
    await expect(client.listProjects("t", controller.signal)).rejects.toBe(
      aborted
    )
    await expect(
      client.createProject("t", { name: "Project", location }, " ")
    ).rejects.toMatchObject({ kind: "request-failed" })
    expect(fetcher).toHaveBeenCalledTimes(1)
  })
})
