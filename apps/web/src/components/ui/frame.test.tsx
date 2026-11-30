// @vitest-environment jsdom
import { describe, expect, it } from "vitest"
import { cleanup, fireEvent, render, screen } from "@testing-library/react"
import { afterEach } from "vitest"
import {
  CrosshairFrame,
  DataTable,
  DataTableSortButton,
  FlushCardGrid,
  GridCard,
  MetricBar,
  StatusBadge,
  StatusDot,
  TabsInCard,
  frameTokens,
} from "./index"

afterEach(cleanup)

describe("frame primitives", () => {
  it("renders CrosshairFrame with guides marks", () => {
    const { container } = render(
      <CrosshairFrame>
        <span>Poster</span>
      </CrosshairFrame>
    )
    expect(
      container.querySelector('[data-slot="crosshair-frame"]')
    ).toBeTruthy()
    expect(container.querySelector('[data-slot="guides"]')).toBeTruthy()
    expect(screen.getByText("Poster")).toBeTruthy()
  })

  it("tiles FlushCardGrid with joint marks and span", () => {
    const { container } = render(
      <FlushCardGrid>
        <GridCard>A</GridCard>
        <GridCard span={2}>B</GridCard>
      </FlushCardGrid>
    )
    expect(
      container.querySelector('[data-slot="flush-card-grid"]')
    ).toBeTruthy()
    const cards = container.querySelectorAll('[data-slot="grid-card"]')
    expect(cards).toHaveLength(2)
    expect(cards[1]!.className).toMatch(/md:col-span-2/)
    expect(
      container.querySelectorAll('[data-slot="guides-mark"]').length
    ).toBeGreaterThanOrEqual(4)
  })

  it("MetricBar exposes meter semantics", () => {
    render(<MetricBar label="CPU" percent={42} display="42%" />)
    const meter = screen.getByRole("meter", { name: "CPU" })
    expect(meter.getAttribute("aria-valuenow")).toBe("42")
    expect(screen.getByText("42%")).toBeTruthy()
  })

  it("StatusDot and StatusBadge stay square", () => {
    const { container } = render(
      <>
        <StatusDot tone="warn" />
        <StatusBadge tone="ok">running</StatusBadge>
      </>
    )
    const dot = container.querySelector('[data-slot="status-dot"]')
    expect(dot?.className).toContain(frameTokens.radius)
    expect(dot?.className).not.toMatch(/rounded-full/)
    expect(screen.getByText("running")).toBeTruthy()
  })

  it("DataTable shells toolbar and sort button", () => {
    const clicks: string[] = []
    render(
      <DataTable toolbar={<span>Filters</span>}>
        <DataTableSortButton
          label="Title"
          active
          dir="asc"
          onClick={() => clicks.push("title")}
        />
      </DataTable>
    )
    expect(screen.getByText("Filters")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: /Title/ }))
    expect(clicks).toEqual(["title"])
    expect(
      screen.getByRole("button", { name: /Title/ }).getAttribute("aria-sort")
    ).toBe("ascending")
  })

  it("keeps hero title and tabs together with metrics alongside and content below", () => {
    const { container } = render(
      <FlushCardGrid>
        <TabsInCard
          variant="hero"
          title={<h1>Machine</h1>}
          header={<nav>Tabs</nav>}
          metrics={<MetricBar label="CPU" percent={42} display="42%" />}
        >
          <GridCard>Content</GridCard>
        </TabsInCard>
      </FlushCardGrid>
    )
    const hero = container.querySelector('[data-slot="card-hero"]')!
    expect(hero.contains(screen.getByRole("heading"))).toBe(true)
    expect(hero.contains(screen.getByRole("navigation"))).toBe(true)
    expect(hero.contains(screen.getByRole("meter"))).toBe(true)
    expect(hero.contains(screen.getByText("Content"))).toBe(false)
    expect(hero.nextElementSibling?.getAttribute("data-slot")).toBe(
      "flush-card-grid"
    )
  })

  it("TabsInCard forces hard-edged tab chrome classes", () => {
    const { container } = render(
      <TabsInCard
        header={
          <div data-slot="tabs-list" className="rounded-lg">
            <button
              data-slot="tabs-trigger"
              type="button"
              className="rounded-md"
            >
              Usage
            </button>
          </div>
        }
      >
        <GridCard>Content</GridCard>
      </TabsInCard>
    )
    const card = container.querySelector('[data-slot="grid-card"]')
    expect(card?.className).toMatch(/rounded-none/)
    expect(card?.getAttribute("data-variant")).toBe("crosshair")
    expect(
      card
        ?.querySelector("[data-slot=card-header]")
        ?.querySelector("[data-slot=tabs-list]")
    ).toBeTruthy()
  })
})
