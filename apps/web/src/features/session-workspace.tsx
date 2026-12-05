import { useEffect, useRef, useState } from 'react'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Empty, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import type { OwnerConnection } from '@/data/machine-read'
import { createOwnerSession, type SessionSelection } from '@/data/owner-session'
import { createServerSession, type ServerSessionScope } from '@/data/server-session'
import { AgentStatusLabel } from '@/features/agent-status-label'

type Props = ({ connection: OwnerConnection; server?: never } | { server: ServerSessionScope; connection?: never }) & { selection: SessionSelection; frameUrl: string }
type InteractionReceipt = { state: string }
function interactionMessage(key: string, records: InteractionReceipt[]) {
  const rejected = records.some(item => item.state === 'rejected')
  const other = records.filter(item => item.state !== 'rejected')
  const status = other.length ? `Node delivery: ${other.map(item => item.state).join(', ')}. Provider application may still be unconfirmed.` : ''
  return { key, refresh: rejected, text: rejected ? `A decision was rejected before delivery. Review the current card. ${status}` : status }
}

function stopMessage(value: unknown): string | null {
  if (Array.isArray(value)) {
    const messages = value.map(stopMessage).filter((text): text is string => Boolean(text))
    return messages.length ? messages.join(' ') : null
  }
  const receipt = value as { state?: string; terminalStatus?: string } | null
  if (!receipt || receipt.state === 'none') return null
  if (receipt.state === 'pending') return 'Stop requested; waiting for the current turn.'
  if (receipt.state === 'dispatched') return 'Stop sent; waiting for the final result.'
  if (receipt.state === 'unknown' || receipt.state === 'not_found') return 'Stop outcome is unknown. Check the node record.'
  if (receipt.state === 'terminal' && receipt.terminalStatus === 'cancelled') return 'The request was cancelled.'
  if (receipt.state === 'terminal' && receipt.terminalStatus === 'completed') return 'The request completed before it stopped.'
  if (receipt.state === 'terminal' && receipt.terminalStatus === 'failed') return 'The request failed.'
  return 'Stop outcome is unknown. Check the node record.'
}

/** frameUrl must be a trusted same-origin, isolated DSH entry, never the owner endpoint. */
export function SessionWorkspace({ connection, server, selection, frameUrl }: Props) {
  const makeClient = () => connection ? createOwnerSession(connection, selection) : createServerSession(server!, selection)
  const frame = useRef<HTMLIFrameElement>(null)
  const activePort = useRef<MessagePort | null>(null)
  const key = JSON.stringify([connection ? [connection.endpoint, connection.principalId, connection.nodeId, connection.authorizationRevision] : [server?.tenant, server?.principal, server?.authorizationRevision], selection.nodeId, selection.sessionId, frameUrl])
  const [streamStatus, setStreamStatus] = useState<{ key: string; state: 'connected' | 'disconnected' | 'recovery-failed' | 'history-unsupported' | 'submission-uncertain' | 'boot-failed' } | null>(null)
  const [terminal, setTerminal] = useState<{ key: string; available: boolean; opened?: boolean } | null>(null)
  const [interactionStatus, setInteractionStatus] = useState<{ key: string; text: string; refresh?: boolean } | null>(null)
  const [stopStatus, setStopStatus] = useState<{ key: string; text: string } | null>(null)
  const activeClient = useRef<ReturnType<typeof createOwnerSession> | null>(null)
  const [attempt, setAttempt] = useState(0)
  let valid = true
  try {
    const candidate = new URL(frameUrl, window.location.href)
    if (candidate.origin !== window.location.origin || !['http:', 'https:'].includes(candidate.protocol) || !candidate.pathname.endsWith('/dsh-session/index.html') || candidate.search || candidate.hash) throw new Error('Invalid workspace address')
    makeClient().close()
  } catch { valid = false }
  useEffect(() => {
    let client: ReturnType<typeof createOwnerSession>
    let url: URL
    try {
      url = new URL(frameUrl, window.location.href)
      if (url.origin !== window.location.origin || !['http:', 'https:'].includes(url.protocol) || !url.pathname.endsWith('/dsh-session/index.html') || url.search || url.hash) throw new Error('Invalid workspace address')
      client = makeClient()
      activeClient.current = client
    } catch { return }
    const element = frame.current
    if (!element) { client.close(); return }
    let port: MessagePort | undefined
    let alive = true
    let progressed = false
    void Promise.resolve().then(() => { if (alive && !progressed) { setStreamStatus(null); setTerminal(null); setInteractionStatus(null); setStopStatus(null) } })
    let timedOut = false
    let closeStreams = () => {}
    const timeout = window.setTimeout(() => {
      if (!alive) return
      progressed = true
      timedOut = true
      closeStreams()
      port?.close()
      activePort.current = null
      if (activeClient.current === client) activeClient.current = null
      client.close()
      setStreamStatus({ key, state: 'boot-failed' })
    }, 15000)
    const nonce = crypto.randomUUID()
    url.hash = new URLSearchParams({ nonce }).toString()
    const load = () => {
      if (!alive || timedOut) return
      port?.close()
      closeStreams()
      const channel = new MessageChannel()
      port = channel.port1
      const currentPort = channel.port1
      activePort.current = currentPort
      let ready = false
      let recoveryFailed = false
      const streams = new Map<number, () => void>()
      const updateTerminal = (value: unknown) => {
        const surface = value as { capabilities?: Array<{ section?: string; capability?: string }>; sections?: { terminal?: { sessions?: unknown[]; recentCommands?: unknown[] } } } | null
        const capability = surface?.capabilities?.find(item => item.section === 'terminal')?.capability
        const section = surface?.sections?.terminal
        setTerminal(previous => ({ key, opened: previous?.key === key && previous.opened, available: (capability === 'supported' || capability === 'derived') && Boolean(section?.sessions?.length || section?.recentCommands?.length) }))
      }
      closeStreams = () => { for (const close of streams.values()) close(); streams.clear() }
      const current = () => alive && !timedOut && !recoveryFailed && port === currentPort
      currentPort.onmessage = event => {
        if (!current()) return
        const data = event.data
        if (!ready) { ready = data?.type === 'ready' && data.nonce === nonce; return }
        if (data?.type === 'boot-error') { progressed = true; window.clearTimeout(timeout); timedOut = true; closeStreams(); currentPort.close(); activePort.current = null; if (activeClient.current === client) activeClient.current = null; client.close(); setStreamStatus({ key, state: 'boot-failed' }); return }
        if (data?.type === 'recovery-status' && data.sessionId === selection.sessionId && typeof data.ok === 'boolean') {
          progressed = true
          if (!data.ok) { window.clearTimeout(timeout); recoveryFailed = true; closeStreams(); currentPort.close(); activePort.current = null; setStreamStatus(previous => previous?.key === key && previous.state === 'history-unsupported' ? previous : { key, state: 'recovery-failed' }); return }
          void client.invoke('recoverInteractions', [selection.sessionId]).then(value => {
            const records = value as InteractionReceipt[]
            if (current() && records.length) setInteractionStatus(interactionMessage(key, records))
          }, () => { if (current()) setInteractionStatus({ key, text: 'Could not read node delivery status.' }) })
          void client.invoke('recoverInterrupts', [selection.sessionId]).then(value => {
            const text = stopMessage(value)
            if (current() && text) setStopStatus({ key, text })
          }, () => { if (current()) setStopStatus({ key, text: 'Could not read the stop status.' }) })
          void client.invoke('recoverSubmission', [selection.sessionId]).then(value => {
            const result = value as { state?: string }
            if (current()) { window.clearTimeout(timeout); setStreamStatus({ key, state: result.state === 'pending' ? 'submission-uncertain' : 'connected' }) }
          }, () => { if (current()) { window.clearTimeout(timeout); setStreamStatus({ key, state: 'submission-uncertain' }) } })
          return
        }
        if (data?.type === 'stream-close' && typeof data.id === 'number') { streams.get(data.id)?.(); streams.delete(data.id); return }
        if (data?.type === 'stream-open' && Number.isSafeInteger(data.id) && !streams.has(data.id) && (data.kind === 'surface' || data.kind === 'terminal' || data.kind === 'session-events') && data.sessionId === selection.sessionId) {
          const id = data.id as number
          const send = (type: string, value?: unknown) => currentPort.postMessage({ type, id, value })
          const close = client.openStream(data.kind, typeof data.streamId === 'string' ? data.streamId : null, typeof data.revision === 'number' ? data.revision : null, {
            onFrame: value => {
              if (!current()) return
              const item = value as { eventType?: string; surface?: unknown }
              if (data.kind === 'surface' && item?.eventType === 'session.surface.snapshot') updateTerminal(item.surface)
              if (data.kind === 'terminal' && item?.eventType === 'terminal.attached') setTerminal(previous => ({ key, available: true, opened: previous?.key === key && previous.opened }))
              send('stream-frame', value)
            },
            onError: () => { if (!current()) return; if (data.kind === 'session-events') setStreamStatus({ key, state: 'disconnected' }); send('stream-error') },
            onClose: () => { if (!current()) return; if (data.kind === 'session-events') setStreamStatus({ key, state: 'disconnected' }); streams.delete(id); send('stream-end') },
          })
          streams.set(id, close)
          return
        }
        if (!data || data.type !== 'call' || typeof data.id !== 'number' || typeof data.method !== 'string' || !Array.isArray(data.args)) return
        void client.invoke(data.method, data.args).then(value => {
          if (!current()) return
          if (data.method === 'surface') updateTerminal(value)
          if (data.method === 'stopSession') { const text = stopMessage(value); if (text) setStopStatus({ key, text }) }
          currentPort.postMessage({ type: 'result', id: data.id, value })
        }, error => {
          if (!current()) return
          if (data.method === 'history' && error?.code === 'historyUnsupported') { progressed = true; window.clearTimeout(timeout); setStreamStatus({ key, state: 'history-unsupported' }) }
          if (data.method === 'sendMessage' && error?.code === 'outcomeUnknown') setStreamStatus({ key, state: 'submission-uncertain' })
          if (data.method === 'stopSession') setStopStatus({ key, text: error?.code === 'unsupportedOperation' ? 'This provider cannot safely stop the current request.' : 'Stop outcome is unknown. Check the node record.' })
          if (data.method === 'resolveApproval' || data.method === 'resolveQuestion') setInteractionStatus({ key, text: 'Decision delivery is unconfirmed. Check the node record before taking further action.' })
          currentPort.postMessage({ type: 'result', id: data.id, error: { message: error instanceof Error ? error.message : 'Owner request failed', code: typeof error?.code === 'string' ? error.code : 'owner/error' } })
        })
      }
      element.contentWindow?.postMessage({ type: 'pharos-session-init', sessionId: selection.sessionId, nonce }, url.origin, [channel.port2])
    }
    element.addEventListener('load', load)
    element.src = url.href
    return () => { alive = false; window.clearTimeout(timeout); element.removeEventListener('load', load); closeStreams(); port?.close(); activePort.current = null; activeClient.current = null; client.close(); element.removeAttribute('src') }
  // Scope changes replace the iframe and all pending owner work.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, connection?.bearerToken, attempt])
  const checkInteractions = () => {
    const client = activeClient.current
    if (!client) return
    void client.invoke('recoverInteractions', [selection.sessionId]).then(value => {
      if (activeClient.current !== client) return
      const records = value as InteractionReceipt[]
      setInteractionStatus(records.length ? interactionMessage(key, records) : { key, text: 'No matching owner receipt found.' })
    }, () => { if (activeClient.current === client) setInteractionStatus({ key, text: 'Could not read node delivery status.' }) })
  }
  const checkStop = () => {
    const client = activeClient.current
    if (!client) return
    void client.invoke('recoverInterrupts', [selection.sessionId]).then(value => {
      if (activeClient.current !== client) return
      setStopStatus({ key, text: stopMessage(value) ?? 'No matching stop request found.' })
    }, () => { if (activeClient.current === client) setStopStatus({ key, text: 'Could not read the stop status.' }) })
  }
  if (!valid) return <Alert variant="destructive"><AlertDescription>Cannot open this session</AlertDescription></Alert>
  const status = streamStatus?.key === key ? streamStatus.state : 'connecting'
  const unavailable = status === 'boot-failed' || status === 'recovery-failed' || status === 'history-unsupported'
  const retry = () => { setStreamStatus(null); setTerminal(null); setInteractionStatus(null); setAttempt(value => value + 1) }
  return (
    <div className="flex size-full flex-col">
      {connection ? (
        <AgentStatusLabel
          mode="owner"
          connection={connection}
          sessionId={selection.sessionId}
        />
      ) : (
        <AgentStatusLabel
          mode="hosted"
          tenant={server!.tenant}
          nodeId={selection.nodeId}
          sessionId={selection.sessionId}
        />
      )}
      {unavailable && (
        <Empty>
          <EmptyHeader>
            <EmptyTitle>
              {status === 'history-unsupported'
                ? 'History unavailable for this agent.'
                : status === 'recovery-failed'
                  ? 'Unable to recover session history.'
                  : 'Unable to open this session.'}
            </EmptyTitle>
          </EmptyHeader>
          <Button variant="outline" onClick={retry}>
            Retry
          </Button>
        </Empty>
      )}
      {status !== 'connected' && !unavailable && (
        <Alert>
          <AlertDescription>
            {status === 'connecting'
              ? 'Connecting to live updates…'
              : status === 'submission-uncertain'
                ? 'A previous submission is still uncertain.'
                : 'Live updates disconnected.'}{' '}
            {(status === 'submission-uncertain' ||
              status === 'disconnected') && (
              <Button variant="outline" onClick={retry}>
                {status === 'submission-uncertain'
                  ? 'Check status'
                  : status === 'disconnected'
                    ? 'Resync'
                    : 'Retry'}
              </Button>
            )}
          </AlertDescription>
        </Alert>
      )}
      {stopStatus?.key === key && (
        <Alert>
          <AlertDescription>
            {stopStatus.text}{' '}
            <Button variant="outline" onClick={checkStop}>
              Check stop status
            </Button>
          </AlertDescription>
        </Alert>
      )}
      {interactionStatus?.key === key && (
        <Alert>
          <AlertDescription>
            {interactionStatus.text}{' '}
            {interactionStatus.refresh ? (
              <Button
                variant="outline"
                onClick={() => {
                  setInteractionStatus(null)
                  frame.current?.contentWindow?.location.reload()
                }}
              >
                Review current card
              </Button>
            ) : (
              <Button variant="outline" onClick={checkInteractions}>
                Check decision status
              </Button>
            )}
          </AlertDescription>
        </Alert>
      )}
      {terminal?.key === key && terminal.available && (
        <Button
          variant="outline"
          onClick={() => {
            activePort.current?.postMessage({
              type: 'open-terminal',
              sessionId: selection.sessionId,
            })
            setTerminal((previous) =>
              previous?.key === key ? { ...previous, opened: true } : previous,
            )
          }}
        >
          {terminal.opened
            ? 'Reconnect read-only terminal output'
            : 'Terminal output (read-only)'}
        </Button>
      )}
      <iframe
        key={`${key}:${attempt}`}
        ref={frame}
        title="Session"
        hidden={unavailable}
        sandbox="allow-scripts allow-same-origin"
        className={unavailable ? 'hidden' : 'min-h-0 w-full flex-1 border-0'}
      />
    </div>
  )
}
