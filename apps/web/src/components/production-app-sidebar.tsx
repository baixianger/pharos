import type { ReactNode } from 'react'
import {
  Sidebar,
  SidebarContent,
  SidebarHeader,
  SidebarRail,
} from '@/components/ui/sidebar'

/** Dense hosted shell: Team+User header, primary nav + section resources. No icon rail. */
export function ProductionAppSidebar({
  header,
  children,
}: {
  header: ReactNode
  children: ReactNode
}) {
  return (
    <Sidebar collapsible="icon" className="border-r">
      <SidebarHeader className="gap-2 border-b p-2">{header}</SidebarHeader>
      <SidebarContent className="gap-0">{children}</SidebarContent>
      <SidebarRail />
    </Sidebar>
  )
}
