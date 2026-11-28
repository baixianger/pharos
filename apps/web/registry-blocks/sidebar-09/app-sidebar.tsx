import type { ReactNode } from 'react'
import { Sidebar, SidebarContent, SidebarGroup, SidebarGroupContent } from '@/components/ui/sidebar'

/** Adapted from @shadcn/sidebar-09: icon rail and resource sidebar beside the content inset. */
export function AppSidebar({ rail, resources }: { rail: ReactNode; resources: ReactNode }) {
  return <Sidebar collapsible="none" className="hidden flex-row overflow-hidden md:flex">
    <Sidebar collapsible="none" className="w-[calc(var(--sidebar-width-icon)+1px)]! border-r">{rail}</Sidebar>
    <Sidebar collapsible="none" className="hidden min-w-0 flex-1 md:flex"><SidebarContent><SidebarGroup><SidebarGroupContent>{resources}</SidebarGroupContent></SidebarGroup></SidebarContent></Sidebar>
  </Sidebar>
}
