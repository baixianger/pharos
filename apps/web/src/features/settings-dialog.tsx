import { useState, type ReactNode } from 'react'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Sidebar, SidebarContent, SidebarGroup, SidebarGroupContent, SidebarMenu, SidebarMenuButton, SidebarMenuItem, SidebarProvider } from '@/components/ui/sidebar'
import { FolderKanban, Monitor, UserRound, Link } from 'lucide-react'

/** Adapted from @shadcn/sidebar-13 with only implemented settings sections. */
export function SettingsDialog({
  account,
  projects,
  node,
  connections,
  onClose,
  locked,
  initialSection = 'account',
}: {
  initialSection?: 'account' | 'projects' | 'node' | 'connections'
  account: ReactNode
  projects: ReactNode
  node?: ReactNode
  connections?: ReactNode
  onClose: () => void
  locked: boolean
}) {
  const [section, setSection] = useState<'account' | 'projects' | 'node' | 'connections'>(initialSection)
  const items = [
    { id: 'account' as const, label: 'Account', icon: UserRound },
    { id: 'projects' as const, label: 'Projects', icon: FolderKanban },
    ...(connections ? [{ id: 'connections' as const, label: 'Connections', icon: Link }] : []),
    ...(node ? [{ id: 'node' as const, label: 'Node', icon: Monitor }] : []),
  ]
  const body = section === 'account' ? account : section === 'projects' ? projects : section === 'connections' ? connections : node
  return (
    <Dialog open onOpenChange={(open, details) => { if (!open && locked) details.cancel(); else if (!open) onClose() }}>
      <DialogContent showCloseButton={!locked} className="max-h-[85vh] overflow-hidden p-0 sm:max-w-3xl">
        <DialogTitle className="sr-only">Settings</DialogTitle>
        <DialogDescription className="sr-only">Account, project, and Node settings</DialogDescription>
        <SidebarProvider className="min-h-0 min-w-0 items-start">
          <Sidebar collapsible="none" className="w-12 shrink-0 sm:w-40">
            <SidebarContent>
              <SidebarGroup>
                <SidebarGroupContent>
                  <SidebarMenu>
                    {items.map(item => (
                      <SidebarMenuItem key={item.id}>
                        <SidebarMenuButton
                          aria-label={item.label}
                          isActive={section === item.id}
                          disabled={locked && section !== item.id}
                          onClick={() => setSection(item.id)}
                        >
                          <item.icon />
                          <span className="hidden sm:inline">{item.label}</span>
                        </SidebarMenuButton>
                      </SidebarMenuItem>
                    ))}
                  </SidebarMenu>
                </SidebarGroupContent>
              </SidebarGroup>
            </SidebarContent>
          </Sidebar>
          <main className="flex max-h-[80vh] min-w-0 flex-1 flex-col overflow-y-auto p-6">{body}</main>
        </SidebarProvider>
      </DialogContent>
    </Dialog>
  )
}
