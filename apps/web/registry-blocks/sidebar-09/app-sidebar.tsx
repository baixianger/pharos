import type { ReactNode } from 'react'
import { Sidebar } from '@/components/ui/sidebar'

/** Adapted from @shadcn/sidebar-09: icon rail + resource pane, collapses to icons. */
export function AppSidebar({ rail, resources }: { rail: ReactNode; resources: ReactNode }) {
  return (
    <Sidebar collapsible="icon" className="overflow-hidden *:data-[sidebar=sidebar]:flex-row">
      <Sidebar collapsible="none" className="w-[calc(var(--sidebar-width-icon)+1px)]! border-r">
        {rail}
      </Sidebar>
      <Sidebar collapsible="none" className="hidden min-w-0 flex-1 md:flex">
        {resources}
      </Sidebar>
    </Sidebar>
  )
}
