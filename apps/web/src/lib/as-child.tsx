import * as React from 'react'

/** Convert Radix-style `asChild` + child element into Base UI `render` + children. */
export function splitAsChild(
  asChild: boolean | undefined,
  children: React.ReactNode,
  render: React.ReactElement | undefined,
): { render?: React.ReactElement; children: React.ReactNode } {
  if (!asChild || render) return { render, children }
  if (!React.isValidElement(children)) return { children }
  const child = children as React.ReactElement<{ children?: React.ReactNode }>
  const { children: nested, ...childProps } = child.props
  // Do not clone with `children: undefined` — that sticks on the host and Base UI
  // will not replace it with the Button/Trigger children.
  return {
    render: React.createElement(child.type, childProps as never),
    children: nested,
  }
}
