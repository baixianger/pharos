/**
 * Screenshot-only page: `/dev-sessions-table`.
 * Bundled only when `VITE_PHAROS_MACHINE_FIXTURE=1` (or Vite DEV via the App gate).
 */
import { useState } from 'react'
import {
  CrosshairFrame,
  FlushCardGrid,
  GridCard,
  TabsInCard,
} from '@/components/frame'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import {
  MACHINE_SESSIONS_FIXTURE_PROJECTS,
  machineSessionsFixtureInventory,
} from '@/dev/machine-sessions-fixture'
import { MachineSessionsTable, type MachineSessionsFilters } from '@/features/machine-sessions-table'

const NODE = 'fixture-node'

export function MachineSessionsFixturePage() {
  const inventory = machineSessionsFixtureInventory(NODE)
  const [filters, setFilters] = useState<MachineSessionsFilters>({})
  return (
    <main className="bg-background text-foreground min-h-screen p-6" data-fixture="machine-sessions">
      <p className="text-muted-foreground mb-3 text-xs uppercase tracking-wide">Fixture</p>
      <section className="mx-auto flex max-w-6xl flex-col gap-0" aria-label="Fixture machine">
        <div className="-mb-px">
          <CrosshairFrame className="p-5 sm:p-8" extend="md">
            <div className="flex flex-col gap-2">
              <p className="text-muted-foreground text-xs uppercase tracking-[0.2em]">Machine</p>
              <h1 className="text-4xl font-semibold tracking-tight sm:text-5xl">fixture-host</h1>
              <p className="text-muted-foreground text-sm">Fixture</p>
            </div>
          </CrosshairFrame>
        </div>
        <Tabs value="sessions" className="gap-0">
          <FlushCardGrid>
            <TabsInCard>
              <TabsList>
                <TabsTrigger value="usage" disabled>Usage</TabsTrigger>
                <TabsTrigger value="sessions">Sessions</TabsTrigger>
              </TabsList>
            </TabsInCard>
            <GridCard span={2} className="flex flex-col gap-3 p-3">
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-muted-foreground text-xs">Fixture</span>
              </div>
              <MachineSessionsTable
                sessions={inventory.sessions}
                projects={MACHINE_SESSIONS_FIXTURE_PROJECTS}
                filters={filters}
                onFiltersChange={setFilters}
                onSelectSession={() => {}}
                filtersOnly
              />
            </GridCard>
            <GridCard span={2} className="overflow-x-auto">
              <MachineSessionsTable
                sessions={inventory.sessions}
                projects={MACHINE_SESSIONS_FIXTURE_PROJECTS}
                filters={filters}
                onFiltersChange={setFilters}
                onSelectSession={() => {}}
                tableOnly
              />
            </GridCard>
          </FlushCardGrid>
        </Tabs>
      </section>
    </main>
  )
}
