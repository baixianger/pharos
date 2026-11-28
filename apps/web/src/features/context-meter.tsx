import { cn } from 'cn'

/** Claude-style context fill ring. Display-only; never gates auth/delivery. */
export function ContextMeter({
  percent,
  usedTokens,
  windowTokens,
  className,
}: {
  percent: number | null | undefined
  usedTokens?: number | null
  windowTokens?: number | null
  className?: string
}) {
  const known = typeof percent === 'number' && Number.isFinite(percent)
  const value = known ? Math.max(0, Math.min(100, Math.round(percent))) : null
  const tone =
    value === null ? 'text-muted-foreground' : value >= 90 ? 'text-destructive' : value >= 75 ? 'text-amber-600 dark:text-amber-400' : 'text-emerald-600 dark:text-emerald-400'
  const stroke =
    value === null ? 'stroke-muted-foreground/40' : value >= 90 ? 'stroke-destructive' : value >= 75 ? 'stroke-amber-500' : 'stroke-emerald-500'
  const radius = 16
  const circumference = 2 * Math.PI * radius
  const dash = value === null ? 0 : (value / 100) * circumference
  const detail =
    value === null
      ? 'Context usage unknown'
      : usedTokens != null && windowTokens != null
        ? `${value}% · ${usedTokens.toLocaleString()} / ${windowTokens.toLocaleString()}`
        : `${value}%`

  return (
    <div
      role="meter"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={value ?? undefined}
      aria-valuetext={detail}
      aria-label="Context window usage"
      data-context-percent={value === null ? 'unknown' : String(value)}
      className={cn('flex items-center gap-3', className)}
    >
      <svg viewBox="0 0 40 40" className="size-10 shrink-0" aria-hidden>
        <circle cx="20" cy="20" r={radius} className="fill-none stroke-muted" strokeWidth="4" />
        <circle
          cx="20"
          cy="20"
          r={radius}
          className={cn('fill-none transition-[stroke-dasharray] duration-300', stroke)}
          strokeWidth="4"
          strokeLinecap="round"
          strokeDasharray={`${dash} ${circumference}`}
          transform="rotate(-90 20 20)"
        />
        <text x="20" y="22" textAnchor="middle" className={cn('fill-current text-[9px] font-semibold', tone)}>
          {value === null ? '?' : `${value}%`}
        </text>
      </svg>
      <div className="min-w-0 text-sm">
        <p className="font-medium">Context window</p>
        <p className="text-muted-foreground truncate">{detail}</p>
      </div>
    </div>
  )
}
