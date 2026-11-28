import { useEffect, useState } from 'react'
import { Button } from '@/components/ui/button'
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { MemberAgentStatusDot, resolveAgentNodeId } from '@/features/agent-status-dot'
import { ContextMeter } from '@/features/context-meter'
import { getHostedAgentStatus } from '@/data/agent-status'
import type { ChannelMember, ExecutionTarget, HostedTask } from '@/data/hosted-collaboration'

export type MemberFocus = ChannelMember

function Placeholder({ label, detail }: { label: string; detail: string }) {
  return (
    <div className="flex flex-col gap-0.5 rounded-md border border-dashed p-3 text-sm">
      <span className="font-medium">{label}</span>
      <span className="text-muted-foreground">{detail}</span>
    </div>
  )
}

export function ChannelMemberDetail({
  tenant,
  member,
  targets,
  tasks,
  onBack,
  onOpenSession,
}: {
  tenant: string
  member: ChannelMember
  targets?: ExecutionTarget[]
  tasks?: HostedTask[]
  onBack: () => void
  onOpenSession?: (nodeId: string, sessionRef: string) => void
}) {
  if (member.kind === 'user') {
    return (
      <section aria-label="Member details" className="flex flex-col gap-4">
        <Button variant="outline" className="self-start" onClick={onBack}>Back</Button>
        <div className="flex flex-col gap-1">
          <h2 className="text-lg font-semibold">User · {member.actorId}</h2>
          <p className="text-muted-foreground text-sm">Role · {member.role}</p>
          {member.actorId !== member.ownerPrincipalId && (
            <p className="text-muted-foreground text-sm">Owner · {member.ownerPrincipalId}</p>
          )}
        </div>
      </section>
    )
  }

  const nodeId = resolveAgentNodeId(member, targets)
  const target = member.sessionRef ? targets?.find(item => item.sessionRef === member.sessionRef) : undefined
  const relatedTask = tasks?.find(item => item.state === 'working' || item.state === 'ready' || item.state === 'awaiting_review')
  const [contextPercent, setContextPercent] = useState<number | null>(null)
  const [contextUsed, setContextUsed] = useState<number | null>(null)
  const [contextWindow, setContextWindow] = useState<number | null>(null)
  useEffect(() => {
    if (!nodeId || !member.sessionRef) {
      setContextPercent(null)
      setContextUsed(null)
      setContextWindow(null)
      return
    }
    const controller = new AbortController()
    let alive = true
    const load = () => {
      void getHostedAgentStatus(tenant, nodeId, member.sessionRef!, controller.signal).then(
        snap => {
          if (!alive) return
          setContextPercent(snap.contextPercent)
          setContextUsed(snap.contextUsedTokens)
          setContextWindow(snap.contextWindowTokens)
        },
        () => {
          if (!alive) return
          setContextPercent(null)
          setContextUsed(null)
          setContextWindow(null)
        },
      )
    }
    load()
    const timer = window.setInterval(load, 15_000)
    return () => { alive = false; controller.abort(); window.clearInterval(timer) }
  }, [tenant, nodeId, member.sessionRef])

  return (
    <section aria-label="Session details" className="flex flex-col gap-4">
      <Button variant="outline" className="self-start" onClick={onBack}>Back</Button>
      <div className="flex items-center gap-2">
        <MemberAgentStatusDot tenant={tenant} member={member} targets={targets} />
        <div className="min-w-0">
          <h2 className="text-lg font-semibold">Agent · {member.actorId}</h2>
          <p className="text-muted-foreground text-sm">Role · {member.role}</p>
        </div>
      </div>
      <div className="flex flex-col gap-2">
        <h3 className="text-sm font-medium">Session</h3>
        <p className="text-sm">Session ref · {member.sessionRef ?? 'unbound'}</p>
        <p className="text-sm">Node · {nodeId ?? 'unknown'}</p>
        {target && <p className="text-sm">Grant · {target.grantId} · rev {target.revision}</p>}
      </div>
      <Placeholder label="Vendor · model" detail="Not available from channel membership yet." />
      <ContextMeter percent={contextPercent} usedTokens={contextUsed} windowTokens={contextWindow} />
      <div className="flex flex-col gap-1">
        <h3 className="text-sm font-medium">Current task</h3>
        {relatedTask ? (
          <p className="text-sm">{relatedTask.objective} · {relatedTask.state}</p>
        ) : (
          <p className="text-muted-foreground text-sm">No in-channel task linked to this session.</p>
        )}
      </div>
      <Placeholder label="Recent tool calls" detail="Activity history is not available on the channel membership API yet." />
      {nodeId && member.sessionRef ? (
        <Button
          variant="outline"
          className="self-start"
          onClick={() => onOpenSession?.(nodeId, member.sessionRef!)}
        >
          Open session transcript
        </Button>
      ) : (
        <Empty>
          <EmptyHeader>
            <EmptyTitle>Session link unavailable</EmptyTitle>
            <EmptyDescription>Bind a sessionRef and execution target to open the full transcript.</EmptyDescription>
          </EmptyHeader>
        </Empty>
      )}
    </section>
  )
}
