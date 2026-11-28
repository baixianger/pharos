// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest"
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react"
const mocks = vi.hoisted(() => ({ resolve: vi.fn(), make: vi.fn() }))
vi.mock("@/data/owner-machine-access", () => ({
  resolveOwnerDirectoryMachine: mocks.resolve,
  createGuardedMachineReader: mocks.make,
}))
vi.mock("@/features/machine-details", () => ({
  MachineDetails: ({
    onSelectSession,
  }: {
    onSelectSession: (m: string, s: string) => void
  }) => (
    <>
      <button onClick={() => onSelectSession("host", "session")}>
        Private inventory
      </button>
      <button onClick={() => onSelectSession("host", "other-session")}>
        Other session
      </button>
    </>
  ),
}))
import { OpenDirectoryMachine } from "./open-directory-machine"
const connection = {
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
afterEach(() => {
  cleanup()
  vi.clearAllMocks()
})
it("opens private details only on explicit validated connect", async () => {
  mocks.resolve.mockResolvedValue("host")
  mocks.make.mockReturnValue({
    reader: { scopeKey: "scope" },
    authorize: vi.fn().mockResolvedValue(true),
    close: vi.fn(),
  })
  render(
    <OpenDirectoryMachine
      connection={connection}
      principal="user"
      tenant="t"
      node={node}
      onSelectSession={() => {}}
    />
  )
  expect(mocks.resolve).not.toHaveBeenCalled()
  fireEvent.click(screen.getByText("Connect machine"))
  expect(await screen.findByText("Private inventory")).toBeTruthy()
  expect(mocks.resolve).toHaveBeenCalledOnce()
})
it("does not render or navigate after selection changes during resolution", async () => {
  let finish!: (v: string) => void
  mocks.resolve.mockImplementation(
    () =>
      new Promise((resolve) => {
        finish = resolve
      })
  )
  const select = vi.fn()
  const view = render(
    <OpenDirectoryMachine
      connection={connection}
      principal="user"
      tenant="t"
      node={node}
      onSelectSession={select}
    />
  )
  fireEvent.click(screen.getByText("Connect machine"))
  view.rerender(
    <OpenDirectoryMachine
      connection={connection}
      principal="user"
      tenant="t"
      node={{ ...node, nodeId: "other" }}
      onSelectSession={select}
    />
  )
  finish("host")
  await waitFor(() =>
    expect(screen.queryByText("Private inventory")).toBeNull()
  )
  expect(mocks.make).not.toHaveBeenCalled()
  expect(select).not.toHaveBeenCalled()
})
it("reauthorizes before opening an owner session and removes details on denial", async () => {
  mocks.resolve.mockResolvedValue("host")
  mocks.make.mockReturnValue({
    reader: { scopeKey: "scope" },
    authorize: vi.fn().mockRejectedValue(new Error()),
    close: vi.fn(),
  })
  const select = vi.fn()
  render(
    <OpenDirectoryMachine
      connection={connection}
      principal="user"
      tenant="t"
      node={node}
      onSelectSession={select}
    />
  )
  fireEvent.click(screen.getByText("Connect machine"))
  fireEvent.click(await screen.findByText("Private inventory"))
  await screen.findByText("Machine access unavailable.")
  expect(screen.queryByText("Private inventory")).toBeNull()
  expect(select).not.toHaveBeenCalled()
})
it("clears previously visible details on a later revalidation failure", async () => {
  let lose!: () => void
  mocks.resolve.mockResolvedValue("host")
  mocks.make.mockImplementation((_scope, onLost) => {
    lose = onLost
    return {
      reader: { scopeKey: "scope" },
      authorize: vi.fn().mockResolvedValue(true),
      close: vi.fn(),
    }
  })
  render(
    <OpenDirectoryMachine
      connection={connection}
      principal="user"
      tenant="t"
      node={node}
      onSelectSession={() => {}}
    />
  )
  fireEvent.click(screen.getByText("Connect machine"))
  await screen.findByText("Private inventory")
  act(() => lose())
  await screen.findByText("Machine access unavailable.")
  expect(screen.queryByText("Private inventory")).toBeNull()
})

it("clears old guard when owner connection changes even if a revision was incorrectly reused", async () => {
  const close = vi.fn()
  mocks.resolve.mockResolvedValue("host")
  mocks.make.mockReturnValue({
    reader: { scopeKey: "scope" },
    authorize: vi.fn().mockResolvedValue(true),
    close,
  })
  const props = {
    connection,
    principal: "user",
    tenant: "t",
    node,
    onSelectSession: vi.fn(),
  }
  const view = render(<OpenDirectoryMachine {...props} />)
  fireEvent.click(screen.getByText("Connect machine"))
  await screen.findByText("Private inventory")
  view.rerender(
    <OpenDirectoryMachine
      {...props}
      connection={{
        ...connection,
        endpoint: "https://other.example",
        bearerToken: "new-synthetic",
      }}
    />
  )
  await waitFor(() => expect(close).toHaveBeenCalled())
  expect(screen.queryByText("Private inventory")).toBeNull()
  expect(screen.getByText("Connect machine")).toBeTruthy()
})

it("ignores an older selection when authorizations resolve in reverse order", async () => {
  const pending: Array<{
    signal: AbortSignal
    resolve: (value: boolean) => void
  }> = []
  const authorize = vi.fn(
    (signal: AbortSignal) =>
      new Promise<boolean>((resolve) => {
        pending.push({ signal, resolve })
      })
  )
  mocks.resolve.mockResolvedValue("host")
  mocks.make.mockReturnValue({
    reader: { scopeKey: "scope" },
    authorize,
    close: vi.fn(),
  })
  const select = vi.fn()
  render(
    <OpenDirectoryMachine
      connection={connection}
      principal="user"
      tenant="t"
      node={node}
      onSelectSession={select}
    />
  )
  fireEvent.click(screen.getByText("Connect machine"))
  fireEvent.click(await screen.findByText("Private inventory"))
  fireEvent.click(screen.getByText("Other session"))
  expect(pending).toHaveLength(2)
  expect(pending[0].signal.aborted).toBe(true)
  await act(async () => {
    pending[1].resolve(true)
    await Promise.resolve()
  })
  expect(select).toHaveBeenCalledOnce()
  expect(select).toHaveBeenCalledWith("host", "other-session")
  await act(async () => {
    pending[0].resolve(true)
    await Promise.resolve()
  })
  expect(select).toHaveBeenCalledOnce()
})

it("aborts every outstanding selection on unmount and ignores late completion", async () => {
  const pending: Array<{
    signal: AbortSignal
    resolve: (value: boolean) => void
  }> = []
  const authorize = vi.fn(
    (signal: AbortSignal) =>
      new Promise<boolean>((resolve) => {
        pending.push({ signal, resolve })
      })
  )
  const close = vi.fn()
  mocks.resolve.mockResolvedValue("host")
  mocks.make.mockReturnValue({
    reader: { scopeKey: "scope" },
    authorize,
    close,
  })
  const select = vi.fn()
  const view = render(
    <OpenDirectoryMachine
      connection={connection}
      principal="user"
      tenant="t"
      node={node}
      onSelectSession={select}
    />
  )
  fireEvent.click(screen.getByText("Connect machine"))
  fireEvent.click(await screen.findByText("Private inventory"))
  fireEvent.click(screen.getByText("Other session"))
  view.unmount()
  expect(pending).toHaveLength(2)
  expect(pending.every((request) => request.signal.aborted)).toBe(true)
  expect(close).toHaveBeenCalled()
  await act(async () => {
    pending[1].resolve(true)
    pending[0].resolve(true)
    await Promise.resolve()
  })
  expect(select).not.toHaveBeenCalled()
})
