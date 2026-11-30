# Frame components

Hard-edged Pharos chrome shared by the Machine page (and adoptable later). Tokens live in `tokens.ts` + CSS vars `--frame-*` in `src/index.css`. **Radius is always 0** (`rounded-none`).

| Component | Props | Role |
|---|---|---|
| `CrosshairFrame` | `children`, `className?`, `extend?: 'none'\|'sm'\|'md'` | Poster / standalone panel with Guides crosshair |
| `FlushCardGrid` | `children`, `className?` | Zero-gap 1px border grid; outer start/top edges |
| `GridCard` | `children`, `className?`, `span?: 1\|2` | One flush cell; joint crosshair marks |
| `MetricBar` | `label`, `percent?`, `display`, `className?`, `end?` | Label + tabular value + hard meter |
| `MetricStack` | `rows[]`, `className?` | Vertical stack of `MetricBar` |
| `StatusDot` | `tone`, `className?`, `title?` | Square status mark (`ok`\|`warn`\|`danger`\|`idle`\|`muted`) |
| `StatusBadge` | `tone`, `children`, `className?` | Dot + label |
| `DataTable` | `toolbar?`, `children`, `footer?`, `className?` | Toolbar + scroll body + footer shell |
| `DataTableSortButton` | `label`, `active?`, `dir?`, `onClick?`, `align?` | Muted header sort control |
| `TabsInCard` | `children`, `className?` | Full-width `GridCard` forcing square tabs |
| `frameTokens` | — | Shared class tokens (border, radius, table density) |

Helpers: `dataTableHeadClass`, `dataTableCellClass`, `dataTableNumClass`, `dataTableRowClass`.

Import from `@/components/frame`. Do not copy third-party block source; translate only.
