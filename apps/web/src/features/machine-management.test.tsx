// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest"
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react"
import { AddMachine, RemoveMachine } from "./machine-management"
import { Toaster, toast } from "@/components/ui/sonner"

Object.defineProperty(window, "matchMedia", {
  writable: true,
  value: () => ({
    matches: false,
    addEventListener: () => {},
    removeEventListener: () => {},
  }),
})
afterEach(() => {
  cleanup()
  toast.dismiss()
  vi.restoreAllMocks()
  vi.unstubAllEnvs()
})

it("provides a target-machine installer and scoped pairing command without enrolling a fake node", async () => {
  const fetcher = vi.spyOn(globalThis, "fetch")
  const copy = vi.fn().mockResolvedValue(undefined)
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: copy },
  })
  render(
    <>
      <Toaster />
      <AddMachine tenant="tenant-a" />
    </>
  )
  fireEvent.click(screen.getByRole("button", { name: "Add machine" }))
  expect(screen.getByText("macOS 13+ · Apple Silicon")).toBeTruthy()
  expect(screen.getByText(/PHAROS_INSTALL_ONLY=1 sh/)).toBeTruthy()
  expect(
    screen.getByText(
      "~/.local/bin/pharos-node setup --base-url 'https://pharos.constpi.com' --origin 'https://pharos.constpi.com' --tenant 'tenant-a'"
    )
  ).toBeTruthy()
  fireEvent.click(
    screen.getByRole("button", { name: "Copy pair with this workspace" })
  )
  expect(await screen.findByText("Copied")).toBeTruthy()
  expect(copy).toHaveBeenCalledWith(
    "~/.local/bin/pharos-node setup --base-url 'https://pharos.constpi.com' --origin 'https://pharos.constpi.com' --tenant 'tenant-a'"
  )
  expect(fetcher).not.toHaveBeenCalled()
})

it("keeps the selected development integration Server in its pairing command", () => {
  vi.stubEnv('VITE_PHAROS_SERVER_ORIGIN', 'http://127.0.0.1:52256')
  render(<AddMachine tenant="local" />)
  fireEvent.click(screen.getByRole("button", { name: "Add machine" }))
  expect(screen.getByText("http://127.0.0.1:52256")).toBeTruthy()
  expect(
    screen.getByText(
      "~/.local/bin/pharos-node setup --base-url 'http://127.0.0.1:52256' --origin 'http://127.0.0.1:52256' --tenant 'local'"
    )
  ).toBeTruthy()
})

it("cancels without mutation and only removes after a named confirmation", async () => {
  const fetcher = vi
    .spyOn(globalThis, "fetch")
    .mockResolvedValue(Response.json({ revoked: true }))
  const removed = vi.fn(),
    refresh = vi.fn()
  render(
    <RemoveMachine
      tenant="t"
      nodeId="node:a"
      name="Desk"
      onRemoved={removed}
      onRefresh={refresh}
    />
  )
  fireEvent.click(screen.getByRole("button", { name: "Remove Desk" }))
  expect(screen.getByRole("dialog", { name: "Remove Desk?" })).toBeTruthy()
  expect(screen.getByText("Preserved")).toBeTruthy()
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }))
  expect(fetcher).not.toHaveBeenCalled()
  fireEvent.click(screen.getByRole("button", { name: "Remove Desk" }))
  fireEvent.click(screen.getByRole("button", { name: "Remove machine" }))
  await waitFor(() => expect(removed).toHaveBeenCalledOnce())
  expect(fetcher).toHaveBeenCalledWith(
    "/api/v1/tenants/t/nodes/node%3Aa",
    expect.objectContaining({
      method: "DELETE",
      credentials: "include",
      redirect: "error",
    })
  )
  expect(refresh).not.toHaveBeenCalled()
})

it("retains an unknown removal result without replaying DELETE when the dialog is reopened", async () => {
  const fetcher = vi
    .spyOn(globalThis, "fetch")
    .mockRejectedValue(new TypeError("lost response"))
  const removed = vi.fn(),
    refresh = vi.fn()
  render(
    <RemoveMachine
      tenant="t"
      nodeId="n"
      name="Desk"
      onRemoved={removed}
      onRefresh={refresh}
    />
  )
  fireEvent.click(screen.getByRole("button", { name: "Remove Desk" }))
  fireEvent.click(screen.getByRole("button", { name: "Remove machine" }))
  expect(await screen.findByText("Removal unconfirmed")).toBeTruthy()
  expect(screen.queryByRole("button", { name: "Remove machine" })).toBeNull()
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }))
  fireEvent.click(screen.getByRole("button", { name: "Remove Desk" }))
  expect(screen.queryByRole("button", { name: "Remove machine" })).toBeNull()
  fireEvent.click(screen.getByRole("button", { name: "Refresh machines" }))
  expect(refresh).toHaveBeenCalledOnce()
  expect(removed).not.toHaveBeenCalled()
  expect(fetcher).toHaveBeenCalledTimes(1)
})
