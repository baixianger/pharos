import { useMemo } from 'react'
import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import type { DirectoryNode } from '@/data/hosted-directory'
import { createHostedMachineReader } from '@/data/machine-read'
import { MachineDetails } from '@/features/machine-details'

const presenceLabel = { recent: 'Recent', stale: 'Stale', unknown: 'Unknown' } as const

export type MachinePaneProps = {
  node: DirectoryNode | null
  principalId?: string
  tenantId?: string
  onSelectSession?: (nodeId: string, sessionId: string) => void
}

/** Tenant directory Machine detail; own nodes load Server-mirrored usage/inventory. */
export function MachinePane({ node, principalId, tenantId, onSelectSession }: MachinePaneProps) {
  if (!node) {
    return (
      <Empty>
        <EmptyHeader>
          <EmptyTitle>None</EmptyTitle>
        </EmptyHeader>
      </Empty>
    )
  }
  const mine = Boolean(principalId && node.ownerPrincipalId === principalId)
  if (mine && tenantId) {
    return <OwnedMachinePane node={node} tenantId={tenantId} onSelectSession={onSelectSession} />
  }
  return (
    <section className="flex min-w-0 flex-col gap-3" aria-label={node.displayName}>
      <p className="text-muted-foreground text-xs">{presenceLabel[node.presence]} · Unavailable</p>
    </section>
  )
}

function OwnedMachinePane({
  node,
  tenantId,
  onSelectSession,
}: {
  node: DirectoryNode
  tenantId: string
  onSelectSession?: (nodeId: string, sessionId: string) => void
}) {
  const reader = useMemo(
    () => createHostedMachineReader(tenantId, node.nodeId),
    [tenantId, node.nodeId],
  )
  return (
    <MachineDetails
      reader={reader}
      displayName={node.displayName}
      onSelectSession={(_nodeId, sessionId) => onSelectSession?.(node.nodeId, sessionId)}
    />
  )
}
