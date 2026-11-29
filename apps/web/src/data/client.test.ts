import { describe, expect, it, vi } from "vitest"
import { ApiError, createPharosClient, queryKeys } from "./client"

const scope = {
  server: "https://server.example",
  tenant: "tenant-a",
  principal: "principal-a",
}
const json = (value: unknown, status = 200) =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json" },
  })
const clientWith = (handler: typeof fetch) =>
  createPharosClient({ ...scope, fetch: handler })

describe("read-only Pharos client", () => {
  it("reads registered projects without changing machine-specific paths", async () => {
    const locations = [
      { nodeId: "mini", path: "/Users/a/source" },
      { nodeId: "pro", path: "/Volumes/data/source/../source" },
    ]
    const fetcher = vi.fn<typeof fetch>().mockResolvedValue(
      json([
        {
          projectId: "p-1",
          locations,
          projectPath: "/Users/a/source",
          name: "Source",
          trackedDevices: ["mini", "pro"],
          activeSessionsCount: 2,
          relatedSessionIds: ["same-id"],
        },
      ])
    )
    const result = await clientWith(fetcher).listProjects()
    expect(fetcher.mock.calls[0][0]).toBe(
      "https://server.example/api/v1/projects"
    )
    expect(result[0].projectId).toBe("p-1")
    expect(result[0].locations).toEqual(locations)
    expect(result[0].relatedSessionIds).toEqual(["same-id"])
    expect(queryKeys(scope).projects()).not.toEqual(
      queryKeys({ ...scope, tenant: "other" }).projects()
    )
  })
  it("preserves an old projection without inventing a project ID or locations", async () => {
    const client = clientWith(
      vi.fn<typeof fetch>().mockResolvedValue(
        json([
          {
            projectPath: "/work/demo",
            name: "demo",
            trackedDevices: ["host"],
            activeSessionsCount: 0,
          },
        ])
      )
    )
    const [result] = await client.listProjects()
    expect(result.projectId).toBeUndefined()
    expect(result.locations).toEqual([])
  })
  it("rejects malformed project locations", async () => {
    const client = clientWith(
      vi.fn<typeof fetch>().mockResolvedValue(
        json([
          {
            projectId: "p",
            locations: [{ nodeId: "host", path: 4 }],
            projectPath: "/work",
            name: "x",
            trackedDevices: [],
            activeSessionsCount: 0,
          },
        ])
      )
    )
    await expect(client.listProjects()).rejects.toMatchObject({
      kind: "invalid-response",
    })
  })
  it("propagates a project endpoint failure with no fallback request", async () => {
    const fetcher = vi
      .fn<typeof fetch>()
      .mockResolvedValue(
        json({ error: { code: "denied", message: "denied" } }, 403)
      )
    await expect(clientWith(fetcher).listProjects()).rejects.toMatchObject({
      kind: "forbidden",
      status: 403,
    })
    expect(fetcher).toHaveBeenCalledTimes(1)
  })
  it("retains a machine session workspace path verbatim", async () => {
    const client = clientWith(
      vi.fn<typeof fetch>().mockResolvedValue(
        json({
          machineId: "mini",
          inventoryStale: false,
          sessions: [
            {
              sessionId: "s",
              machineId: "mini",
              agentType: "codex",
              workspacePath: "/work/a/../a",
              title: "A",
              status: "idle",
              updatedAt: "now",
            },
          ],
        })
      )
    )
    expect(
      (await client.listMachineSessions("mini")).sessions[0].workspacePath
    ).toBe("/work/a/../a")
  })
  it("rejects a malformed session workspace path", async () => {
    const client = clientWith(
      vi.fn<typeof fetch>().mockResolvedValue(
        json({
          machineId: "mini",
          inventoryStale: false,
          sessions: [
            {
              sessionId: "s",
              machineId: "mini",
              agentType: "codex",
              workspacePath: 123,
              title: "A",
              status: "idle",
              updatedAt: "now",
            },
          ],
        })
      )
    )
    await expect(client.listMachineSessions("mini")).rejects.toMatchObject({
      kind: "invalid-response",
    })
  })
  it("rejects blank project identity and location components", async () => {
    const base = {
      projectId: "p",
      locations: [{ nodeId: "host", path: "/x" }],
      projectPath: "/x",
      name: "x",
      trackedDevices: [],
      activeSessionsCount: 0,
    }
    for (const row of [
      { ...base, projectId: "  " },
      { ...base, locations: [{ nodeId: " ", path: "/x" }] },
      { ...base, locations: [{ nodeId: "host", path: " " }] },
    ]) {
      const client = clientWith(
        vi.fn<typeof fetch>().mockResolvedValue(json([row]))
      )
      await expect(client.listProjects()).rejects.toMatchObject({
        kind: "invalid-response",
      })
    }
  })
  it("accepts multiple distinct checkout paths on one host", async () => {
    const locations = [
      { nodeId: "h", path: "/one" },
      { nodeId: "h", path: "/two" },
    ]
    const client = clientWith(
      vi.fn<typeof fetch>().mockResolvedValue(
        json([
          {
            projectId: "p",
            locations,
            projectPath: "/one",
            name: "x",
            trackedDevices: ["h"],
            activeSessionsCount: 0,
          },
        ])
      )
    )
    expect((await client.listProjects())[0].locations).toEqual(locations)
  })
  it("never sends cookies to the legacy owner API", async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValue(json({ hosts: [] }))
    await clientWith(fetcher).listHosts()
    expect(fetcher.mock.calls[0][1]).toMatchObject({
      method: "GET",
      credentials: "omit",
    })
  })
  it("keeps host identity in the encoded path and rejects a different owner", async () => {
    const fetcher = vi
      .fn<typeof fetch>()
      .mockResolvedValue(
        json({ machineId: "other", inventoryStale: true, sessions: [] })
      )
    const client = clientWith(fetcher)
    await expect(
      client.listMachineSessions("host / one")
    ).rejects.toMatchObject({ kind: "invalid-response" })
    expect(fetcher.mock.calls[0][0]).toBe(
      "https://server.example/api/v1/machines/host%20%2F%20one/sessions"
    )
  })
  it("preserves stale and unknown observation rather than claiming online", async () => {
    const client = clientWith(
      vi
        .fn<typeof fetch>()
        .mockResolvedValue(
          json({ machineId: "host", inventoryStale: true, sessions: [] })
        )
    )
    const result = await client.listMachineSessions("host")
    expect(result.inventoryStale).toBe(true)
    expect(result.observation).toBeUndefined()
  })
  it("rejects malformed envelopes rather than returning empty data", async () => {
    const client = clientWith(
      vi.fn<typeof fetch>().mockResolvedValue(json({ channels: {} }))
    )
    await expect(client.listChannels()).rejects.toMatchObject({
      kind: "invalid-response",
    })
  })
  it.each([
    [401, "unauthorized"],
    [403, "forbidden"],
    [502, "unsupported"],
  ] as const)("classifies HTTP %i", async (status, kind) => {
    const client = clientWith(
      vi.fn<typeof fetch>().mockResolvedValue(
        json(
          {
            error: {
              code: status === 502 ? "unsupportedOperation" : "denied",
              message: "denied",
            },
          },
          status
        )
      )
    )
    await expect(client.getKanban("channel")).rejects.toMatchObject({
      kind,
      status,
    })
  })
  it("reports unreachable servers and never substitutes a fixture", async () => {
    const client = clientWith(
      vi.fn<typeof fetch>().mockRejectedValue(new TypeError("network"))
    )
    await expect(client.listHosts()).rejects.toMatchObject({ kind: "offline" })
  })
  it("keeps both conversation IDs in the path and validates returned ownership", async () => {
    const fetcher = vi.fn<typeof fetch>().mockResolvedValue(
      json({
        messages: [
          {
            id: "m",
            conversation: {
              kind: "thread",
              channelId: "different",
              threadId: "t",
            },
            senderId: "s",
            senderName: "name",
            text: "x",
            timestamp: "now",
            receipt: "stored",
          },
        ],
      })
    )
    await expect(
      clientWith(fetcher).listMessages({ channelId: "c", threadId: "t" })
    ).rejects.toBeInstanceOf(ApiError)
    expect(fetcher.mock.calls[0][0]).toBe(
      "https://server.example/api/v1/channels/c/threads/t/messages"
    )
  })
  it("partitions every query key by server, tenant, and principal", () => {
    expect(queryKeys(scope).kanban("c")).not.toEqual(
      queryKeys({ ...scope, principal: "other" }).kanban("c")
    )
    expect(queryKeys(scope).sessions("h").slice(0, 4)).toEqual([
      "pharos",
      scope.server,
      scope.tenant,
      scope.principal,
    ])
  })
  it("passes cancellation through without reporting offline", async () => {
    const controller = new AbortController()
    const abort = new DOMException("Aborted", "AbortError")
    const fetcher = vi
      .fn<typeof fetch>()
      .mockImplementation(async (_url, init) => {
        expect(init?.signal).toBe(controller.signal)
        controller.abort()
        throw abort
      })
    await expect(clientWith(fetcher).listHosts(controller.signal)).rejects.toBe(
      abort
    )
  })
})
