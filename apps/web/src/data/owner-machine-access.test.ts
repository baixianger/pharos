// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest"
import {
  createGuardedMachineReader,
  resolveOwnerDirectoryMachine,
  type MachineScope,
} from "./owner-machine-access"
const c = {
  source: "node-owner" as const,
  endpoint: "https://owner.example",
  principalId: "user",
  hostId: "host",
  authorizationRevision: "1",
  bearerToken: "synthetic",
}
const node = {
  nodeId: "node",
  displayName: "Machine",
  ownerPrincipalId: "user",
  presence: "recent" as const,
  lastSeenAt: 1,
}
const scope: MachineScope = {
  principal: "user",
  tenant: "tenant",
  node,
  connection: c,
}
const me = () => Response.json({ id: "user" })
const tenants = () =>
  Response.json({ tenants: [{ tenantId: "tenant", orgId: "org" }] })
const nodes = (items = [node]) => Response.json({ nodes: items })
const session = () => Response.json({})
const auth = () => [
  session(),
  me(),
  tenants(),
  nodes(),
  session(),
  me(),
  tenants(),
]
const host = () =>
  Response.json({ hosts: [{ hostId: "host", isThisHost: true }] })
const json = (value: unknown) => Response.json(value)
function fetchSequence(responses: Response[]) {
  const f = vi.fn()
  for (const r of responses) f.mockResolvedValueOnce(r)
  return f
}
describe("owner machine resolver candidate", () => {
  it("requires current cookie visibility, exact node DTO and one local owner host", async () => {
    const f = fetchSequence([
      ...auth(),
      json({ localNodeId: "host" }),
      ...auth(),
      host(),
      ...auth(),
    ])
    expect(
      await resolveOwnerDirectoryMachine(scope, new AbortController().signal, f)
    ).toBe("host")
    const [url, init] = f.mock.calls[7]
    expect(url).toBe("https://owner.example/api/v1/node/directory/resolve-node")
    expect(JSON.parse(init.body)).toEqual({
      serverOrigin: window.location.origin,
      tenantId: "tenant",
      serverNodeId: "node",
    })
    expect(init).toMatchObject({
      credentials: "omit",
      cache: "no-store",
      redirect: "error",
    })
    expect(f.mock.calls[15][0]).toBe("https://owner.example/api/v1/hosts")
  })
  it("never sends owner bearer for a shared machine owned by someone else", async () => {
    const f = vi.fn()
    await expect(
      resolveOwnerDirectoryMachine(
        { ...scope, node: { ...node, ownerPrincipalId: "other" } },
        new AbortController().signal,
        f
      )
    ).rejects.toThrow()
    expect(f).not.toHaveBeenCalled()
  })
  it("denies missing server visibility before any owner request", async () => {
    const f = fetchSequence([session(), me(), tenants(), nodes([])])
    await expect(
      resolveOwnerDirectoryMachine(scope, new AbortController().signal, f)
    ).rejects.toThrow()
    expect(
      f.mock.calls.some(([url]) =>
        String(url).startsWith("https://owner.example")
      )
    ).toBe(false)
  })
  it.each([
    { hosts: [{ hostId: "host", isThisHost: false }] },
    {
      hosts: [
        { hostId: "host", isThisHost: true },
        { hostId: "host", isThisHost: true },
      ],
    },
    { hosts: [{ hostId: "other", isThisHost: true }] },
  ])("rejects missing or ambiguous isThisHost %#", async ({ hosts }) => {
    const f = fetchSequence([
      ...auth(),
      json({ localNodeId: "host" }),
      ...auth(),
      json({ hosts }),
    ])
    await expect(
      resolveOwnerDirectoryMachine(scope, new AbortController().signal, f)
    ).rejects.toThrow()
  })
  it.each([401, 403, 503])(
    "never guesses or retries owner error %i",
    async (status) => {
      const f = fetchSequence([...auth(), new Response("{}", { status })])
      await expect(
        resolveOwnerDirectoryMachine(scope, new AbortController().signal, f)
      ).rejects.toThrow()
      expect(f).toHaveBeenCalledTimes(8)
    }
  )
  it("does not return private data after a revocation during the owner read", async () => {
    const usage = {
      machineId: "host",
      displayName: "Owner",
      reachable: true,
      updatedAt: "2026-11-23T12:00:00Z",
    }
    const f = fetchSequence([
      ...auth(),
      json(usage),
      session(),
      me(),
      tenants(),
      nodes([]),
    ])
    const lost = vi.fn(),
      g = createGuardedMachineReader(scope, lost, f)
    await expect(
      g.reader.usage(false, new AbortController().signal)
    ).rejects.toThrow()
    expect(lost).toHaveBeenCalledOnce()
    const call = f.mock.calls[7]
    expect(call[0]).toBe("https://owner.example/api/v1/machines/host/usage")
    expect(call[1]).toMatchObject({
      credentials: "omit",
      cache: "no-store",
      redirect: "error",
    })
    g.close()
  })
  it("rejects a foreign or malformed resolver result before reading hosts", async () => {
    for (const bad of [
      { localNodeId: "other" },
      { localNodeId: "host", extra: true },
      { localNodeId: "" },
    ]) {
      const f = fetchSequence([...auth(), json(bad)])
      await expect(
        resolveOwnerDirectoryMachine(scope, new AbortController().signal, f)
      ).rejects.toThrow()
      expect(f).toHaveBeenCalledTimes(8)
    }
  })
  it("ignores a late owner resolver response after scope abort", async () => {
    let finish!: (r: Response) => void
    const f = fetchSequence(auth())
    f.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve
        })
    )
    const c = new AbortController()
    const pending = resolveOwnerDirectoryMachine(scope, c.signal, f)
    await vi.waitFor(() => expect(finish).toBeDefined())
    c.abort()
    finish(json({ localNodeId: "host" }))
    await expect(pending).rejects.toThrow()
    expect(
      f.mock.calls.some(([url]) => String(url).endsWith("/api/v1/hosts"))
    ).toBe(false)
  })
  it("bounds an owner request that honors abort without retrying", async () => {
    vi.useFakeTimers()
    try {
      const f = fetchSequence(auth())
      f.mockImplementationOnce(
        (_url, init) =>
          new Promise((_resolve, reject) => {
            init.signal.addEventListener("abort", () =>
              reject(new Error("aborted"))
            )
          })
      )
      const pending = resolveOwnerDirectoryMachine(
        scope,
        new AbortController().signal,
        f
      )
      const result = expect(pending).rejects.toThrow()
      await vi.advanceTimersByTimeAsync(15000)
      await result
      expect(f).toHaveBeenCalledTimes(8)
    } finally {
      vi.useRealTimers()
    }
  })
  it("does not read owner hosts after Server visibility is withdrawn following resolution", async () => {
    const f = fetchSequence([
      ...auth(),
      json({ localNodeId: "host" }),
      session(),
      me(),
      tenants(),
      nodes([]),
    ])
    await expect(
      resolveOwnerDirectoryMachine(scope, new AbortController().signal, f)
    ).rejects.toThrow()
    expect(
      f.mock.calls.some(([url]) => String(url).endsWith("/api/v1/hosts"))
    ).toBe(false)
  })
})
