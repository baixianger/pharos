import type { ReactNode } from "react"
import * as A from "@/components/ui/alert"
import * as At from "@/components/ui/attachment"
import * as Av from "@/components/ui/avatar"
import * as Bc from "@/components/ui/breadcrumb"
import * as Bu from "@/components/ui/bubble"
import * as C from "@/components/ui/card"
import * as Code from "@/components/ui/code-block"
import * as Co from "@/components/ui/collapsible"
import * as D from "@/components/ui/dialog"
import * as Menu from "@/components/ui/dropdown-menu"
import * as E from "@/components/ui/empty"
import * as F from "@/components/ui/field"
import * as M from "@/components/ui/marker"
import * as Msg from "@/components/ui/message"
import * as Scroll from "@/components/ui/message-scroller"
import * as Pop from "@/components/ui/popover"
import * as P from "@/components/ui/progress"
import * as Sheet from "@/components/ui/sheet"
import * as Side from "@/components/ui/sidebar"
import * as T from "@/components/ui/table"
import * as Tabs from "@/components/ui/tabs"
import * as Tip from "@/components/ui/tooltip"
import * as Trace from "@/components/ui/trace"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Select } from "@/components/ui/select"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { Textarea } from "@/components/ui/textarea"
import { Separator } from "@/components/ui/separator"
import { Skeleton } from "@/components/ui/skeleton"
import { Switch } from "@/components/ui/switch"
import { Toggle } from "@/components/ui/toggle"
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group"
import { Guides } from "@/components/ui/guides"
import {
  CrosshairFrame,
  FlushCardGrid,
  GridCard,
  TabsInCard,
  MetricBar,
  MetricStack,
  StatusDot,
  StatusBadge,
  DataTable,
  DataTableSortButton,
  DataTableHeaderFilter,
} from "@/components/ui"

function Sample({ name, children }: { name: string; children: ReactNode }) {
  return (
    <section data-reference={name} className="min-w-0 border-b py-5">
      <h2 className="mb-4 text-sm font-medium">{name}</h2>
      <div className="flex flex-wrap items-start gap-5 [&>*]:max-w-full [&>*]:min-w-[min(100%,16rem)]">
        {children}
      </div>
    </section>
  )
}
function TableSample({ variant }: { variant: "default" | "hard" }) {
  return (
    <T.Table variant={variant}>
      <T.TableCaption>{variant} · static example</T.TableCaption>
      <T.TableHeader>
        <T.TableRow>
          <T.TableHead>Provider</T.TableHead>
          <T.TableHead>Sessions</T.TableHead>
        </T.TableRow>
      </T.TableHeader>
      <T.TableBody>
        <T.TableRow>
          <T.TableCell>Codex</T.TableCell>
          <T.TableCell>12</T.TableCell>
        </T.TableRow>
      </T.TableBody>
      <T.TableFooter>
        <T.TableRow>
          <T.TableCell>Total</T.TableCell>
          <T.TableCell>12</T.TableCell>
        </T.TableRow>
      </T.TableFooter>
    </T.Table>
  )
}
export function UiReferencePage() {
  return (
    <main data-ui-reference className="mx-auto max-w-6xl text-foreground">
      <h1 className="text-xl font-semibold">UI reference</h1>
      <Sample name="Card / FlushCardGrid / TabsInCard">
        {(["default", "crosshair"] as const).flatMap((variant) =>
          (["default", "sm"] as const).map((size) => (
            <C.Card key={variant + size} variant={variant} size={size}>
              <C.CardHeader>
                <C.CardTitle>
                  {variant} · {size}
                </C.CardTitle>
                <C.CardDescription>12</C.CardDescription>
                <C.CardAction>
                  <Button variant="ghost">⋯</Button>
                </C.CardAction>
              </C.CardHeader>
              <C.CardContent>12 sessions</C.CardContent>
              <C.CardFooter>
                <Button>Open</Button>
              </C.CardFooter>
            </C.Card>
          ))
        )}
        {(["default", "hero"] as const).map((variant) => (
          <Tabs.Tabs
            key={variant}
            defaultValue="usage"
            variant="flush"
            className="flex-1 basis-[40rem]"
          >
            <FlushCardGrid>
              <TabsInCard
                variant={variant}
                title={<C.CardTitle>Example · hero</C.CardTitle>}
                metrics={
                  <MetricStack
                    rows={[{ label: "CPU", percent: 42, display: "42%" }]}
                  />
                }
                header={
                  <Tabs.TabsList variant="in-card">
                    <Tabs.TabsTrigger value="usage">Usage</Tabs.TabsTrigger>
                    <Tabs.TabsTrigger value="sessions">
                      Sessions
                    </Tabs.TabsTrigger>
                  </Tabs.TabsList>
                }
              >
                <GridCard className="p-3">CPU</GridCard>
                <GridCard className="p-3">Memory</GridCard>
                <GridCard span={2} className="p-3">
                  Full width
                </GridCard>
              </TabsInCard>
            </FlushCardGrid>
          </Tabs.Tabs>
        ))}
      </Sample>
      <Sample name="Tabs">
        {(["default", "line", "in-card"] as const).map((variant) => (
          <Tabs.Tabs
            key={variant}
            defaultValue="one"
            variant={variant === "in-card" ? "flush" : "default"}
          >
            <Tabs.TabsList variant={variant}>
              <Tabs.TabsTrigger value="one">{variant}</Tabs.TabsTrigger>
              <Tabs.TabsTrigger value="two">Two</Tabs.TabsTrigger>
              <Tabs.TabsTrigger value="off" disabled>
                Disabled
              </Tabs.TabsTrigger>
            </Tabs.TabsList>
            <Tabs.TabsContent value="one">One</Tabs.TabsContent>
            <Tabs.TabsContent value="two">Two</Tabs.TabsContent>
          </Tabs.Tabs>
        ))}
      </Sample>
      <Sample name="DataTable header-filter (static example)">
        <DataTableHeaderFilter label="Example" options={['One', 'Two']} selected={['One']} onSort={() => {}} onSelectionChange={() => {}} />
      </Sample>
      <Sample name="Table / DataTable">
        {(["default", "hard"] as const).map((variant) => (
          <div key={variant} className="flex-1">
            <DataTable
              toolbar={<DataTableSortButton label={variant} />}
              footer={
                <DataTableSortButton
                  label="Sessions"
                  active
                  dir="desc"
                  align="end"
                />
              }
            >
              <TableSample variant={variant} />
            </DataTable>
          </div>
        ))}
      </Sample>
      <Sample name="MetricBar / MetricStack / StatusDot / StatusBadge">
        <MetricBar label="CPU" percent={42} display="42%" end={false} />
        <MetricBar label="Unknown" display="—" />
        <MetricBar variant="quota" label="Example 5h" display="42%" percent={42} resetsAt="2026-11-30T18:00:00Z" end={false} />
        <MetricStack
          rows={[
            { label: "Memory", percent: 70, display: "7 GiB" },
            { label: "Disk", percent: 30, display: "30%" },
          ]}
        />
        {(["ok", "warn", "danger", "idle", "muted"] as const).map((tone) => (
          <div key={tone}>
            <StatusDot tone={tone} title={tone} />
            <StatusBadge tone={tone}>{tone}</StatusBadge>
          </div>
        ))}
      </Sample>
      <Sample name="Button / Badge">
        {(
          [
            "default",
            "secondary",
            "outline",
            "ghost",
            "destructive",
            "link",
          ] as const
        ).map((variant) => (
          <div key={variant}>
            <Button variant={variant}>{variant}</Button>
            <Badge variant={variant}>{variant}</Badge>
          </div>
        ))}
        {(
          [
            "default",
            "xs",
            "sm",
            "lg",
            "icon",
            "icon-xs",
            "icon-sm",
            "icon-lg",
          ] as const
        ).map((size) => (
          <Button key={size} size={size} aria-label={size}>
            {size.startsWith("icon") ? "+" : size}
          </Button>
        ))}
        <Button shape="square">Square</Button>
        <Toggle shape="square">Square</Toggle>
        <Button disabled>Disabled</Button>
      </Sample>
      <Sample name="Input / Select / Label / Textarea / Switch">
        <Select aria-label="Default select">
          <option>Default</option>
        </Select>
        <Select variant="hard" aria-label="Hard select">
          <option>Hard</option>
        </Select>
        <Input variant="hard" aria-label="Hard input" placeholder="Hard" />
        <div>
          <Label htmlFor="reference-input">Name</Label>
          <Input id="reference-input" placeholder="Name" />
          <Input aria-label="Disabled input" disabled value="Disabled" />
          <Input
            aria-label="Invalid input"
            aria-invalid
            defaultValue="Invalid"
          />
        </div>
        <Textarea aria-label="Notes" placeholder="Notes" />
        <Switch aria-label="Enabled" defaultChecked />
        <Switch aria-label="Disabled switch" disabled />
      </Sample>
      <Sample name="Alert">
        {(["default", "destructive"] as const).map((variant) => (
          <A.Alert key={variant} variant={variant}>
            <A.AlertTitle>{variant}</A.AlertTitle>
            <A.AlertDescription>503</A.AlertDescription>
            <A.AlertAction>
              <Button variant="ghost">Retry</Button>
            </A.AlertAction>
          </A.Alert>
        ))}
      </Sample>
      <Sample name="Avatar">
        {(["sm", "default", "lg"] as const).map((size) => (
          <Av.AvatarGroup key={size}>
            <Av.Avatar size={size}>
              <Av.AvatarImage src="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='40' height='40'%3E%3Crect width='40' height='40' fill='%23666'/%3E%3C/svg%3E" />
              <Av.AvatarFallback>P</Av.AvatarFallback>
              <Av.AvatarBadge>+</Av.AvatarBadge>
            </Av.Avatar>
            <Av.AvatarGroupCount>+2</Av.AvatarGroupCount>
          </Av.AvatarGroup>
        ))}
      </Sample>
      <Sample name="Breadcrumb">
        <Bc.Breadcrumb>
          <Bc.BreadcrumbList>
            <Bc.BreadcrumbItem>
              <Bc.BreadcrumbLink href="/machines">Machines</Bc.BreadcrumbLink>
            </Bc.BreadcrumbItem>
            <Bc.BreadcrumbSeparator />
            <Bc.BreadcrumbItem>
              <Bc.BreadcrumbEllipsis />
            </Bc.BreadcrumbItem>
            <Bc.BreadcrumbSeparator />
            <Bc.BreadcrumbItem>
              <Bc.BreadcrumbPage>Reference</Bc.BreadcrumbPage>
            </Bc.BreadcrumbItem>
          </Bc.BreadcrumbList>
        </Bc.Breadcrumb>
      </Sample>
      <Sample name="Attachment">
        <At.AttachmentGroup>
          {(["default", "sm", "xs"] as const).flatMap((size) =>
            (["horizontal", "vertical"] as const).map((orientation) => (
              <At.Attachment
                key={size + orientation}
                size={size}
                orientation={orientation}
              >
                <At.AttachmentMedia>↑</At.AttachmentMedia>
                <At.AttachmentContent>
                  <At.AttachmentTitle>{size}</At.AttachmentTitle>
                  <At.AttachmentDescription>
                    {orientation}
                  </At.AttachmentDescription>
                </At.AttachmentContent>
                <At.AttachmentTrigger
                  aria-label={`Open ${size} ${orientation}`}
                />
                <At.AttachmentActions>
                  <At.AttachmentAction aria-label="Remove">
                    ×
                  </At.AttachmentAction>
                </At.AttachmentActions>
              </At.Attachment>
            ))
          )}
          {(["idle", "uploading", "processing", "error", "done"] as const).map(
            (state) => (
              <At.Attachment key={state} state={state}>
                <At.AttachmentMedia variant="image">▧</At.AttachmentMedia>
                <At.AttachmentContent>
                  <At.AttachmentTitle>{state}</At.AttachmentTitle>
                </At.AttachmentContent>
              </At.Attachment>
            )
          )}
        </At.AttachmentGroup>
      </Sample>
      <Sample name="Bubble / Message">
        {(
          ["default", "secondary", "outline", "ghost", "destructive"] as const
        ).map((variant, i) => (
          <Msg.MessageGroup key={variant}>
            <Msg.Message align={i % 2 ? "end" : "start"}>
              <Msg.MessageAvatar>P</Msg.MessageAvatar>
              <Msg.MessageContent>
                <Msg.MessageHeader>{variant}</Msg.MessageHeader>
                <Bu.BubbleGroup>
                  <Bu.Bubble variant={variant} align={i % 2 ? "end" : "start"}>
                    <Bu.BubbleContent>{variant}</Bu.BubbleContent>
                    <Bu.BubbleReactions
                      side={i % 2 ? "top" : "bottom"}
                      align={i % 2 ? "start" : "end"}
                    >
                      +1
                    </Bu.BubbleReactions>
                  </Bu.Bubble>
                </Bu.BubbleGroup>
                <Msg.MessageFooter>12:00</Msg.MessageFooter>
              </Msg.MessageContent>
            </Msg.Message>
          </Msg.MessageGroup>
        ))}
      </Sample>
      <Sample name="CodeBlock">
        {(["default", "destructive"] as const).flatMap((variant) =>
          (["default", "sm"] as const).map((size) => (
            <Code.CodeBlock key={variant + size} variant={variant} size={size}>
              <Code.CodeBlockHeader>
                <Code.CodeBlockTitle>
                  {variant} · {size}
                </Code.CodeBlockTitle>
                <Code.CodeBlockActions>
                  <Code.CodeBlockCopyButton value="pharos" />
                </Code.CodeBlockActions>
              </Code.CodeBlockHeader>
              <Code.CodeBlockContent lineNumbers wrap>
                <Code.CodeBlockLine>pharos</Code.CodeBlockLine>
                <Code.CodeBlockLine variant="added">+ added</Code.CodeBlockLine>
                <Code.CodeBlockLine variant="removed">
                  - removed
                </Code.CodeBlockLine>
                <Code.CodeBlockLine variant="highlighted">
                  highlighted
                </Code.CodeBlockLine>
              </Code.CodeBlockContent>
              <Code.CodeBlockFooter>Rust</Code.CodeBlockFooter>
            </Code.CodeBlock>
          ))
        )}
      </Sample>
      <Sample name="Collapsible / Trace">
        <Co.Collapsible defaultOpen>
          <Co.CollapsibleTrigger render={<Button />}>
            Details
          </Co.CollapsibleTrigger>
          <Co.CollapsibleContent>Open</Co.CollapsibleContent>
        </Co.Collapsible>
        <Trace.Trace>
          {(["running", "error", "pending"] as const).map((status) => (
            <Trace.TraceLine key={status} status={status}>
              <Trace.TraceIcon>›</Trace.TraceIcon>
              <Trace.TraceTitle>{status}</Trace.TraceTitle>
              <Trace.TraceDescription>1 ms</Trace.TraceDescription>
            </Trace.TraceLine>
          ))}
          <Trace.TraceCollapsible defaultOpen>
            <Trace.TraceCollapsibleTrigger>Tool</Trace.TraceCollapsibleTrigger>
            <Trace.TraceCollapsibleContent>Done</Trace.TraceCollapsibleContent>
          </Trace.TraceCollapsible>
        </Trace.Trace>
      </Sample>
      <Sample name="Empty">
        {(["default", "icon"] as const).map((variant) => (
          <E.Empty key={variant}>
            <E.EmptyHeader>
              <E.EmptyMedia variant={variant}>∅</E.EmptyMedia>
              <E.EmptyTitle>No sessions</E.EmptyTitle>
              <E.EmptyDescription>0</E.EmptyDescription>
            </E.EmptyHeader>
            <E.EmptyContent>
              <Button>Refresh</Button>
            </E.EmptyContent>
          </E.Empty>
        ))}
      </Sample>
      <Sample name="Field">
        {(["vertical", "horizontal", "responsive"] as const).map(
          (orientation) => (
            <F.FieldSet key={orientation}>
              <F.FieldLegend
                variant={orientation === "vertical" ? "legend" : "label"}
              >
                {orientation}
              </F.FieldLegend>
              <F.FieldGroup>
                <F.Field orientation={orientation}>
                  <F.FieldLabel>{orientation}</F.FieldLabel>
                  <F.FieldContent>
                    <F.FieldTitle>Name</F.FieldTitle>
                    <F.FieldDescription>12</F.FieldDescription>
                    <Input aria-label={`${orientation} name`} />
                    <F.FieldError>Required</F.FieldError>
                  </F.FieldContent>
                </F.Field>
              </F.FieldGroup>
              <F.FieldSeparator />
            </F.FieldSet>
          )
        )}
      </Sample>
      <Sample name="Marker">
        {(["default", "separator", "border"] as const).map((variant) => (
          <M.Marker key={variant} variant={variant}>
            <M.MarkerIcon>•</M.MarkerIcon>
            <M.MarkerContent>{variant}</M.MarkerContent>
          </M.Marker>
        ))}
      </Sample>
      <Sample name="Progress / Separator / Skeleton">
        <P.Progress value={42}>
          <P.ProgressLabel>Progress</P.ProgressLabel>
          <P.ProgressValue />
        </P.Progress>
        <Separator />
        <div className="h-8">
          <Separator orientation="vertical" />
        </div>
        <Skeleton className="h-8 w-40" />
      </Sample>
      <Sample name="Toggle / ToggleGroup">
        {(["default", "outline"] as const).flatMap((variant) =>
          (["default", "sm", "lg"] as const).map((size) => (
            <div key={variant + size}>
              <Toggle variant={variant} size={size}>
                {variant} · {size}
              </Toggle>
              <ToggleGroup variant={variant} size={size}>
                <ToggleGroupItem value="a">A</ToggleGroupItem>
                <ToggleGroupItem value="b">B</ToggleGroupItem>
              </ToggleGroup>
            </div>
          ))
        )}
      </Sample>
      <Sample name="CrosshairFrame / Guides">
        {(["none", "sm", "md"] as const).map((extend) => (
          <CrosshairFrame key={extend} extend={extend} className="p-5">
            {extend}
          </CrosshairFrame>
        ))}
        {(["solid", "dashed"] as const).flatMap((variant) =>
          (["plus", "dot", "square"] as const).map((markShape) => (
            <div className="relative p-5" key={variant + markShape}>
              <Guides variant={variant} markShape={markShape} marks="corners" />
              {variant} · {markShape}
            </div>
          ))
        )}
      </Sample>
      <Sample name="Guide axes / Vertical tabs">
        {(["none", "start", "top", "bottom", "corners"] as const).map(
          (marks) => (
            <div key={marks} className="relative p-5">
              <Guides marks={marks} />
              {marks}
            </div>
          )
        )}
        {(["both", "top", "bottom", "none"] as const).map((rules) => (
          <div key={rules} className="relative p-5">
            <Guides rules={rules} sides={false} />
            {rules}
          </div>
        ))}
        <div className="relative p-5">
          <Guides bleed extend="lg" marks="corners" />
          Bleed · lg
        </div>
        <Tabs.Tabs orientation="vertical" defaultValue="one">
          <Tabs.TabsList>
            <Tabs.TabsTrigger value="one">Vertical</Tabs.TabsTrigger>
            <Tabs.TabsTrigger value="two">Two</Tabs.TabsTrigger>
          </Tabs.TabsList>
          <Tabs.TabsContent value="one">One</Tabs.TabsContent>
        </Tabs.Tabs>
        <ToggleGroup orientation="vertical" spacing={0}>
          <ToggleGroupItem value="one">One</ToggleGroupItem>
          <ToggleGroupItem value="two">Two</ToggleGroupItem>
        </ToggleGroup>
      </Sample>
      <Sample name="Dialog / Sheet / Popover / Tooltip / DropdownMenu">
        <D.Dialog>
          <D.DialogTrigger render={<Button />}>Dialog</D.DialogTrigger>
          <D.DialogContent>
            <D.DialogHeader>
              <D.DialogTitle>Dialog</D.DialogTitle>
              <D.DialogDescription>12</D.DialogDescription>
            </D.DialogHeader>
            <D.DialogFooter>
              <D.DialogClose render={<Button />}>Close</D.DialogClose>
            </D.DialogFooter>
          </D.DialogContent>
        </D.Dialog>
        {(["top", "right", "bottom", "left"] as const).map((side) => (
          <Sheet.Sheet key={side}>
            <Sheet.SheetTrigger render={<Button />}>{side}</Sheet.SheetTrigger>
            <Sheet.SheetContent side={side}>
              <Sheet.SheetHeader>
                <Sheet.SheetTitle>{side}</Sheet.SheetTitle>
                <Sheet.SheetDescription>12</Sheet.SheetDescription>
              </Sheet.SheetHeader>
              <Sheet.SheetFooter>
                <Sheet.SheetClose render={<Button />}>Close</Sheet.SheetClose>
              </Sheet.SheetFooter>
            </Sheet.SheetContent>
          </Sheet.Sheet>
        ))}
        <Pop.Popover>
          <Pop.PopoverTrigger render={<Button />}>Popover</Pop.PopoverTrigger>
          <Pop.PopoverContent>
            <Pop.PopoverHeader>
              <Pop.PopoverTitle>Popover</Pop.PopoverTitle>
              <Pop.PopoverDescription>12</Pop.PopoverDescription>
            </Pop.PopoverHeader>
          </Pop.PopoverContent>
        </Pop.Popover>
        <Tip.Tooltip>
          <Tip.TooltipTrigger render={<Button />}>Tooltip</Tip.TooltipTrigger>
          <Tip.TooltipContent>Tooltip</Tip.TooltipContent>
        </Tip.Tooltip>
        <Menu.DropdownMenu>
          <Menu.DropdownMenuTrigger render={<Button />}>
            Menu
          </Menu.DropdownMenuTrigger>
          <Menu.DropdownMenuContent>
            <Menu.DropdownMenuGroup>
              <Menu.DropdownMenuLabel>Actions</Menu.DropdownMenuLabel>
              <Menu.DropdownMenuItem>
                Open<Menu.DropdownMenuShortcut>↵</Menu.DropdownMenuShortcut>
              </Menu.DropdownMenuItem>
              <Menu.DropdownMenuItem variant="destructive">
                Delete
              </Menu.DropdownMenuItem>
            </Menu.DropdownMenuGroup>
            <Menu.DropdownMenuSeparator />
            <Menu.DropdownMenuCheckboxItem checked>
              Enabled
            </Menu.DropdownMenuCheckboxItem>
            <Menu.DropdownMenuRadioGroup value="one">
              <Menu.DropdownMenuRadioItem value="one">
                One
              </Menu.DropdownMenuRadioItem>
            </Menu.DropdownMenuRadioGroup>
            <Menu.DropdownMenuSub>
              <Menu.DropdownMenuSubTrigger>More</Menu.DropdownMenuSubTrigger>
              <Menu.DropdownMenuSubContent>
                <Menu.DropdownMenuItem>Archive</Menu.DropdownMenuItem>
              </Menu.DropdownMenuSubContent>
            </Menu.DropdownMenuSub>
          </Menu.DropdownMenuContent>
        </Menu.DropdownMenu>
      </Sample>
      <Sample name="Sidebar">
        <div className="relative h-96 w-80">
          <Side.SidebarProvider className="h-full min-h-0">
            <Side.Sidebar collapsible="none">
              <Side.SidebarHeader>
                <Side.SidebarInput aria-label="Search reference" />
              </Side.SidebarHeader>
              <Side.SidebarContent>
                <Side.SidebarGroup>
                  <Side.SidebarGroupLabel>Reference</Side.SidebarGroupLabel>
                  <Side.SidebarGroupAction>+</Side.SidebarGroupAction>
                  <Side.SidebarGroupContent>
                    <Side.SidebarMenu>
                      {(["default", "outline"] as const).flatMap((variant) =>
                        (["sm", "default", "lg"] as const).map((size) => (
                          <Side.SidebarMenuItem key={variant + size}>
                            <Side.SidebarMenuButton
                              variant={variant}
                              size={size}
                            >
                              {variant} · {size}
                            </Side.SidebarMenuButton>
                            <Side.SidebarMenuAction>+</Side.SidebarMenuAction>
                            <Side.SidebarMenuBadge>2</Side.SidebarMenuBadge>
                          </Side.SidebarMenuItem>
                        ))
                      )}
                      <Side.SidebarMenuItem>
                        <Side.SidebarMenuSub>
                          <Side.SidebarMenuSubItem>
                            <Side.SidebarMenuSubButton size="sm">
                              Small
                            </Side.SidebarMenuSubButton>
                            <Side.SidebarMenuSubButton size="md">
                              Medium
                            </Side.SidebarMenuSubButton>
                          </Side.SidebarMenuSubItem>
                        </Side.SidebarMenuSub>
                      </Side.SidebarMenuItem>
                    </Side.SidebarMenu>
                  </Side.SidebarGroupContent>
                </Side.SidebarGroup>
              </Side.SidebarContent>
              <Side.SidebarSeparator />
              <Side.SidebarFooter>
                <Side.SidebarMenuSkeleton showIcon />
              </Side.SidebarFooter>
            </Side.Sidebar>
          </Side.SidebarProvider>
        </div>
      </Sample>
      <Sample name="Sidebar variants">
        {(["sidebar", "floating", "inset"] as const).map((variant) => (
          <div
            key={variant}
            className="relative h-64 w-72 overflow-hidden"
            style={{ transform: "translateX(0)" }}
          >
            <Side.SidebarProvider className="h-full min-h-0">
              <Side.Sidebar variant={variant}>
                <Side.SidebarHeader>{variant}</Side.SidebarHeader>
                <Side.SidebarContent>
                  <Side.SidebarMenu>
                    <Side.SidebarMenuItem>
                      <Side.SidebarMenuButton>Machines</Side.SidebarMenuButton>
                    </Side.SidebarMenuItem>
                  </Side.SidebarMenu>
                </Side.SidebarContent>
                <Side.SidebarRail />
              </Side.Sidebar>
              <Side.SidebarInset>
                <Side.SidebarTrigger />
              </Side.SidebarInset>
            </Side.SidebarProvider>
          </div>
        ))}
      </Sample>
      <Sample name="MessageScroller">
        <div className="h-32 w-full">
          <Scroll.MessageScrollerProvider>
            <Scroll.MessageScroller>
              <Scroll.MessageScrollerViewport>
                <Scroll.MessageScrollerContent>
                  <Scroll.MessageScrollerItem scrollAnchor>
                    First message
                  </Scroll.MessageScrollerItem>
                  <Scroll.MessageScrollerItem>
                    Last message
                  </Scroll.MessageScrollerItem>
                </Scroll.MessageScrollerContent>
              </Scroll.MessageScrollerViewport>
              <Scroll.MessageScrollerButton />
            </Scroll.MessageScroller>
          </Scroll.MessageScrollerProvider>
        </div>
      </Sample>
    </main>
  )
}
