import { useEffect, useMemo, useState } from 'react'
import { FileIcon } from 'lucide-react'
import { Alert, AlertTitle } from '@/components/ui/alert'
import {
  Attachment,
  AttachmentContent,
  AttachmentDescription,
  AttachmentMedia,
  AttachmentTitle,
} from '@/components/ui/attachment'
import { Button } from '@/components/ui/button'
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from '@/components/ui/empty'
import { Skeleton } from '@/components/ui/skeleton'
import { Bubble, BubbleContent } from '@/components/ui/bubble'
import { Message, MessageContent } from '@/components/ui/message'
import { MessageScroller, MessageScrollerContent, MessageScrollerItem, MessageScrollerProvider, MessageScrollerViewport } from '@/components/ui/message-scroller'
import { createSuperAgentClient, DeskError, type DirectMessage, type SuperAgent } from '@/data/superagent-desk'
import { hostedTaskCategory, type HostedTask } from '@/data/hosted-collaboration'

/** Channel-scoped Super Agent conversation; placeholder when unbound or API errors. */
function ScopedSuperAgentPanel({
  tenant,
  channelId,
  channelName,
  onUnauthorized,
}: {
  tenant: string
  channelId: string
  channelName?: string
  onUnauthorized?: () => void
}) {
  const api = useMemo(() => createSuperAgentClient(), [])
  const [agent, setAgent] = useState<SuperAgent | null | undefined>(undefined)
  const [messages, setMessages] = useState<DirectMessage[] | null>(null)
  const [error, setError] = useState('')
  useEffect(() => {
    const controller = new AbortController()
    void api.list(tenant, controller.signal).then(
      agents => {
        if (controller.signal.aborted) return
        const match = agents.find(item => item.channelId === channelId) ?? null
        setAgent(match)
        if (!match) return
        void api.messages(tenant, channelId, null, controller.signal).then(
          page => { if (!controller.signal.aborted) setMessages(page.messages) },
          (failure: unknown) => {
            if (controller.signal.aborted) return
            setError('Super Agent messages unavailable')
            if (failure instanceof DeskError && failure.status === 401) onUnauthorized?.()
          },
        )
      },
      (failure: unknown) => {
        if (controller.signal.aborted) return
        setAgent(null)
        setError('Super Agent unavailable for this channel')
        if (failure instanceof DeskError && failure.status === 401) onUnauthorized?.()
      },
    )
    return () => controller.abort()
  }, [api, tenant, channelId, onUnauthorized])
  if (agent === undefined) return <Skeleton className="h-24 w-full" />
  if (error && !agent) return <Empty><EmptyHeader><EmptyTitle>Super Agent</EmptyTitle><EmptyDescription>{error}</EmptyDescription></EmptyHeader></Empty>
  if (!agent) return <Empty><EmptyHeader><EmptyTitle>No Super Agent</EmptyTitle><EmptyDescription>This channel has no Super Agent bound yet.</EmptyDescription></EmptyHeader></Empty>
  return (
    <section aria-label="Super Agent conversation" className="flex min-h-0 flex-col gap-2 text-sm">
      <p className="text-muted-foreground text-xs">{channelName ?? channelId} · {agent.availability}</p>
      {agent.availability !== 'ready' && <Alert><AlertTitle>{agent.availability === 'unknown' ? 'Status unknown' : 'Super Agent unavailable'}</AlertTitle></Alert>}
      {error && <Alert><AlertTitle>{error}</AlertTitle></Alert>}
      {messages === null && !error && <Skeleton className="h-20 w-full" />}
      {messages?.length === 0 && <Empty><EmptyHeader><EmptyTitle>No messages</EmptyTitle></EmptyHeader></Empty>}
      {messages && messages.length > 0 && (
        <MessageScrollerProvider>
          <MessageScroller className="min-h-40">
            <MessageScrollerViewport>
              <MessageScrollerContent>
                {messages.map(message => (
                  <MessageScrollerItem key={message.id} messageId={message.id}>
                    <Message align={message.role === 'user' ? 'end' : 'start'}>
                      <MessageContent>
                        <Bubble variant={message.role === 'user' ? 'default' : 'secondary'}>
                          <BubbleContent className="whitespace-pre-wrap">{message.body}</BubbleContent>
                        </Bubble>
                      </MessageContent>
                    </Message>
                  </MessageScrollerItem>
                ))}
              </MessageScrollerContent>
            </MessageScrollerViewport>
          </MessageScroller>
        </MessageScrollerProvider>
      )}
    </section>
  )
}

export function ChannelFilesPanel() {
  return (
    <section aria-label="Channel files" className="flex flex-col gap-2 text-sm">
      <Empty className="border-0 p-2">
        <EmptyHeader>
          <EmptyTitle className="text-sm">Files</EmptyTitle>
          <EmptyDescription className="text-xs">Channel file APIs are not available yet. Placeholder attachments below.</EmptyDescription>
        </EmptyHeader>
      </Empty>
      <Attachment state="idle" orientation="horizontal">
        <AttachmentMedia variant="icon"><FileIcon /></AttachmentMedia>
        <AttachmentContent>
          <AttachmentTitle>No files yet</AttachmentTitle>
          <AttachmentDescription>Upload support coming later</AttachmentDescription>
        </AttachmentContent>
      </Attachment>
    </section>
  )
}

export function ChannelKanbanPanel({
  tasks,
  loading,
  error,
  onOpenThread,
}: {
  tasks: HostedTask[] | undefined
  loading: boolean
  error: boolean
  onOpenThread: (threadId: string) => void
}) {
  const awaiting = tasks?.filter(item => hostedTaskCategory(item.state) === 'review') ?? []
  const active = tasks?.filter(item => ['active', 'unknown'].includes(hostedTaskCategory(item.state))) ?? []
  return (
    <section aria-label="Tasks" className="flex flex-col gap-2 text-sm">
      {loading && <p role="status" className="text-xs">Loading tasks…</p>}
      {error && <Alert variant="destructive"><AlertTitle>Tasks unavailable</AlertTitle></Alert>}
      <div className="flex flex-col gap-1">
        <h3 className="text-xs font-medium text-muted-foreground">Pending approvals</h3>
        {!error && !loading && awaiting.length === 0 && <p className="text-muted-foreground text-xs">No tasks awaiting review.</p>}
        {awaiting.map(item => (
          <Button key={item.threadId} size="sm" variant="outline" className="h-8 justify-start text-xs" onClick={() => onOpenThread(item.threadId)}>
            {item.objective} · {item.state}{item.attempts?.length ? ` · ${item.attempts[item.attempts.length - 1].nodeId} · ${item.attempts[item.attempts.length - 1].sessionRef}` : ''}
          </Button>
        ))}
      </div>
      <div className="flex flex-col gap-1">
        <h3 className="text-xs font-medium text-muted-foreground">Agent tasks</h3>
        {!error && !loading && active.length === 0 && <p className="text-muted-foreground text-xs">No in-flight agent tasks.</p>}
        {active.map(item => (
          <Button key={item.threadId} size="sm" variant="ghost" className="h-8 justify-start text-xs" onClick={() => onOpenThread(item.threadId)}>
            {item.objective} · {item.state}{item.attempts?.length ? ` · ${item.attempts[item.attempts.length - 1].nodeId} · ${item.attempts[item.attempts.length - 1].sessionRef}` : ''}
          </Button>
        ))}
      </div>
    </section>
  )
}

export function ChannelSuperAgentPanel(props: Parameters<typeof ScopedSuperAgentPanel>[0]) {
  return <ScopedSuperAgentPanel key={JSON.stringify([props.tenant, props.channelId])} {...props} />
}
