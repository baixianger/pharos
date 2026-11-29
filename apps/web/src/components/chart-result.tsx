import { BarChart3 } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import { Button } from '@/components/ui/button'
import { Card, CardAction, CardContent, CardFooter, CardHeader, CardTitle } from '@/components/ui/card'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'

export type ChartResultKind = 'columns' | 'bars' | 'pie'
export type ChartResultRow = { label: string; value?: number; display: string; chartLabel?: string }
export type ChartResultProps = {
  title: string
  icon?: ReactNode
  kind: ChartResultKind
  rows: ChartResultRow[]
  meta?: string
  valueMax?: number
}

const fills = ['fill-chart-1', 'fill-chart-2', 'fill-chart-3', 'fill-chart-4', 'fill-chart-5'] as const

function clamp(value: number | undefined, max: number): number | undefined {
  if (value == null || !Number.isFinite(value)) return undefined
  return Math.max(0, Math.min(max, value))
}

function polar(cx: number, cy: number, r: number, angle: number) {
  const rad = ((angle - 90) * Math.PI) / 180
  return { x: cx + r * Math.cos(rad), y: cy + r * Math.sin(rad) }
}

function slicePath(cx: number, cy: number, r: number, start: number, end: number) {
  if (end - start >= 359.99) return `M ${cx - r} ${cy} A ${r} ${r} 0 1 1 ${cx + r} ${cy} A ${r} ${r} 0 1 1 ${cx - r} ${cy}`
  const a = polar(cx, cy, r, start)
  const b = polar(cx, cy, r, end)
  const large = end - start > 180 ? 1 : 0
  return `M ${cx} ${cy} L ${a.x} ${a.y} A ${r} ${r} 0 ${large} 1 ${b.x} ${b.y} Z`
}

function ChartMarks({ kind, rows, valueMax }: { kind: ChartResultKind; rows: ChartResultRow[]; valueMax: number }) {
  if (kind === 'pie') {
    const total = rows.reduce((sum, row) => sum + (clamp(row.value, valueMax) ?? 0), 0)
    let angle = 0
    return (
      <svg viewBox="0 0 424 184" className="h-[184px] w-full" role="img" aria-label="Pie">
        {rows.map((row, i) => {
          const v = clamp(row.value, valueMax) ?? 0
          const sweep = total > 0 ? (v / total) * 360 : 0
          const start = angle
          angle += sweep
          return (
            <g key={row.label}>
              {sweep > 0 ? <path d={slicePath(140, 92, 70, start, start + sweep)} className={fills[i % fills.length]} /> : null}
              <text x="250" y={28 + i * 20} className="fill-foreground text-[11px]">{row.label} {row.chartLabel ?? row.display}</text>
            </g>
          )
        })}
      </svg>
    )
  }
  if (kind === 'bars') {
    const rowH = Math.max(20, 184 / Math.max(rows.length, 1))
    return (
      <svg viewBox={`0 0 424 ${Math.max(184, rowH * rows.length)}`} className="h-[184px] w-full" role="img" aria-label="Bars">
        {rows.map((row, i) => {
          const v = clamp(row.value, valueMax)
          const y = i * rowH
          const w = v == null ? 0 : (v / valueMax) * 280
          return (
            <g key={row.label}>
              <text x="0" y={y + rowH / 2 + 4} className="fill-muted-foreground text-[10px]">{row.label}</text>
              <rect x="88" y={y + 4} width={280} height={Math.max(8, rowH - 10)} rx="2" className="fill-muted" />
              <rect
                x="88"
                y={y + 4}
                width={w}
                height={Math.max(8, rowH - 10)}
                rx="2"
                className={fills[i % fills.length]}
                role="meter"
                aria-label={row.label}
                aria-valuemin={0}
                aria-valuemax={valueMax}
                aria-valuenow={v}
                aria-valuetext={row.display}
              />
              <text x="376" y={y + rowH / 2 + 4} className="fill-foreground text-[11px]">{row.chartLabel ?? row.display}</text>
            </g>
          )
        })}
      </svg>
    )
  }
  const n = Math.max(rows.length, 1)
  const slot = 360 / n
  return (
    <svg viewBox="0 0 424 184" className="h-[184px] w-full" role="img" aria-label="Columns">
      {rows.map((row, i) => {
        const v = clamp(row.value, valueMax)
        const h = v == null ? 0 : (v / valueMax) * 140
        const x = 32 + i * slot + slot / 2 - 14
        const y = 150 - h
        return (
          <g key={row.label}>
            <line x1="24" x2="400" y1="150" y2="150" className="stroke-border" />
            <rect
              x={x}
              y={y}
              width="28"
              height={h}
              rx="2"
              className={fills[i % fills.length]}
              role="meter"
              aria-label={row.label}
              aria-valuemin={0}
              aria-valuemax={valueMax}
              aria-valuenow={v}
              aria-valuetext={row.display}
            />
            <text x={x + 14} y="166" textAnchor="middle" className="fill-muted-foreground text-[10px]">{row.label}</text>
            <text x={x + 14} y={y - 6} textAnchor="middle" className="fill-foreground text-[11px]">{row.chartLabel ?? row.display}</text>
          </g>
        )
      })}
    </svg>
  )
}

export function ChartResult({ title, icon, kind, rows, meta, valueMax = 100 }: ChartResultProps) {
  const [view, setView] = useState<'chart' | 'table'>('chart')
  return (
    <Card size="sm">
      <CardHeader>
        <div className="flex min-w-0 items-center gap-2">
          <span className="bg-muted text-muted-foreground flex size-6 shrink-0 items-center justify-center overflow-hidden rounded-lg">
            {icon ?? <BarChart3 />}
          </span>
          <CardTitle className="min-w-0 truncate">{title}</CardTitle>
        </div>
        <CardAction>
          <ToggleGroup
            type="single"
            size="sm"
            value={view}
            onValueChange={value => { if (value === 'chart' || value === 'table') setView(value) }}
            aria-label="Chart or table"
          >
            <ToggleGroupItem value="chart">Chart</ToggleGroupItem>
            <ToggleGroupItem value="table">Table</ToggleGroupItem>
          </ToggleGroup>
        </CardAction>
      </CardHeader>
      <CardContent>
        {view === 'chart' ? (
          <ChartMarks kind={kind} rows={rows} valueMax={valueMax} />
        ) : (
          <div className="max-h-[184px] overflow-auto">
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>Name</TableHead>
                  <TableHead>Value</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {rows.map(row => (
                  <TableRow key={row.label}>
                    <TableCell>{row.label}</TableCell>
                    <TableCell className="tabular-nums">{row.display}</TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </div>
        )}
      </CardContent>
      {meta ? (
        <CardFooter>
          <p className="min-w-0 truncate text-muted-foreground">{meta}</p>
          <Button
            variant="ghost"
            size="sm"
            className="ml-auto"
            onClick={() => {
              const csv = ['Name,Value', ...rows.map(row => `${JSON.stringify(row.label)},${JSON.stringify(row.display)}`)].join('\n')
              void navigator.clipboard?.writeText(csv)
            }}
          >
            Copy
          </Button>
        </CardFooter>
      ) : null}
    </Card>
  )
}
