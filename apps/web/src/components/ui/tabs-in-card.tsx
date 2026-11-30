import type { ReactNode } from "react"
import { CardHeader } from "./card"
import { FlushCardGrid, GridCard } from "./flush-card-grid"

export type TabsInCardProps = {
  header: ReactNode
  children: ReactNode
  className?: string
  variant?: "default" | "hero"
  title?: ReactNode
  metrics?: ReactNode
}

/** One full-width card: tab header and flush content cells share its frame. */
export function TabsInCard({
  header,
  children,
  className,
  variant = "default",
  title,
  metrics,
}: TabsInCardProps) {
  if (variant === "hero") {
    return <>
      <GridCard span={2} className={className}>
        <div data-slot="card-hero" className="flex flex-col gap-6 p-5 sm:flex-row sm:items-end sm:justify-between sm:p-8">
          <div data-slot="hero-title-tabs" className="flex min-w-0 flex-col items-start gap-3">
            <div className="flex min-w-0 flex-col gap-2">{title}</div>
            {header}
          </div>
          {metrics}
        </div>
      </GridCard>
      {children}
    </>
  }
  return (
    <GridCard span={2} className={className}>
      <CardHeader variant="in-card">{header}</CardHeader>
      <FlushCardGrid variant="in-card">{children}</FlushCardGrid>
    </GridCard>
  )
}
