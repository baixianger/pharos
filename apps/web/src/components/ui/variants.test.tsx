// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest"
import { cleanup, fireEvent, render, screen } from "@testing-library/react"
import { createRef } from "react"
import { Card } from "./card"
import { Tabs, TabsList, TabsTrigger } from "./tabs"
import { Table } from "./table"
import { AttachmentTrigger } from "./attachment"
import { BubbleContent } from "./bubble"
import { Marker } from "./marker"
import { Button } from "./button"
import { Toggle } from "./toggle"
afterEach(cleanup)
describe("shared variants", () => {
  it("keeps default cards rounded and crosshair cards square, flush and marked", () => {
    const { container } = render(
      <>
        <Card>Default</Card>
        <Card variant="crosshair" span={2}>
          Crosshair
        </Card>
      </>
    )
    const cards = container.querySelectorAll("[data-slot=card]")
    expect(cards[0]!.className).toContain("rounded-lg")
    expect(cards[0]!.querySelector("[data-slot=guides]")).toBeNull()
    expect(cards[1]!.className).toContain("rounded-none")
    expect(cards[1]!.className).toContain("gap-0")
    expect(cards[1]!.className).toContain("p-0")
    expect(cards[1]!.className).toContain("md:col-span-2")
    expect(cards[1]!.querySelectorAll("[data-slot=guides-mark]")).toHaveLength(
      4
    )
  })
  it.each(["default", "line", "in-card"] as const)(
    "renders interactive %s tabs",
    (variant) => {
      const change = vi.fn()
      const { container } = render(
        <Tabs defaultValue="one" variant="flush" onValueChange={change}>
          <TabsList variant={variant}>
            <TabsTrigger value="one">One</TabsTrigger>
            <TabsTrigger value="two">Two</TabsTrigger>
          </TabsList>
        </Tabs>
      )
      expect(container.querySelector("[data-slot=tabs]")?.className).toContain(
        "gap-0"
      )
      expect(screen.getByRole("tablist").getAttribute("data-variant")).toBe(
        variant
      )
      if (variant === "in-card")
        expect(screen.getByRole("tablist").className).toContain("rounded-none")
      fireEvent.click(screen.getByRole("tab", { name: "Two" }))
      expect(change).toHaveBeenCalledWith("two", expect.anything())
    }
  )
  it.each(["default", "hard"] as const)("renders %s tables", (variant) => {
    const { container } = render(
      <Table variant={variant}>
        <tbody>
          <tr>
            <td>Data</td>
          </tr>
        </tbody>
      </Table>
    )
    const table = container.querySelector("table")!
    expect(table.dataset.variant).toBe(variant)
    expect(table.className.includes("rounded-none")).toBe(variant === "hard")
  })
  it("exposes square controls as named variants", () => {
    render(
      <>
        <Button shape="square">Button</Button>
        <Toggle shape="square">Toggle</Toggle>
      </>
    )
    expect(screen.getByRole("button", { name: "Button" }).className).toContain(
      "rounded-none"
    )
    expect(screen.getByRole("button", { name: "Toggle" }).className).toContain(
      "rounded-none"
    )
  })
})
describe("Base UI render composition", () => {
  it.each([AttachmentTrigger, BubbleContent, Marker])(
    "merges props, handlers and refs for %s",
    (Component) => {
      const childClick = vi.fn(),
        parentClick = vi.fn(),
        ref = createRef<HTMLButtonElement>()
      render(
        <Component
          render={<button ref={ref} className="child" onClick={childClick} />}
          className="parent"
          onClick={parentClick}
        >
          Open
        </Component>
      )
      const button = screen.getByRole("button", { name: "Open" })
      fireEvent.click(button)
      expect(childClick).toHaveBeenCalledOnce()
      expect(parentClick).toHaveBeenCalledOnce()
      expect(ref.current).toBe(button)
      expect(button.className).toContain("child")
      expect(button.className).toContain("parent")
    }
  )
})
