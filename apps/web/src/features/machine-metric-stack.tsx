import { cn } from '@/lib/utils'

export type MetricRow = {
  label: string
  /** 0–100 when known; undefined → "—" and empty bar. */
  percent?: number
  display: string
}

/** Right-aligned CPU/GPU/RAM/ROM stack with animated hard-edged bars. */
export function MachineMetricStack({ rows, className }: { rows: MetricRow[]; className?: string }) {
  return (
    <div className={cn('flex min-w-[10rem] flex-col gap-3 sm:min-w-[12rem]', className)}>
      {rows.map(row => (
        <MachineMetricBar key={row.label} {...row} />
      ))}
    </div>
  )
}

export function MachineMetricBar({
  label,
  percent,
  display,
}: {
  label: string
  percent?: number
  display: string
}) {
  const known = percent != null && Number.isFinite(percent)
  const value = known ? Math.max(0, Math.min(100, percent!)) : 0
  return (
    <div className="flex flex-col gap-1 text-end">
      <div className="flex items-baseline justify-end gap-2">
        <span className="text-muted-foreground text-xs uppercase tracking-wide">{label}</span>
        <span className="text-sm font-medium tabular-nums">{display}</span>
      </div>
      <div
        role="meter"
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={known ? value : undefined}
        aria-valuetext={display}
        className="bg-muted h-1 w-full overflow-hidden"
      >
        <div
          className="bg-primary h-full transition-[width] duration-300 ease-out"
          style={{ width: known ? `${value}%` : '0%' }}
        />
      </div>
    </div>
  )
}
