import { useEffect, useState } from 'react'
import { getHostedAgentStatus } from '@/data/agent-status'
import { ContextMeter } from '@/features/context-meter'

/** Compact hosted context ring for session lists. Display-only. */
export function SessionContextRing({
  tenant,
  nodeId,
  sessionId,
  pollMs = 30_000,
}: {
  tenant: string
  nodeId: string
  sessionId: string
  pollMs?: number
}) {
  const [percent, setPercent] = useState<number | null>(null)
  useEffect(() => {
    const controller = new AbortController()
    let alive = true
    const load = () => {
      void getHostedAgentStatus(tenant, nodeId, sessionId, controller.signal).then(
        snap => { if (alive) setPercent(snap.contextPercent) },
        () => { if (alive) setPercent(null) },
      )
    }
    load()
    const timer = window.setInterval(load, pollMs)
    return () => { alive = false; controller.abort(); window.clearInterval(timer) }
  }, [tenant, nodeId, sessionId, pollMs])
  return <ContextMeter size="sm" percent={percent} />
}
