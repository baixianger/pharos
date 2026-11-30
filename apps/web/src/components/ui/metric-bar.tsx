import { cn } from '@/lib/utils'
import { frameTokens } from './tokens'

export type MetricBarProps = {
  variant?: "default" | "quota"
  resetsAt?: string
  label: string
  /** 0–100 when known; undefined → empty bar. */
  percent?: number
  display: string
  className?: string
  /** Right-aligned stack row (Machine poster). Default true. */
  end?: boolean
}

/** Hard-edged meter with label + tabular value. */
export function MetricBar({
  variant = "default",
  resetsAt,
  label,
  percent,
  display,
  className,
  end = true,
}: MetricBarProps) {
  const known = percent != null && Number.isFinite(percent)
  const value = known ? Math.max(0, Math.min(100, percent!)) : 0
  return (
    <div
      data-slot="metric-bar"
      data-variant={variant}
      className={cn('flex flex-col gap-1', end && 'text-end', frameTokens.radius, className)}
    >
      <div className={cn('flex items-baseline gap-2', end ? 'justify-end' : 'justify-between')}>
        <span className="text-muted-foreground text-xs uppercase tracking-wide">{label}</span>
        <span className="text-sm font-medium tabular-nums">{display}</span>
      </div>
      {variant === "quota" && <span className="text-muted-foreground text-xs">Reset {resetsAt && Number.isFinite(Date.parse(resetsAt)) ? new Date(resetsAt).toLocaleString() : "—"}</span>}
      <div
        role="meter"
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={known ? value : undefined}
        aria-valuetext={display}
        className={cn('bg-muted h-1 w-full overflow-hidden', frameTokens.radius)}
      >
        <div
          className="bg-primary h-full transition-[width] duration-300 ease-out"
          style={{ width: known ? `${value}%` : '0%' }}
        />
      </div>
    </div>
  )
}

export type MetricStackProps = {
  rows: Array<Pick<MetricBarProps, 'label' | 'percent' | 'display'>>
  className?: string
}

export function MetricStack({ rows, className }: MetricStackProps) {
  return (
    <div
      data-slot="metric-stack"
      className={cn('flex min-w-[10rem] flex-col gap-3 sm:min-w-[12rem]', className)}
    >
      {rows.map(row => (
        <MetricBar key={row.label} {...row} />
      ))}
    </div>
  )
}
