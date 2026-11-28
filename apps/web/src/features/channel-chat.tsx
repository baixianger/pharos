import type { ReactNode } from 'react'
import { MoreHorizontalIcon } from 'lucide-react'
import { Avatar, AvatarFallback } from '@/components/ui/avatar'
import { Button } from '@/components/ui/button'
import { CodeBlock, CodeBlockContent, CodeBlockCopyButton } from '@/components/ui/code-block'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import {
  Message,
  MessageAvatar,
  MessageContent,
  MessageHeader,
} from '@/components/ui/message'
import type { ChannelMessage, ChatActor } from '@/data/hosted-collaboration'

export type ChannelChatRow = {
  message: ChannelMessage
  showHeader: boolean
  replyCount: number
}

export function sameAuthor(a: ChatActor, b: ChatActor): boolean {
  return a.kind === b.kind && a.actorId === b.actorId && a.ownerPrincipalId === b.ownerPrincipalId
}

export function replyCounts(messages: ChannelMessage[]): Map<string, number> {
  const counts = new Map<string, number>()
  for (const message of messages) {
    if (!message.replyToMessageId) continue
    counts.set(message.replyToMessageId, (counts.get(message.replyToMessageId) ?? 0) + 1)
  }
  return counts
}

export function groupChannelMessages(messages: ChannelMessage[]): ChannelChatRow[] {
  const counts = replyCounts(messages)
  return messages.map((message, index) => {
    const previous = index > 0 ? messages[index - 1] : undefined
    return {
      message,
      showHeader: !previous || !sameAuthor(previous.author, message.author),
      replyCount: counts.get(message.id) ?? 0,
    }
  })
}

function authorLabel(author: ChatActor): string {
  const shortId = author.actorId.length > 12 ? `${author.actorId.slice(0, 8)}…` : author.actorId
  return `${author.kind === 'agent' ? 'Agent' : 'User'} · ${shortId}`
}

function authorInitials(author: ChatActor): string {
  const source = author.actorId.trim()
  if (!source) return '?'
  return source.slice(0, 2).toUpperCase()
}

function renderMentions(text: string): ReactNode[] {
  const parts = text.split(/(@[A-Za-z0-9._-]+)/g)
  return parts.map((part, index) =>
    part.startsWith('@') && part.length > 1
      ? <span key={index} className="rounded-sm bg-primary/10 px-0.5 font-medium text-primary">{part}</span>
      : part
  )
}

export function ChannelMessageBody({ body }: { body: string }) {
  const segments = body.split(/(```[\s\S]*?```)/g)
  return (
    <div className="flex flex-col gap-1 text-sm leading-snug">
      {segments.map((segment, index) => {
        if (segment.startsWith('```') && segment.endsWith('```')) {
          const inner = segment.slice(3, -3)
          const newline = inner.indexOf('\n')
          const language = newline === -1 ? '' : inner.slice(0, newline).trim()
          const value = newline === -1 ? inner : (language && !language.includes(' ') ? inner.slice(newline + 1) : inner)
          return (
            <CodeBlock key={index} className="my-1">
              <CodeBlockCopyButton value={value} />
              <CodeBlockContent>{value}</CodeBlockContent>
            </CodeBlock>
          )
        }
        return (
          <p key={index} className="whitespace-pre-wrap wrap-break-word">
            {renderMentions(segment)}
          </p>
        )
      })}
    </div>
  )
}

export function ChannelChatEntry({
  message,
  showHeader,
  replyCount,
  onOpenReplies,
  onAuthorClick,
}: {
  message: ChannelMessage
  showHeader: boolean
  replyCount: number
  onOpenReplies?: (rootMessageId: string) => void
  onAuthorClick?: (author: ChatActor) => void
}) {
  const label = authorLabel(message.author)
  return (
    <Message data-grouped={!showHeader || undefined} className={!showHeader ? 'pt-0.5' : undefined}>
      <MessageAvatar className={!showHeader ? 'invisible' : undefined}>
        {showHeader ? (
          <button
            type="button"
            className="rounded-full outline-none focus-visible:ring-2 focus-visible:ring-ring"
            aria-label={`Open ${label}`}
            onClick={() => onAuthorClick?.(message.author)}
          >
            <Avatar size="sm">
              <AvatarFallback>{authorInitials(message.author)}</AvatarFallback>
            </Avatar>
          </button>
        ) : (
          <span className="size-6" aria-hidden />
        )}
      </MessageAvatar>
      <MessageContent className="relative min-w-0 gap-1">
        {showHeader && (
          <MessageHeader className="gap-1 px-0 text-xs">
            <button
              type="button"
              className="font-medium text-foreground hover:underline"
              onClick={() => onAuthorClick?.(message.author)}
            >
              {label}
            </button>
          </MessageHeader>
        )}
        <div className="group/row relative rounded-md px-0 py-0.5 hover:bg-muted/40">
          <ChannelMessageBody body={message.body} />
          <div className="absolute end-0 top-0 opacity-0 transition-opacity group-hover/row:opacity-100 group-focus-within/row:opacity-100 pointer-coarse:opacity-100">
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button type="button" size="icon-xs" variant="outline" aria-label="Message actions">
                  <MoreHorizontalIcon />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end">
                <DropdownMenuItem
                  onSelect={() => {
                    void navigator.clipboard?.writeText(message.body)
                  }}
                >
                  Copy message
                </DropdownMenuItem>
                {replyCount > 0 && (
                  <DropdownMenuItem onSelect={() => onOpenReplies?.(message.id)}>
                    View replies
                  </DropdownMenuItem>
                )}
              </DropdownMenuContent>
            </DropdownMenu>
          </div>
        </div>
        {replyCount > 0 && (
          <Button
            type="button"
            variant="link"
            size="xs"
            className="h-auto justify-start px-0"
            onClick={() => onOpenReplies?.(message.id)}
          >
            {replyCount === 1 ? '1 reply' : `${replyCount} replies`}
          </Button>
        )}
      </MessageContent>
    </Message>
  )
}
