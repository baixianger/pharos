/**
 * Screenshot-only page: `/dev-sessions-table`.
 * Bundled only when `VITE_PHAROS_MACHINE_FIXTURE=1` (or Vite DEV via the App gate).
 */
import { useState } from "react"
import {
  FlushCardGrid,
  GridCard,
  MetricStack,
  TabsInCard,
} from "@/components/ui"
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs"
import {
  MACHINE_SESSIONS_FIXTURE_PROJECTS,
  machineSessionsFixtureInventory,
} from "@/dev/machine-sessions-fixture"
import {
  MachineSessionsTable,
  type MachineSessionsFilters,
} from "@/features/machine-sessions-table"

const NODE = "fixture-node"

export function MachineSessionsFixturePage() {
  const inventory = machineSessionsFixtureInventory(NODE)
  const [filters, setFilters] = useState<MachineSessionsFilters>({})
  return (
    <main
      className="min-h-screen bg-background p-6 text-foreground"
      data-fixture="machine-sessions"
    >
      <p className="mb-3 text-xs tracking-wide text-muted-foreground uppercase">
        Fixture
      </p>
      <section
        className="mx-auto flex max-w-6xl flex-col gap-0"
        aria-label="Fixture machine"
      >
        <Tabs value="sessions" variant="flush">
          <FlushCardGrid>
            <TabsInCard
              variant="hero"
              title={
                <>
                  <p className="text-xs tracking-[0.2em] text-muted-foreground uppercase">
                    Machine
                  </p>
                  <h1 className="text-4xl font-semibold tracking-tight sm:text-5xl">
                    fixture-host
                  </h1>
                  <p className="text-sm text-muted-foreground">Fixture</p>
                </>
              }
              metrics={
                <MetricStack
                  rows={["CPU", "GPU", "RAM", "ROM"].map((label) => ({
                    label,
                    display: "—",
                  }))}
                />
              }
              header={
                <TabsList variant="in-card">
                  <TabsTrigger value="usage" disabled>
                    Usage
                  </TabsTrigger>
                  <TabsTrigger value="sessions">Sessions</TabsTrigger>
                  <TabsTrigger value="projects" disabled>
                    Projects
                  </TabsTrigger>
                </TabsList>
              }
            >
              <GridCard span={2} className="flex flex-col gap-3 p-3">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-xs text-muted-foreground">Fixture</span>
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
            </TabsInCard>
          </FlushCardGrid>
        </Tabs>
      </section>
    </main>
  )
}
