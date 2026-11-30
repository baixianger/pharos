import type { ReactNode } from 'react'
import { ChevronsUpDownIcon } from 'lucide-react'
import { cn } from '@/lib/utils'
import { frameTokens } from './tokens'

export type DataTableProps = {
  /** Optional filter / archive controls above the table. */
  toolbar?: ReactNode
  children: ReactNode
  footer?: ReactNode
  className?: string
}

/**
 * Hard-edged data table shell: optional toolbar, scroll body, footer.
 * Compose with shadcn `Table*` primitives + {@link dataTableHeadClass} helpers.
 */
export function DataTable({ toolbar, children, footer, className }: DataTableProps) {
  return (
    <div data-slot="data-table" className={cn(frameTokens.radius, className)}>
      {toolbar ? (
        <div data-slot="data-table-toolbar" className="flex flex-wrap items-center gap-2 p-3">
          {toolbar}
        </div>
      ) : null}
      <div data-slot="data-table-body" className="overflow-x-auto">
        {children}
      </div>
      {footer ? <div data-slot="data-table-footer" className="p-3">{footer}</div> : null}
    </div>
  )
}

/** Header cell classes — muted, normal weight, airy (service-health style). */
export const dataTableHeadClass = cn(
  'h-auto border-0',
  frameTokens.tableCellX,
  frameTokens.tableCellY,
  frameTokens.tableHeader,
)

/** Body cell — horizontal rules only (no per-cell grid). */
export const dataTableCellClass = cn(
  'border-0',
  frameTokens.tableCellX,
  frameTokens.tableCellY,
  frameTokens.tableBody,
)

export const dataTableNumClass = cn(dataTableCellClass, frameTokens.tableNum)

export const dataTableRowClass = cn(frameTokens.rowRule, 'align-middle', frameTokens.rowHover)

export type DataTableSortButtonProps = {
  label: string
  active?: boolean
  dir?: 'asc' | 'desc'
  onClick?: () => void
  className?: string
  align?: 'start' | 'end'
}

/** Muted sort control with chevrons (reference pattern; square hit target). */
export function DataTableSortButton({
  label,
  active,
  dir,
  onClick,
  className,
  align = 'start',
}: DataTableSortButtonProps) {
  return (
    <button
      type="button"
      className={cn(
        '-mx-1.5 inline-flex items-center gap-1 px-1.5 py-1 text-xs outline-none transition-colors',
        frameTokens.radius,
        'text-muted-foreground hover:text-foreground focus-visible:ring-ring/50 focus-visible:ring-[3px]',
        active && 'text-foreground',
        align === 'end' && 'ms-auto',
        className,
      )}
      aria-sort={active ? (dir === 'asc' ? 'ascending' : 'descending') : 'none'}
      onClick={onClick}
    >
      {label}
      {active ? (
        <span aria-hidden className="text-[0.65rem]">{dir === 'asc' ? '↑' : '↓'}</span>
      ) : (
        <ChevronsUpDownIcon className="size-3.5 opacity-60" aria-hidden />
      )}
    </button>
  )
}
