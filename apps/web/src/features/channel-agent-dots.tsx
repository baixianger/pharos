import { useQuery } from '@tanstack/react-query'
import { createHostedClient } from '@/data/hosted-collaboration'
import { MemberAgentStatusDot } from '@/features/agent-status-dot'

const client = createHostedClient()

/** Compact per-agent status dots for a channel row in the production sidebar. */
export function ChannelAgentDots({
  tenant,
  channelId,
  principal,
  revision,
}: {
  tenant: string
  channelId: string
  principal: string
  revision: number
}) {
  const members = useQuery({
    queryKey: ['channel-sidebar-members', principal, tenant, revision, channelId],
    queryFn: ({ signal }) => client.members(tenant, channelId, signal),
    retry: false,
    staleTime: 10_000,
    refetchOnWindowFocus: false,
  })
  const targets = useQuery({
    queryKey: ['channel-sidebar-targets', principal, tenant, revision, channelId],
    queryFn: ({ signal }) => client.targets(tenant, channelId, signal),
    retry: false,
    staleTime: 10_000,
    refetchOnWindowFocus: false,
  })
  const agents = members.data?.filter(member => member.kind === 'agent') ?? []
  if (members.isError || agents.length === 0) return null
  return (
    <span className="ms-auto flex items-center gap-1" aria-label="Agent status">
      {agents.map(agent => (
        <MemberAgentStatusDot
          key={JSON.stringify([agent.kind, agent.actorId, agent.sessionRef])}
          tenant={tenant}
          member={agent}
          targets={targets.isSuccess ? targets.data : undefined}
          pollMs={30_000}
        />
      ))}
    </span>
  )
}
