import { useQuery } from '@tanstack/react-query'
import { Alert, AlertTitle } from '@/components/ui/alert'
import { createHostedMachineReader, readAllOwnerSessions } from '@/data/machine-read'
import { SessionWorkspace } from './session-workspace'

/** Resolve only against the authenticated Server's actual Node inventory. */
export function ServerSessionSelection({ tenant, principal, revision, nodeId, sessionId }: { tenant: string; principal: string; revision: number; nodeId: string; sessionId: string }) {
  const inventory = useQuery({ queryKey: ['server-session-selection', tenant, principal, revision, nodeId], retry: false, queryFn: ({ signal }) => readAllOwnerSessions(createHostedMachineReader(tenant, nodeId), signal) })
  if (inventory.isLoading) return <Alert><AlertTitle>Loading session</AlertTitle></Alert>
  if (inventory.isError) return <Alert variant="destructive"><AlertTitle>Session unavailable</AlertTitle></Alert>
  const session = inventory.data?.sessions.find(item => item.nodeId === nodeId && item.sessionId === sessionId)
  if (!session) return <Alert><AlertTitle>Session unavailable</AlertTitle></Alert>
  return <SessionWorkspace server={{ tenant, principal, authorizationRevision: revision, session: { ...session } }} selection={{ nodeId, sessionId }} frameUrl="/dsh-session/index.html" />
}
