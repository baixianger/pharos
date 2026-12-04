---
summary: The single shared UI catalogue lists every component, its props and named variants; Machine and dev references compose these primitives.
---

# Shared UI

Import from this directory. Base UI primitives own interaction; CVA owns named visual variants. Tokens live in tokens.ts and src/index.css. Pages compose these components without duplicating chrome. No copied third-party blocks.

Card crosshair is a square, zero-padding grid cell with corner marks. GridCard composes that variant; FlushCardGrid owns the single outer border and zero gap. TabsInCard variant=default places the tab list in CardHeader of the first full-width grid cell. variant=hero places title and tabs inside a dedicated bordered GridCard on the left and metrics on the right (stacked on narrow screens); content cells are sibling GridCards directly below its bottom border. The title, header and metrics slots own content only; hero spacing and square crosshair chrome live in TabsInCard. Use Tabs variant=flush and TabsList variant=in-card. Table variant=hard owns Machine table density and horizontal rules. Button/Toggle shape=square selects hard edges.

/dev-ui-reference is lazy and gated by Vite DEV or VITE_PHAROS_UI_REFERENCE=1. It uses the authenticated production workspace shell. Machine fixture routes have been removed. Dialogs, sheets, menus, tooltips and popovers are opened with their controls.

Props below are TypeScript signatures: React.ComponentProps selects native element props; Base UI *.Props selects the installed primitive contract. All wrappers forward the remaining props. VariantProps refers to the named axes listed per file.

## workspace-header.tsx

`WorkspaceHeader({ title: string, leading?: ReactNode, actions?: ReactNode })` owns the compact workspace header. It has one fixed-density style, a single-line truncated title with the full name in its native tooltip, and nonshrinking controls. Pages supply content slots; title sizing and overflow rules stay here.

## sonner.tsx

`Toaster` mounts once in App, follows the root light/dark theme, and displays up to three dismissible notifications at bottom-right. `toast` is the shared Sonner API; features import it here. Use a scoped `id` to replace the same action's notification instead of stacking it.

Copy, save and successful refresh results, and nonblocking action failures use Sonner. Initial loading stays in its own region; form errors stay beside the field. Missing usable content, disconnection, permission errors, approvals and unknown write outcomes keep one recoverable local state. Background polling never produces a repeated toast stream. Do not duplicate one event in a toast and inline notice. `CodeBlockCopyButton` uses one toast for copy success/failure, without adding a second copied-state label.

## alert.tsx

CVA axes: alertVariants variant: default, destructive.

| Component | Props |
| --- | --- |
| `Alert` | `React.ComponentProps<"div"> & VariantProps<typeof alertVariants>` |
| `AlertTitle` | `React.ComponentProps<"div">` |
| `AlertDescription` | `React.ComponentProps<"div">` |
| `AlertAction` | `React.ComponentProps<"div">` |

## attachment.tsx

CVA axes: attachmentVariants size: default, sm, xs; attachmentVariants orientation: horizontal, vertical; attachmentMediaVariants variant: icon, image.

| Component | Props |
| --- | --- |
| `Attachment` | `React.ComponentProps<"div"> & VariantProps<typeof attachmentVariants> & { state?: "idle" \| "uploading" \| "processing" \| "error" \| "done" }` |
| `AttachmentMedia` | `React.ComponentProps<"div"> & VariantProps<typeof attachmentMediaVariants>` |
| `AttachmentContent` | `React.ComponentProps<"div">` |
| `AttachmentTitle` | `React.ComponentProps<"span">` |
| `AttachmentDescription` | `React.ComponentProps<"span">` |
| `AttachmentActions` | `React.ComponentProps<"div">` |
| `AttachmentAction` | `React.ComponentProps<typeof Button>` |
| `AttachmentTrigger` | `useRender.ComponentProps<"button"> & {}` |
| `AttachmentGroup` | `React.ComponentProps<"div">` |

## avatar.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `Avatar` | `AvatarPrimitive.Root.Props & { size?: "default" \| "sm" \| "lg" }` |
| `AvatarImage` | `AvatarPrimitive.Image.Props` |
| `AvatarFallback` | `AvatarPrimitive.Fallback.Props` |
| `AvatarBadge` | `React.ComponentProps<"span">` |
| `AvatarGroup` | `React.ComponentProps<"div">` |
| `AvatarGroupCount` | `React.ComponentProps<"div">` |

## badge.tsx

CVA axes: badgeVariants variant: default, secondary, destructive, outline, ghost, link.

| Component | Props |
| --- | --- |
| `Badge` | `useRender.ComponentProps<"span"> & VariantProps<typeof badgeVariants>` |

## breadcrumb.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `Breadcrumb` | `React.ComponentProps<"nav">` |
| `BreadcrumbList` | `React.ComponentProps<"ol">` |
| `BreadcrumbItem` | `React.ComponentProps<"li">` |
| `BreadcrumbLink` | `useRender.ComponentProps<"a">` |
| `BreadcrumbPage` | `React.ComponentProps<"span">` |
| `BreadcrumbSeparator` | `React.ComponentProps<"li">` |
| `BreadcrumbEllipsis` | `React.ComponentProps<"span">` |

## bubble.tsx

CVA axes: bubbleVariants variant: default, secondary, muted, tinted, outline, ghost, destructive; bubbleReactionsVariants side: top, bottom; bubbleReactionsVariants align: start, end.

| Component | Props |
| --- | --- |
| `BubbleGroup` | `React.ComponentProps<"div">` |
| `Bubble` | `React.ComponentProps<"div"> & VariantProps<typeof bubbleVariants> & { align?: "start" \| "end" }` |
| `BubbleContent` | `useRender.ComponentProps<"div"> & {}` |
| `BubbleReactions` | `React.ComponentProps<"div"> & { align?: "start" \| "end" side?: "top" \| "bottom" }` |

## button.tsx

CVA axes: buttonVariants variant: default, outline, secondary, ghost, destructive, link; buttonVariants size: default, xs, sm, lg, icon, "icon-xs", "icon-sm", "icon-lg"; buttonVariants shape: default, square.

| Component | Props |
| --- | --- |
| `Button` | `ButtonPrimitive.Props & VariantProps<typeof buttonVariants>` |

## card.tsx

CVA axes: cardVariants variant: default, crosshair; cardVariants span: 1, 2; cardHeaderVariants variant: default, "in-card".

| Component | Props |
| --- | --- |
| `Card` | `React.ComponentProps<"div"> & VariantProps<typeof cardVariants> & { size?: "default" \| "sm" }` |
| `CardHeader` | `React.ComponentProps<"div"> & VariantProps<typeof cardHeaderVariants>` |
| `CardTitle` | `React.ComponentProps<"div">` |
| `CardDescription` | `React.ComponentProps<"div">` |
| `CardAction` | `React.ComponentProps<"div">` |
| `CardContent` | `React.ComponentProps<"div">` |
| `CardFooter` | `React.ComponentProps<"div">` |

## code-block.tsx

CVA axes: codeBlockVariants variant: default, destructive; codeBlockLineVariants variant: default, added, removed, highlighted.

| Component | Props |
| --- | --- |
| `CodeBlock` | `React.ComponentProps<"div"> & VariantProps<typeof codeBlockVariants> & { size?: "default" \| "sm" }` |
| `CodeBlockHeader` | `React.ComponentProps<"div">` |
| `CodeBlockTitle` | `React.ComponentProps<"div">` |
| `CodeBlockActions` | `React.ComponentProps<"div">` |
| `CodeBlockCopyButton` | `React.ComponentProps<typeof Button> & { value: string }` |
| `CodeBlockContent` | `React.ComponentProps<"pre"> & { wrap?: boolean lineNumbers?: boolean startLine?: number }` |
| `CodeBlockLine` | `React.ComponentProps<"span"> & VariantProps<typeof codeBlockLineVariants>` |
| `CodeBlockFooter` | `React.ComponentProps<"div">` |

## collapsible.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `Collapsible` | `CollapsiblePrimitive.Root.Props` |
| `CollapsibleTrigger` | `CollapsiblePrimitive.Trigger.Props` |
| `CollapsibleContent` | `CollapsiblePrimitive.Panel.Props` |

## crosshair-frame.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `CrosshairFrame` | `CrosshairFrameProps` |

```ts
export type CrosshairFrameProps = {
  children: ReactNode
  className?: string
  extend?: 'none' | 'sm' | 'md'
}
```

## data-table.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `DataTable` | `DataTableProps` |
| `DataTableSortButton` | `DataTableSortButtonProps` |

```ts
export type DataTableProps = {
  /** Optional filter / archive controls above the table. */
  toolbar?: ReactNode
  children: ReactNode
  footer?: ReactNode
  className?: string
}
export type DataTableSortButtonProps = {
  label: string
  active?: boolean
  dir?: 'asc' | 'desc'
  onClick?: () => void
  className?: string
  align?: 'start' | 'end'
}
```

## dialog.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `Dialog` | `DialogPrimitive.Root.Props` |
| `DialogTrigger` | `DialogPrimitive.Trigger.Props & { asChild?: boolean }` |
| `DialogPortal` | `DialogPrimitive.Portal.Props` |
| `DialogClose` | `DialogPrimitive.Close.Props & { asChild?: boolean }` |
| `DialogOverlay` | `DialogPrimitive.Backdrop.Props` |
| `DialogContent` | `DialogPrimitive.Popup.Props & { showCloseButton?: boolean /** Compatibility: prefer Dialog `onOpenChange` + `details.cancel()`. */ onEscapeKeyDown?: (event: KeyboardEvent) => void onInteractOutside?: (event: Event) => void }` |
| `DialogHeader` | `React.ComponentProps<"div">` |
| `DialogFooter` | `React.ComponentProps<"div"> & { showCloseButton?: boolean }` |
| `DialogTitle` | `DialogPrimitive.Title.Props` |
| `DialogDescription` | `DialogPrimitive.Description.Props` |

## dropdown-menu.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `DropdownMenu` | `MenuPrimitive.Root.Props` |
| `DropdownMenuPortal` | `MenuPrimitive.Portal.Props` |
| `DropdownMenuTrigger` | `MenuPrimitive.Trigger.Props` |
| `DropdownMenuContent` | `MenuPrimitive.Popup.Props & Pick< MenuPrimitive.Positioner.Props, "align" \| "alignOffset" \| "side" \| "sideOffset" >` |
| `DropdownMenuGroup` | `MenuPrimitive.Group.Props` |
| `DropdownMenuLabel` | `MenuPrimitive.GroupLabel.Props & { inset?: boolean }` |
| `DropdownMenuItem` | `MenuPrimitive.Item.Props & { inset?: boolean variant?: "default" \| "destructive" }` |
| `DropdownMenuSub` | `MenuPrimitive.SubmenuRoot.Props` |
| `DropdownMenuSubTrigger` | `MenuPrimitive.SubmenuTrigger.Props & { inset?: boolean }` |
| `DropdownMenuSubContent` | `React.ComponentProps<typeof DropdownMenuContent>` |
| `DropdownMenuCheckboxItem` | `MenuPrimitive.CheckboxItem.Props & { inset?: boolean }` |
| `DropdownMenuRadioGroup` | `MenuPrimitive.RadioGroup.Props` |
| `DropdownMenuRadioItem` | `MenuPrimitive.RadioItem.Props & { inset?: boolean }` |
| `DropdownMenuSeparator` | `MenuPrimitive.Separator.Props` |
| `DropdownMenuShortcut` | `React.ComponentProps<"span">` |

## empty.tsx

CVA axes: emptyMediaVariants variant: default, icon.

| Component | Props |
| --- | --- |
| `Empty` | `React.ComponentProps<"div">` |
| `EmptyHeader` | `React.ComponentProps<"div">` |
| `EmptyMedia` | `React.ComponentProps<"div"> & VariantProps<typeof emptyMediaVariants>` |
| `EmptyTitle` | `React.ComponentProps<"div">` |
| `EmptyDescription` | `React.ComponentProps<"p">` |
| `EmptyContent` | `React.ComponentProps<"div">` |

## field.tsx

CVA axes: fieldVariants orientation: vertical, horizontal, responsive.

| Component | Props |
| --- | --- |
| `FieldSet` | `React.ComponentProps<"fieldset">` |
| `FieldLegend` | `React.ComponentProps<"legend"> & { variant?: "legend" \| "label" }` |
| `FieldGroup` | `React.ComponentProps<"div">` |
| `Field` | `React.ComponentProps<"div"> & VariantProps<typeof fieldVariants>` |
| `FieldContent` | `React.ComponentProps<"div">` |
| `FieldLabel` | `React.ComponentProps<typeof Label>` |
| `FieldTitle` | `React.ComponentProps<"div">` |
| `FieldDescription` | `React.ComponentProps<"p">` |
| `FieldSeparator` | `React.ComponentProps<"div"> & { children?: React.ReactNode }` |
| `FieldError` | `React.ComponentProps<"div"> & { errors?: Array<{ message?: string } \| undefined> }` |

## flush-card-grid.tsx

CVA axes: flushCardGridVariants variant: default, "in-card".

| Component | Props |
| --- | --- |
| `FlushCardGrid` | `FlushCardGridProps` |
| `GridCard` | `GridCardProps` |

```ts
export type FlushCardGridProps = VariantProps<typeof flushCardGridVariants> & {
  children: ReactNode
  className?: string
}
export type GridCardProps = {
  children: ReactNode
  className?: string
  span?: 1 | 2
}
```

## guides.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `Guides` | `GuidesProps` |
| `Mark` | `{ corner: 'tl' \| 'tr' \| 'bl' \| 'br'; shape: MarkShape }` |

```ts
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
```

## input.tsx

CVA axes: inputVariants variant: default, hard.

| Component | Props |
| --- | --- |
| `Input` | `React.ComponentProps<"input"> & VariantProps<typeof inputVariants>` |

## label.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `Label` | `React.ComponentProps<"label">` |

## marker.tsx

CVA axes: markerVariants variant: default, separator, border.

| Component | Props |
| --- | --- |
| `Marker` | `useRender.ComponentProps<"div"> & VariantProps<typeof markerVariants> & {}` |
| `MarkerIcon` | `React.ComponentProps<"span">` |
| `MarkerContent` | `React.ComponentProps<"span">` |

## message-scroller.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `MessageScrollerProvider` | `React.ComponentProps<typeof MessageScrollerPrimitive.Provider>` |
| `MessageScroller` | `React.ComponentProps<typeof MessageScrollerPrimitive.Root>` |
| `MessageScrollerViewport` | `React.ComponentProps<typeof MessageScrollerPrimitive.Viewport>` |
| `MessageScrollerContent` | `React.ComponentProps<typeof MessageScrollerPrimitive.Content>` |
| `MessageScrollerItem` | `React.ComponentProps<typeof MessageScrollerPrimitive.Item>` |
| `MessageScrollerButton` | `React.ComponentProps<typeof MessageScrollerPrimitive.Button> & Pick<React.ComponentProps<typeof Button>, "variant" \| "size">` |

## message.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `MessageGroup` | `React.ComponentProps<"div">` |
| `Message` | `React.ComponentProps<"div"> & { align?: "start" \| "end" }` |
| `MessageAvatar` | `React.ComponentProps<"div">` |
| `MessageContent` | `React.ComponentProps<"div">` |
| `MessageHeader` | `React.ComponentProps<"div">` |
| `MessageFooter` | `React.ComponentProps<"div">` |

## metric-bar.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `MetricBar` | `MetricBarProps` |
| `MetricStack` | `MetricStackProps` |

```ts
export type MetricBarProps = {
  label: string
  /** 0–100 when known; undefined → empty bar. */
  percent?: number
  display: string
  className?: string
  /** Right-aligned stack row (Machine poster). Default true. */
  end?: boolean
}
export type MetricStackProps = {
  rows: Array<Pick<MetricBarProps, 'label' | 'percent' | 'display'>>
  className?: string
}
```

## popover.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `Popover` | `PopoverPrimitive.Root.Props` |
| `PopoverTrigger` | `PopoverPrimitive.Trigger.Props` |
| `PopoverContent` | `PopoverPrimitive.Popup.Props & Pick< PopoverPrimitive.Positioner.Props, "align" \| "alignOffset" \| "side" \| "sideOffset" >` |
| `PopoverHeader` | `React.ComponentProps<"div">` |
| `PopoverTitle` | `PopoverPrimitive.Title.Props` |
| `PopoverDescription` | `PopoverPrimitive.Description.Props` |

## progress.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `Progress` | `ProgressPrimitive.Root.Props` |
| `ProgressTrack` | `ProgressPrimitive.Track.Props` |
| `ProgressIndicator` | `ProgressPrimitive.Indicator.Props` |
| `ProgressLabel` | `ProgressPrimitive.Label.Props` |
| `ProgressValue` | `ProgressPrimitive.Value.Props` |

## select.tsx

CVA axes: selectVariants variant: default, hard.

| Component | Props |
| --- | --- |
| `Select` | `ComponentProps<"select"> & VariantProps<typeof selectVariants>` |

## separator.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `Separator` | `SeparatorPrimitive.Props` |

## sheet.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `Sheet` | `SheetPrimitive.Root.Props` |
| `SheetTrigger` | `SheetPrimitive.Trigger.Props` |
| `SheetClose` | `SheetPrimitive.Close.Props` |
| `SheetPortal` | `SheetPrimitive.Portal.Props` |
| `SheetOverlay` | `SheetPrimitive.Backdrop.Props` |
| `SheetContent` | `SheetPrimitive.Popup.Props & { side?: "top" \| "right" \| "bottom" \| "left" showCloseButton?: boolean }` |
| `SheetHeader` | `React.ComponentProps<"div">` |
| `SheetFooter` | `React.ComponentProps<"div">` |
| `SheetTitle` | `SheetPrimitive.Title.Props` |
| `SheetDescription` | `SheetPrimitive.Description.Props` |

## sidebar.tsx

CVA axes: sidebarMenuButtonVariants variant: default, outline; sidebarMenuButtonVariants size: default, sm, lg.

| Component | Props |
| --- | --- |
| `SidebarProvider` | `React.ComponentProps<"div"> & { defaultOpen?: boolean open?: boolean onOpenChange?: (open: boolean) => void }` |
| `Sidebar` | `React.ComponentProps<"div"> & { side?: "left" \| "right" variant?: "sidebar" \| "floating" \| "inset" collapsible?: "offcanvas" \| "icon" \| "none" }` |
| `SidebarTrigger` | `React.ComponentProps<typeof Button>` |
| `SidebarRail` | `React.ComponentProps<"button">` |
| `SidebarInset` | `React.ComponentProps<"main">` |
| `SidebarInput` | `React.ComponentProps<typeof Input>` |
| `SidebarHeader` | `React.ComponentProps<"div">` |
| `SidebarFooter` | `React.ComponentProps<"div">` |
| `SidebarSeparator` | `React.ComponentProps<typeof Separator>` |
| `SidebarContent` | `React.ComponentProps<"div">` |
| `SidebarGroup` | `React.ComponentProps<"div">` |
| `SidebarGroupLabel` | `useRender.ComponentProps<"div"> & React.ComponentProps<"div">` |
| `SidebarGroupAction` | `useRender.ComponentProps<"button"> & React.ComponentProps<"button">` |
| `SidebarGroupContent` | `React.ComponentProps<"div">` |
| `SidebarMenu` | `React.ComponentProps<"ul">` |
| `SidebarMenuItem` | `React.ComponentProps<"li">` |
| `SidebarMenuButton` | `useRender.ComponentProps<"button"> & React.ComponentProps<"button"> & { isActive?: boolean tooltip?: string \| React.ComponentProps<typeof TooltipContent> } & VariantProps<typeof sidebarMenuButtonVariants>` |
| `SidebarMenuAction` | `useRender.ComponentProps<"button"> & React.ComponentProps<"button"> & { showOnHover?: boolean }` |
| `SidebarMenuBadge` | `React.ComponentProps<"div">` |
| `SidebarMenuSkeleton` | `React.ComponentProps<"div"> & { showIcon?: boolean }` |
| `SidebarMenuSub` | `React.ComponentProps<"ul">` |
| `SidebarMenuSubItem` | `React.ComponentProps<"li">` |
| `SidebarMenuSubButton` | `useRender.ComponentProps<"a"> & React.ComponentProps<"a"> & { size?: "sm" \| "md" isActive?: boolean }` |

```ts
type SidebarContextProps = {
  state: "expanded" | "collapsed"
  open: boolean
  setOpen: (open: boolean) => void
  openMobile: boolean
  setOpenMobile: (open: boolean) => void
  isMobile: boolean
  toggleSidebar: () => void
}
```

## skeleton.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `Skeleton` | `React.ComponentProps<"div">` |

## status-dot.tsx

CVA axes: statusDotVariants tone: ok, warn, danger, idle, muted.

| Component | Props |
| --- | --- |
| `StatusDot` | `StatusDotProps` |
| `StatusBadge` | `StatusBadgeProps` |

```ts
export type StatusTone = "ok" | "warn" | "danger" | "idle" | "muted"
export type StatusDotProps = {
  tone: StatusTone
  className?: string
  title?: string
}
export type StatusBadgeProps = {
  tone: StatusTone
  children: ReactNode
  className?: string
}
```

## switch.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `Switch` | `SwitchPrimitive.Root.Props & { size?: "sm" \| "default" }` |

## table.tsx

CVA axes: tableVariants variant: default, hard.

| Component | Props |
| --- | --- |
| `Table` | `React.ComponentProps<"table"> & VariantProps<typeof tableVariants>` |
| `TableHeader` | `React.ComponentProps<"thead">` |
| `TableBody` | `React.ComponentProps<"tbody">` |
| `TableFooter` | `React.ComponentProps<"tfoot">` |
| `TableRow` | `React.ComponentProps<"tr">` |
| `TableHead` | `React.ComponentProps<"th">` |
| `TableCell` | `React.ComponentProps<"td">` |
| `TableActions` | `{ children: ReactNode }` — intrinsic-width, single-line row actions |
| `TableCaption` | `React.ComponentProps<"caption">` |

## tabs-in-card.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `TabsInCard` | `TabsInCardProps` |

```ts
export type TabsInCardProps = {
  header: ReactNode
  children: ReactNode
  className?: string
  variant?: "default" | "hero"
  title?: ReactNode
  metrics?: ReactNode
}
```

## tabs.tsx

CVA axes: tabsVariants variant: default, flush; tabsListVariants variant: default, line, "in-card".

| Component | Props |
| --- | --- |
| `Tabs` | `TabsPrimitive.Root.Props & { variant?: "default" \| "flush" }` |
| `TabsList` | `TabsPrimitive.List.Props & VariantProps<typeof tabsListVariants>` |
| `TabsTrigger` | `TabsPrimitive.Tab.Props` |
| `TabsContent` | `TabsPrimitive.Panel.Props` |

## textarea.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `Textarea` | `React.ComponentProps<"textarea">` |

## toggle-group.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `ToggleGroup` | `Omit<ToggleGroupPrimitive.Props, "value" \| "defaultValue" \| "onValueChange" \| "multiple"> & VariantProps<typeof toggleVariants> & ToggleGroupSelectionProps` |
| `ToggleGroupItem` | `TogglePrimitive.Props & VariantProps<typeof toggleVariants>` |

```ts
type ToggleGroupSelectionProps = {
  /** Compatibility: `"multiple"` maps to `multiple`; `"single"` is default. */
  type?: "single" | "multiple"
  multiple?: boolean
  spacing?: number
  orientation?: "horizontal" | "vertical"
  value?: string | readonly string[]
  defaultValue?: string | readonly string[]
  // Loose for React setState compatibility across single/multiple modes.
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  onValueChange?: (value: any) => void
}
```

## toggle.tsx

CVA axes: toggleVariants variant: default, outline; toggleVariants size: default, sm, lg; toggleVariants shape: default, square.

| Component | Props |
| --- | --- |
| `Toggle` | `TogglePrimitive.Props & VariantProps<typeof toggleVariants>` |

## tooltip.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `TooltipProvider` | `TooltipPrimitive.Provider.Props` |
| `Tooltip` | `TooltipPrimitive.Root.Props` |
| `TooltipTrigger` | `TooltipPrimitive.Trigger.Props` |
| `TooltipContent` | `TooltipPrimitive.Popup.Props & Pick< TooltipPrimitive.Positioner.Props, "align" \| "alignOffset" \| "side" \| "sideOffset" >` |

## trace.tsx

Fixed visual style; any state/layout choices are listed in the props.

| Component | Props |
| --- | --- |
| `Trace` | `React.ComponentProps<"div">` |
| `TraceLine` | `React.ComponentProps<"span"> & { status?: "running" \| "error" \| "pending" }` |
| `TraceIcon` | `React.ComponentProps<"span">` |
| `TraceTitle` | `React.ComponentProps<"span">` |
| `TraceDescription` | `React.ComponentProps<"span">` |
| `TraceCollapsible` | `Omit<React.ComponentProps<typeof Collapsible>, "asChild" \| "open"> & ( \| { open?: undefined } \| { open: boolean onOpenChange: NonNullable< React.ComponentProps<typeof Collapsible>["onOpenChange"] > } )` |
| `TraceCollapsibleTrigger` | `Omit<React.ComponentProps<typeof CollapsibleTrigger>, "asChild">` |
| `TraceCollapsibleContent` | `Omit<React.ComponentProps<typeof CollapsibleContent>, "asChild">` |

## Utilities and tests

`index.ts` exports CrosshairFrame, FlushCardGrid, GridCard, MetricBar, MetricStack, StatusDot, StatusBadge, DataTable, DataTableSortButton, TabsInCard and their prop types, table class helpers and frameTokens. `tokens.ts` defines radius, border, borderWidth, gridGap, tableCellX/Y, tableHeader/Body/Num, rowHover/Rule. `frame.test.tsx` and `variants.test.tsx` verify grid composition, variants, and Base UI render composition. The Machine tests verify title, metrics and tabs share the hero through tab switches. TableActions (from table.tsx, children: ReactNode) keeps Open/Resume and other row actions on one line, allowing the enclosing table to scroll.

### DataTable header-filter variant

`DataTableHeaderFilter` uses a Base UI popover as the column control. Props: `label`, `active?`, `dir?`, `onSort(dir)`, `options?: string[]`, `selected?: string[]`, `onSelectionChange?(values)`, `search?`, `onSearchChange?(value)`. It provides explicit ascending/descending controls, multi-select values, active filter count and Clear filters. Keep headers visible for empty results. Machine Provider/Project/Status encode arrays in their existing URL keys; Title owns `mq` search.

`MetricBar` accepts `variant="default" | "quota"` and `resetsAt?: string`. Quota rows show the supplied value and reset timestamp, or `—` when unknown. Never synthesize percentages from session totals.
