import type { ComponentProps } from "react"
import { cva, type VariantProps } from "class-variance-authority"
import { cn } from "@/lib/utils"

export const selectVariants = cva(
  "h-8 border border-border bg-background px-2 text-xs outline-none focus-visible:ring-2 focus-visible:ring-ring/30 disabled:opacity-50",
  {
    variants: { variant: { default: "rounded-md", hard: "rounded-none" } },
    defaultVariants: { variant: "default" },
  }
)
/** Native selection semantics, shared visual variants. */
export function Select({
  className,
  variant,
  ...props
}: ComponentProps<"select"> & VariantProps<typeof selectVariants>) {
  return (
    <select
      data-slot="select"
      className={cn(selectVariants({ variant }), className)}
      {...props}
    />
  )
}
