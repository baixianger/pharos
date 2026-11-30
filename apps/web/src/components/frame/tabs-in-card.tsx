import type { ReactNode } from 'react'
import { cn } from '@/lib/utils'
import { GridCard } from './flush-card-grid'
import { frameTokens } from './tokens'

export type TabsInCardProps = {
  children: ReactNode
  className?: string
}

/**
 * Full-width flush card that hosts a TabsList with hard edges forced on triggers.
 */
export function TabsInCard({ children, className }: TabsInCardProps) {
  return (
    <GridCard
      span={2}
      className={cn(
        'p-3',
        '[&_[data-slot=tabs-list]]:rounded-none',
        '[&_[data-slot=tabs-trigger]]:rounded-none',
        frameTokens.radius,
        className,
      )}
    >
      {children}
    </GridCard>
  )
}
