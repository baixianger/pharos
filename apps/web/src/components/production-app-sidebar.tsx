import type { ReactNode } from 'react'
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupContent,
  SidebarHeader,
  SidebarRail,
} from '@/components/ui/sidebar'

/**
 * Pharos production sidebar slots (owned structure):
 * brand → nav (flat 5-peer menu items) → list → account.
 * Spec: docs/research/super-agent-cards/production-shell-style.md
 */
export function ProductionAppSidebar({
  brand,
  nav,
  list,
  account,
}: {
  brand: ReactNode
  nav: ReactNode
  list?: ReactNode
  account?: ReactNode
}) {
  return (
    <Sidebar collapsible="icon" className="border-r">
      <SidebarHeader className="h-9 justify-center gap-0 border-0 p-0 px-1">{brand}</SidebarHeader>
      <SidebarContent className="gap-0 overflow-hidden p-0">
        <SidebarGroup className="p-0 px-1 pt-1">
          <SidebarGroupContent className="gap-px">{nav}</SidebarGroupContent>
        </SidebarGroup>
        {list ? (
          <div className="flex min-h-0 flex-1 flex-col overflow-hidden group-data-[collapsible=icon]:hidden">
            {list}
          </div>
        ) : null}
      </SidebarContent>
      {account ? <SidebarFooter className="gap-0 border-0 p-0 px-1 pb-1">{account}</SidebarFooter> : null}
      <SidebarRail />
    </Sidebar>
  )
}
