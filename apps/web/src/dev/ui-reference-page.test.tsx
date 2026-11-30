// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest"
import { cleanup, fireEvent, render, screen } from "@testing-library/react"
import { UiReferencePage } from "./ui-reference-page"
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})
it("renders the catalogue and opens its Base UI dialog", async () => {
  vi.stubGlobal(
    "matchMedia",
    vi.fn(() => ({
      matches: false,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    }))
  )
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  )
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  )
  const { container } = render(<UiReferencePage />)
  expect(
    screen.getByRole("heading", { name: "UI reference" })
  ).toBeTruthy()
  for (const slot of [
    "card",
    "tabs-list",
    "metric-bar",
    "status-badge",
    "attachment",
    "bubble",
    "code-block",
    "marker",
    "message-scroller",
    "select",
  ]) {
    expect(container.querySelector(`[data-slot=${slot}]`)).toBeTruthy()
  }
  expect(
    container.querySelectorAll("[data-slot=table][data-variant=hard]")
  ).toHaveLength(1)
  fireEvent.click(screen.getByRole("button", { name: "Dialog" }))
  expect(await screen.findByRole("dialog")).toBeTruthy()
})
