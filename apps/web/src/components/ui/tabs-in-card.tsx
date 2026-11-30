import type { ReactNode } from "react"
import { CardHeader } from "./card"
import { FlushCardGrid, GridCard } from "./flush-card-grid"

export type TabsInCardProps = {
  header: ReactNode
  children: ReactNode
  className?: string
}

/** One full-width card: tab header and flush content cells share its frame. */
export function TabsInCard({ header, children, className }: TabsInCardProps) {
  return (
    <GridCard span={2} className={className}>
      <CardHeader variant="in-card">{header}</CardHeader>
      <FlushCardGrid variant="in-card">{children}</FlushCardGrid>
    </GridCard>
  )
}
