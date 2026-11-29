import { useState, type ReactNode } from 'react'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Sidebar, SidebarContent, SidebarGroup, SidebarGroupContent, SidebarMenu, SidebarMenuButton, SidebarMenuItem, SidebarProvider } from '@/components/ui/sidebar'
import { FolderKanban, UserRound } from 'lucide-react'

/** Adapted from @shadcn/sidebar-13 with only implemented settings sections. */
export function SettingsDialog({ account, projects, onClose, locked, initialSection = 'account' }: { initialSection?: 'account' | 'projects'; account: ReactNode; projects: ReactNode; onClose: () => void; locked: boolean }) {
  const [section, setSection] = useState<'account' | 'projects'>(initialSection)
  const items = [{ id: 'account', label: 'Account', icon: UserRound }, { id: 'projects', label: 'Projects', icon: FolderKanban }] as const
  return <Dialog open onOpenChange={(open, details) => { if (!open && locked) details.cancel(); else if (!open) onClose() }}><DialogContent showCloseButton={!locked} className="max-h-[85vh] overflow-hidden p-0 sm:max-w-3xl"><DialogTitle className="sr-only">Settings</DialogTitle><DialogDescription className="sr-only">Account and project settings</DialogDescription><SidebarProvider className="min-h-0 min-w-0 items-start"><Sidebar collapsible="none" className="w-12 shrink-0 sm:w-40"><SidebarContent><SidebarGroup><SidebarGroupContent><SidebarMenu>{items.map(item => <SidebarMenuItem key={item.id}><SidebarMenuButton aria-label={item.label} isActive={section === item.id} disabled={locked && section !== item.id} onClick={() => setSection(item.id)}><item.icon /><span className="hidden sm:inline">{item.label}</span></SidebarMenuButton></SidebarMenuItem>)}</SidebarMenu></SidebarGroupContent></SidebarGroup></SidebarContent></Sidebar><main className="flex max-h-[80vh] min-w-0 flex-1 flex-col overflow-y-auto p-6">{section === 'account' ? account : projects}</main></SidebarProvider></DialogContent></Dialog>
}
