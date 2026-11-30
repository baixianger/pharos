/** Central visual tokens for frame primitives (hard-edge Pharos chrome). */
export const frameTokens = {
  /** Always square — never inherit reference block radius. */
  radius: 'rounded-none',
  border: 'border-border',
  borderWidth: 'border',
  /** Flush grid gap between cells. */
  gridGap: 'gap-0',
  /** Table header / body cell padding (matches service-health density). */
  tableCellX: 'px-3',
  tableCellY: 'py-3',
  tableHeader: 'font-normal text-muted-foreground text-xs',
  tableBody: 'text-sm',
  tableNum: 'text-end tabular-nums',
  rowHover: 'hover:bg-muted/40',
  rowRule: 'border-t border-border',
} as const
