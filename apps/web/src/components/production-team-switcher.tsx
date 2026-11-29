import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import {
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
} from '@/components/ui/sidebar'
import { Building2Icon, ChevronDownIcon, SettingsIcon } from 'lucide-react'

export function ProductionTeamSwitcher({
  organizations,
  activeTenantId,
  disabled,
  onSelect,
  onOpenSettings,
}: {
  organizations: { tenantId: string; name: string }[]
  activeTenantId?: string
  disabled?: boolean
  onSelect: (tenantId: string) => void
  onOpenSettings: () => void
}) {
  const active = organizations.find(item => item.tenantId === activeTenantId) ?? organizations[0]
  const label = active?.name ?? 'Select organization'
  return (
    <SidebarMenu>
      <SidebarMenuItem>
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
              <SidebarMenuButton
                size="sm"
                className="w-fit max-w-full gap-1.5 px-1.5"
                aria-label="Switch organization"
                title={label}
              />
            }
          >
            <div className="flex size-5 shrink-0 items-center justify-center rounded-md bg-sidebar-primary text-[0.65rem] font-medium text-sidebar-primary-foreground">
              {(label.slice(0, 1) || 'O').toUpperCase()}
            </div>
            <span className="truncate font-medium">{label}</span>
            <ChevronDownIcon className="size-3.5 opacity-50" />
          </DropdownMenuTrigger>
          <DropdownMenuContent className="w-64 rounded-lg" align="start" side="bottom" sideOffset={4}>
            <DropdownMenuGroup>
              <DropdownMenuLabel className="text-xs text-muted-foreground">Organizations</DropdownMenuLabel>
              {organizations.map(org => (
                <DropdownMenuItem
                  key={org.tenantId}
                  disabled={disabled}
                  className="gap-2 p-2"
                  onClick={() => onSelect(org.tenantId)}
                >
                  <div className="flex size-6 items-center justify-center rounded-md border">
                    <Building2Icon className="size-3.5" />
                  </div>
                  <span className="truncate">{org.name}</span>
                </DropdownMenuItem>
              ))}
            </DropdownMenuGroup>
            <DropdownMenuSeparator />
            <DropdownMenuGroup>
              <DropdownMenuItem className="gap-2 p-2" onClick={onOpenSettings}>
                <SettingsIcon className="size-4" />
                Settings
              </DropdownMenuItem>
            </DropdownMenuGroup>
          </DropdownMenuContent>
        </DropdownMenu>
      </SidebarMenuItem>
    </SidebarMenu>
  )
}
