import type { ReactNode } from "react"
import { cva } from "class-variance-authority"
import { cn } from "@/lib/utils"
import { frameTokens } from "./tokens"

export type StatusTone = "ok" | "warn" | "danger" | "idle" | "muted"

export const statusDotVariants = cva(
  "inline-block size-2.5 shrink-0 rounded-none",
  {
    variants: {
      tone: {
        ok: "bg-chart-2",
        warn: "bg-chart-4",
        danger: "bg-destructive",
        idle: "bg-muted-foreground/50",
        muted: "bg-muted-foreground/30",
      },
    },
  }
)

export type StatusDotProps = {
  tone: StatusTone
  className?: string
  title?: string
}

/** Square status mark (hard edges — never rounded-full). */
export function StatusDot({ tone, className, title }: StatusDotProps) {
  return (
    <span
      data-slot="status-dot"
      data-tone={tone}
      title={title}
      aria-hidden={title ? undefined : true}
      className={cn(statusDotVariants({ tone }), className)}
    />
  )
}

export type StatusBadgeProps = {
  tone: StatusTone
  children: ReactNode
  className?: string
}

/** Status indicator + label, hard-edged. */
export function StatusBadge({ tone, children, className }: StatusBadgeProps) {
  return (
    <span
      data-slot="status-badge"
      className={cn(
        "inline-flex items-center gap-1.5 text-xs font-medium",
        frameTokens.radius,
        className
      )}
    >
      <StatusDot tone={tone} />
      {children}
    </span>
  )
}
