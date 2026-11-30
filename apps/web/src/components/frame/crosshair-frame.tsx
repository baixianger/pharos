import type { ReactNode } from 'react'
import { Guides } from '@/components/ui/guides'
import { cn } from '@/lib/utils'
import { frameTokens } from './tokens'

export type CrosshairFrameProps = {
  children: ReactNode
  className?: string
  extend?: 'none' | 'sm' | 'md'
}

/** Hard-edged crosshair chrome (十字标星). Decorative Guides + content. */
export function CrosshairFrame({
  children,
  className,
  extend = 'sm',
}: CrosshairFrameProps) {
  return (
    <div
      data-slot="crosshair-frame"
      className={cn('relative bg-background', frameTokens.radius, className)}
    >
      <Guides extend={extend} marks="corners" markShape="plus" />
      <div className="relative z-[1]">{children}</div>
    </div>
  )
}
