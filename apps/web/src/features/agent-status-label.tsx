import { useEffect, useState } from 'react'
import {
  formatAgentStatusLabel,
  getHostedAgentStatus,
  getOwnerAgentStatus,
  toAgentDisplayState,
  type AgentDisplayState,
} from '@/data/agent-status'
import type { OwnerConnection } from '@/data/machine-read'

type StaticProps = { mode: 'static'; displayState: AgentDisplayState | string }
type OwnerProps = { mode: 'owner'; connection: OwnerConnection; sessionId: string; pollMs?: number }
type HostedProps = { mode: 'hosted'; tenant: string; nodeId: string; sessionId: string; pollMs?: number }
export type AgentStatusLabelProps = StaticProps | OwnerProps | HostedProps

function Label({ state, loading }: { state: AgentDisplayState; loading?: boolean }) {
  return (
    <p role="status" aria-live="polite" data-agent-status={state}>
      Agent status: {formatAgentStatusLabel(state)}{loading ? '…' : ''}
    </p>
  )
}

function OwnerAgentStatusLabel({ connection, sessionId, pollMs = 15_000 }: Omit<OwnerProps, 'mode'>) {
  const [state, setState] = useState<AgentDisplayState | null>(null)
  const key = JSON.stringify([connection.endpoint, connection.nodeId, connection.authorizationRevision, sessionId])
  useEffect(() => {
    const controller = new AbortController()
    let alive = true
    const load = () => {
      void getOwnerAgentStatus(connection, sessionId, controller.signal).then(
        snap => { if (alive) setState(snap.displayState) },
        () => { if (alive) setState('unknown') },
      )
    }
    load()
    const timer = window.setInterval(load, pollMs)
    return () => { alive = false; controller.abort(); window.clearInterval(timer) }
  // Bearer is intentional; revision key already fences credential rotation.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, connection.bearerToken, pollMs])
  if (state === null) return <Label state="unknown" loading />
  return <Label state={state} />
}

function HostedAgentStatusLabel({ tenant, nodeId, sessionId, pollMs = 15_000 }: Omit<HostedProps, 'mode'>) {
  const [state, setState] = useState<AgentDisplayState | null>(null)
  const key = JSON.stringify([tenant, nodeId, sessionId])
  useEffect(() => {
    const controller = new AbortController()
    let alive = true
    const load = () => {
      void getHostedAgentStatus(tenant, nodeId, sessionId, controller.signal).then(
        snap => { if (alive) setState(snap.displayState) },
        () => { if (alive) setState('unknown') },
      )
    }
    load()
    const timer = window.setInterval(load, pollMs)
    return () => { alive = false; controller.abort(); window.clearInterval(timer) }
  }, [key, tenant, nodeId, sessionId, pollMs])
  if (state === null) return <Label state="unknown" loading />
  return <Label state={state} />
}

export function AgentStatusLabel(props: AgentStatusLabelProps) {
  if (props.mode === 'static') return <Label state={toAgentDisplayState(props.displayState)} />
  if (props.mode === 'owner') return <OwnerAgentStatusLabel key={JSON.stringify([props.connection.endpoint, props.connection.principalId, props.connection.nodeId, props.connection.authorizationRevision, props.sessionId])} connection={props.connection} sessionId={props.sessionId} pollMs={props.pollMs} />
  return <HostedAgentStatusLabel key={JSON.stringify([props.tenant, props.nodeId, props.sessionId])} tenant={props.tenant} nodeId={props.nodeId} sessionId={props.sessionId} pollMs={props.pollMs} />
}
