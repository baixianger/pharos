import type { ReactNode } from 'react'
import { cn } from '@/lib/utils'
import { frameTokens } from './tokens'

export type FlushCardGridProps = {
  children: ReactNode
  className?: string
}

/**
 * Flush card grid: zero gap, shared 1px borders, crosshair marks on every joint.
 * Outer start/top edges come from the grid; each card draws end/bottom edges.
 */
export function FlushCardGrid({ children, className }: FlushCardGridProps) {
  return (
    <div
      data-slot="flush-card-grid"
      className={cn(frameTokens.border, 'relative border-s border-t', frameTokens.radius, className)}
    >
      <div className={cn('grid grid-cols-1 md:grid-cols-2', frameTokens.gridGap)}>{children}</div>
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
    <div
      data-slot="grid-card"
      className={cn(
        frameTokens.border,
        'relative border-e border-b bg-background',
        frameTokens.radius,
        span === 2 && 'md:col-span-2',
        className,
      )}
    >
      <JointMarks />
      <div className="relative z-[1]">{children}</div>
    </div>
  )
}

function JointMarks() {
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
