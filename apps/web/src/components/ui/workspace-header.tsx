import type { ReactNode } from 'react'

export type WorkspaceHeaderProps = {
  title: string
  leading?: ReactNode
  actions?: ReactNode
}

/** Fixed workspace chrome; long resource names never displace its controls. */
export function WorkspaceHeader({ title, leading, actions }: WorkspaceHeaderProps) {
  return (
    <header data-slot="workspace-header" className="flex h-9 min-w-0 shrink-0 items-center gap-2 px-2">
      {leading}
      <h1 className="min-w-0 flex-1 truncate text-sm font-medium" title={title}>{title}</h1>
      {actions ? <div className="shrink-0">{actions}</div> : null}
    </header>
  )
}
