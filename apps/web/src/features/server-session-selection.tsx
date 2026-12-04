import { useQuery } from '@tanstack/react-query'
import { useEffect } from 'react'
import { Alert, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import type { LocalSession } from '@/data/machine-read'
import { hostedSessionMetadata } from '@/data/hosted-session-navigation'
import { SessionWorkspace } from './session-workspace'

/** Resolve only against the authenticated Server's actual Node inventory. */
export function ServerSessionSelection({ tenant, principal, revision, nodeId, sessionId, onResolve }: { tenant: string; principal: string; revision: number; nodeId: string; sessionId: string; onResolve?: (session: LocalSession) => void }) {
  const inventory = useQuery(hostedSessionMetadata(tenant, principal, nodeId, sessionId, revision))
  const session = inventory.data?.sessions.find(item => item.nodeId === nodeId && item.sessionId === sessionId)
  useEffect(() => { if (!inventory.isError && session) onResolve?.(session) }, [session, onResolve, inventory.isError])
  if (inventory.isLoading) return <Alert><AlertTitle>Loading session</AlertTitle></Alert>
  if (inventory.isError) return <Alert variant="destructive"><AlertTitle>Session unavailable</AlertTitle><Button variant="outline" size="sm" onClick={() => void inventory.refetch()}>Retry</Button></Alert>
  if (!session) return <Alert><AlertTitle>Session unavailable</AlertTitle></Alert>
  return <SessionWorkspace server={{ tenant, principal, authorizationRevision: revision, session: { ...session } }} selection={{ nodeId, sessionId }} frameUrl="/dsh-session/index.html" />
}
