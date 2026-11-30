import type { ReactNode } from 'react'
import { Guides } from '@/components/ui/guides'
import { cn } from '@/lib/utils'

/** Hard-edged crosshair frame shared by Machine poster, usage cards, and sessions table. */
export function MachineFrame({
  children,
  className,
  extend = 'sm',
}: {
  children: ReactNode
  className?: string
  extend?: 'none' | 'sm' | 'md'
}) {
  return (
    <div data-slot="machine-frame" className={cn('relative bg-background', className)}>
      <Guides extend={extend} marks="corners" markShape="plus" />
      <div className="relative z-[1]">{children}</div>
    </div>
  )
}

/**
 * Flush card grid: zero gap, shared 1px borders, crosshair marks on every joint.
 * Outer start/top edges come from the grid; each card draws end/bottom edges.
 */
export function MachineCardGrid({
  children,
  className,
}: {
  children: ReactNode
  className?: string
}) {
  return (
    <div
      data-slot="machine-card-grid"
      className={cn('border-border relative border-s border-t', className)}
    >
      <div className="grid grid-cols-1 gap-0 md:grid-cols-2">{children}</div>
    </div>
  )
}

/** One cell in {@link MachineCardGrid}. Use `span={2}` for full-width rows. */
export function MachineCard({
  children,
  className,
  span = 1,
}: {
  children: ReactNode
  className?: string
  span?: 1 | 2
}) {
  return (
    <div
      data-slot="machine-card"
      className={cn(
        'border-border relative border-e border-b bg-background',
        span === 2 && 'md:col-span-2',
        className,
      )}
    >
      <CardJointMarks />
      <div className="relative z-[1]">{children}</div>
    </div>
  )
}

function CardJointMarks() {
  return (
    <div aria-hidden className="pointer-events-none absolute inset-0 z-0">
      <JointMark corner="tl" />
      <JointMark corner="tr" />
      <JointMark corner="bl" />
      <JointMark corner="br" />
    </div>
  )
}

function JointMark({ corner }: { corner: 'tl' | 'tr' | 'bl' | 'br' }) {
  const pos =
    corner === 'tl'
      ? 'top-0 start-0 -translate-x-1/2 -translate-y-1/2'
      : corner === 'tr'
        ? 'top-0 end-0 translate-x-1/2 -translate-y-1/2'
        : corner === 'bl'
          ? 'bottom-0 start-0 -translate-x-1/2 translate-y-1/2'
          : 'bottom-0 end-0 translate-x-1/2 translate-y-1/2'
  return (
    <span data-slot="guides-mark" className={cn('text-muted-foreground absolute flex size-3 items-center justify-center', pos)}>
      <svg viewBox="0 0 12 12" className="size-3" fill="none" stroke="currentColor" strokeWidth="1">
        <path d="M6 1v10M1 6h10" />
      </svg>
    </span>
  )
}
