import type { CSSProperties } from 'react'
import { cn } from '@/lib/utils'

type Extend = 'none' | 'sm' | 'md' | 'lg'
type Marks = 'none' | 'start' | 'top' | 'bottom' | 'corners'
type MarkShape = 'plus' | 'dot' | 'square'
type Rules = 'both' | 'top' | 'bottom' | 'none'
type Variant = 'solid' | 'dashed'

export type GuidesProps = {
  bleed?: boolean
  extend?: Extend
  marks?: Marks
  markShape?: MarkShape
  rules?: Rules
  sides?: boolean
  variant?: Variant
  className?: string
}

const extendClass: Record<Extend, string> = {
  none: '0px',
  sm: '0.5rem',
  md: '1rem',
  lg: '3.5rem',
}

/** Technical-drawing hairlines + corner crosshair marks (十字标星). Decorative only. */
export function Guides({
  bleed = false,
  extend = 'none',
  marks = 'none',
  markShape = 'plus',
  rules = 'both',
  sides = true,
  variant = 'solid',
  className,
}: GuidesProps) {
  const stretch = extendClass[extend]
  const border = variant === 'dashed' ? 'border-dashed' : 'border-solid'
  const corners =
    marks === 'corners'
      ? (['tl', 'tr', 'bl', 'br'] as const)
      : marks === 'top'
        ? (['tl', 'tr'] as const)
        : marks === 'bottom'
          ? (['bl', 'br'] as const)
          : marks === 'start'
            ? (['tl'] as const)
            : []

  return (
    <div
      aria-hidden
      data-slot="guides"
      className={cn('pointer-events-none absolute inset-0 z-0', className)}
      style={{ '--guides-extend': stretch } as CSSProperties}
    >
      {sides ? (
        <>
          <span
            data-slot="guides-line"
            className={cn('absolute top-0 bottom-0 border-s border-border', border)}
            style={{ insetInlineStart: -1, top: `calc(-1 * var(--guides-extend))`, bottom: `calc(-1 * var(--guides-extend))` }}
          />
          <span
            data-slot="guides-line"
            className={cn('absolute top-0 bottom-0 border-e border-border', border)}
            style={{ insetInlineEnd: -1, top: `calc(-1 * var(--guides-extend))`, bottom: `calc(-1 * var(--guides-extend))` }}
          />
        </>
      ) : null}
      {rules === 'both' || rules === 'top' ? (
        <span
          data-slot="guides-line"
          className={cn('absolute start-0 end-0 border-t border-border', border)}
          style={{
            top: -1,
            insetInlineStart: bleed ? '-100vw' : `calc(-1 * var(--guides-extend))`,
            insetInlineEnd: bleed ? '-100vw' : `calc(-1 * var(--guides-extend))`,
          }}
        />
      ) : null}
      {rules === 'both' || rules === 'bottom' ? (
        <span
          data-slot="guides-line"
          className={cn('absolute start-0 end-0 border-b border-border', border)}
          style={{
            bottom: -1,
            insetInlineStart: bleed ? '-100vw' : `calc(-1 * var(--guides-extend))`,
            insetInlineEnd: bleed ? '-100vw' : `calc(-1 * var(--guides-extend))`,
          }}
        />
      ) : null}
      {corners.map(corner => (
        <Mark key={corner} corner={corner} shape={markShape} />
      ))}
    </div>
  )
}

function Mark({ corner, shape }: { corner: 'tl' | 'tr' | 'bl' | 'br'; shape: MarkShape }) {
  const pos =
    corner === 'tl'
      ? 'top-0 start-0 -translate-x-1/2 -translate-y-1/2'
      : corner === 'tr'
        ? 'top-0 end-0 translate-x-1/2 -translate-y-1/2'
        : corner === 'bl'
          ? 'bottom-0 start-0 -translate-x-1/2 translate-y-1/2'
          : 'bottom-0 end-0 translate-x-1/2 translate-y-1/2'
  if (shape === 'dot') {
    return <span data-slot="guides-mark" className={cn('absolute size-1 rounded-full bg-muted-foreground', pos)} />
  }
  if (shape === 'square') {
    return <span data-slot="guides-mark" className={cn('absolute size-1.5 bg-background outline outline-1 outline-border', pos)} />
  }
  return (
    <span data-slot="guides-mark" className={cn('text-muted-foreground absolute flex size-3 items-center justify-center', pos)}>
      <svg viewBox="0 0 12 12" className="size-3" fill="none" stroke="currentColor" strokeWidth="1">
        <path d="M6 1v10M1 6h10" />
      </svg>
    </span>
  )
}
