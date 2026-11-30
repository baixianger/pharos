import type { ReactNode } from "react"
import { cva, type VariantProps } from "class-variance-authority"
import { Card } from "./card"
import { cn } from "@/lib/utils"
import { frameTokens } from "./tokens"

export const flushCardGridVariants = cva(
  "relative rounded-none border-border",
  {
    variants: {
      variant: {
        default: "border-s border-t",
        "in-card": "-me-px -mb-px border-t",
      },
    },
    defaultVariants: { variant: "default" },
  }
)

export type FlushCardGridProps = VariantProps<typeof flushCardGridVariants> & {
  children: ReactNode
  className?: string
}

/**
 * Flush card grid: zero gap, shared 1px borders, crosshair marks on every joint.
 * Outer start/top edges come from the grid; each card draws end/bottom edges.
 */
export function FlushCardGrid({
  children,
  className,
  variant,
}: FlushCardGridProps) {
  return (
    <div
      data-slot="flush-card-grid"
      className={cn(flushCardGridVariants({ variant }), className)}
    >
      <div
        className={cn("grid grid-cols-1 md:grid-cols-2", frameTokens.gridGap)}
      >
        {children}
      </div>
    </div>
  )
}

export type GridCardProps = {
  children: ReactNode
  className?: string
  span?: 1 | 2
}

/** One cell in {@link FlushCardGrid}. Use `span={2}` for full-width rows. */
export function GridCard({ children, className, span = 1 }: GridCardProps) {
  return (
    <Card
      variant="crosshair"
      span={span}
      data-slot="grid-card"
      className={className}
    >
      {children}
    </Card>
  )
}
