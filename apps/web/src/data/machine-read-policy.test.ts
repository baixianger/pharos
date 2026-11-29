import { expect, it, vi } from "vitest"
import { createOwnerMachineReader } from "./machine-read"
it("does not follow or cache private owner reads", async () => {
  const f = vi.fn().mockResolvedValue(new Response("{}", { status: 403 }))
  const c = {
    source: "node-owner" as const,
    endpoint: "https://owner.example",
    principalId: "u",
    nodeId: "m",
    authorizationRevision: "1",
    bearerToken: "synthetic",
  }
  await expect(
    createOwnerMachineReader(c, f).usage(false, new AbortController().signal)
  ).rejects.toThrow()
  expect(f.mock.calls[0][1]).toMatchObject({
    credentials: "omit",
    cache: "no-store",
    redirect: "error",
  })
})
