import type { ReactNode } from 'react'
import { Guides } from '@/components/ui/guides'
import { cn } from '@/lib/utils'

/** Hard-edged crosshair frame shared by Machine poster, usage cards, and sessions table. */
export function MachineFrame({
  children,
  className,
  extend = 'sm',
}: {
  children: ReactNode
  className?: string
  extend?: 'none' | 'sm' | 'md'
}) {
  return (
    <div className={cn('relative bg-background', className)}>
      <Guides extend={extend} marks="corners" markShape="plus" />
      <div className="relative z-[1]">{children}</div>
    </div>
  )
}
