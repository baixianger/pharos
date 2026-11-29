"use client"

import * as React from "react"
import { Collapsible as CollapsiblePrimitive } from "@base-ui/react/collapsible"
import { splitAsChild } from "@/lib/as-child"

function Collapsible({
  asChild: _asChild,
  ...props
}: CollapsiblePrimitive.Root.Props & { asChild?: boolean }) {
  void _asChild
  return <CollapsiblePrimitive.Root data-slot="collapsible" {...props} />
}

function CollapsibleTrigger({
  asChild = false,
  children,
  render,
  ...props
}: CollapsiblePrimitive.Trigger.Props & { asChild?: boolean }) {
  const split = splitAsChild(asChild, children, render as React.ReactElement | undefined)
  return (
    <CollapsiblePrimitive.Trigger
      data-slot="collapsible-trigger"
      render={split.render}
      {...props}
    >
      {split.children}
    </CollapsiblePrimitive.Trigger>
  )
}

function CollapsibleContent({ ...props }: CollapsiblePrimitive.Panel.Props) {
  return (
    <CollapsiblePrimitive.Panel data-slot="collapsible-content" {...props} />
  )
}

export { Collapsible, CollapsibleTrigger, CollapsibleContent }
