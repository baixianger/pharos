import { useEffect, useState } from 'react'
import { cn } from 'cn'
import {
  formatAgentStatusLabel,
  getHostedAgentStatus,
  toAgentDisplayState,
  type AgentDisplayState,
} from '@/data/agent-status'
import type { ChannelMember, ExecutionTarget } from '@/data/hosted-collaboration'

const DOT_CLASS: Record<AgentDisplayState, string> = {
  idle: 'bg-emerald-500',
  working: 'bg-amber-500',
  waiting_human: 'bg-orange-500',
  offline: 'bg-muted-foreground/50',
  unknown: 'bg-muted-foreground/30',
}

export function resolveAgentNodeId(member: ChannelMember, targets: ExecutionTarget[] | undefined): string | null {
  if (member.kind !== 'agent' || !member.sessionRef) return null
  return targets?.find(target => target.sessionRef === member.sessionRef)?.nodeId ?? null
}

export function AgentStatusDot({
  state,
  className,
  title,
}: {
  state: AgentDisplayState
  className?: string
  title?: string
}) {
  const label = title ?? formatAgentStatusLabel(state)
  return (
    <span
      role="status"
      aria-label={`Agent status: ${label}`}
      data-agent-status={state}
      title={label}
      className={cn('inline-block size-2 shrink-0 rounded-full', DOT_CLASS[state], className)}
    />
  )
}

/** Compact hosted poller — display-only; never gates auth/delivery/approval. */
function PolledAgentStatusDot({
  tenant,
  nodeId,
  sessionId,
  pollMs = 15_000,
  className,
}: {
  tenant: string
  nodeId: string
  sessionId: string
  pollMs?: number
  className?: string
}) {
  const [state, setState] = useState<AgentDisplayState | null>(null)
  const key = JSON.stringify([tenant, nodeId, sessionId])
  useEffect(() => {
    const controller = new AbortController()
    let alive = true
    const load = () => {
      void getHostedAgentStatus(tenant, nodeId, sessionId, controller.signal).then(
        snap => { if (alive) setState(toAgentDisplayState(snap.displayState)) },
        () => { if (alive) setState('unknown') },
      )
    }
    load()
    const timer = window.setInterval(load, pollMs)
    return () => { alive = false; controller.abort(); window.clearInterval(timer) }
  }, [key, tenant, nodeId, sessionId, pollMs])
  return <AgentStatusDot state={state ?? 'unknown'} className={className} title={state === null ? 'unknown…' : undefined} />
}

export function HostedAgentStatusDot(props: Parameters<typeof PolledAgentStatusDot>[0]) {
  return <PolledAgentStatusDot key={JSON.stringify([props.tenant, props.nodeId, props.sessionId])} {...props} />
}

export function MemberAgentStatusDot({
  tenant,
  member,
  targets,
  pollMs,
  className,
}: {
  tenant: string
  member: ChannelMember
  targets?: ExecutionTarget[]
  pollMs?: number
  className?: string
}) {
  if (member.kind !== 'agent') return null
  const nodeId = resolveAgentNodeId(member, targets)
  if (!nodeId || !member.sessionRef) return <AgentStatusDot state="unknown" className={className} />
  return <HostedAgentStatusDot tenant={tenant} nodeId={nodeId} sessionId={member.sessionRef} pollMs={pollMs} className={className} />
}
