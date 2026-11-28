// @vitest-environment jsdom
import { render, screen } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'
import {
  ChannelChatEntry,
  ChannelMessageBody,
  groupChannelMessages,
  replyCounts,
  sameAuthor,
} from '@/features/channel-chat'
import type { ChannelMessage, ChatActor } from '@/data/hosted-collaboration'

const user = (id: string): ChatActor => ({ kind: 'user', actorId: id, ownerPrincipalId: id, sessionRef: null })
const agent = (id: string, sessionRef: string | null = null): ChatActor => ({
  kind: 'agent',
  actorId: id,
  ownerPrincipalId: 'owner',
  sessionRef,
})

function msg(partial: Partial<ChannelMessage> & Pick<ChannelMessage, 'id' | 'author' | 'body'>): ChannelMessage {
  return { channelId: 'c', replyToMessageId: null, ...partial }
}

describe('groupChannelMessages', () => {
  it('marks only the first consecutive same-author message with a header', () => {
    const rows = groupChannelMessages([
      msg({ id: '1', author: user('alice'), body: 'one' }),
      msg({ id: '2', author: user('alice'), body: 'two' }),
      msg({ id: '3', author: agent('bot'), body: 'three' }),
      msg({ id: '4', author: user('alice'), body: 'four' }),
    ])
    expect(rows.map(row => row.showHeader)).toEqual([true, false, true, true])
  })

  it('treats different actor kinds as separate authors', () => {
    expect(sameAuthor(user('x'), agent('x'))).toBe(false)
    const rows = groupChannelMessages([
      msg({ id: '1', author: user('x'), body: 'a' }),
      msg({ id: '2', author: agent('x'), body: 'b' }),
    ])
    expect(rows.map(row => row.showHeader)).toEqual([true, true])
  })

  it('counts replies under the root message id', () => {
    const messages = [
      msg({ id: 'root', author: user('alice'), body: 'root' }),
      msg({ id: 'r1', author: user('bob'), body: 'reply', replyToMessageId: 'root' }),
      msg({ id: 'r2', author: agent('bot'), body: 'again', replyToMessageId: 'root' }),
      msg({ id: 'other', author: user('alice'), body: 'solo' }),
    ]
    expect(Object.fromEntries(replyCounts(messages))).toEqual({ root: 2 })
    expect(groupChannelMessages(messages).find(row => row.message.id === 'root')?.replyCount).toBe(2)
    expect(groupChannelMessages(messages).find(row => row.message.id === 'other')?.replyCount).toBe(0)
  })
})

describe('ChannelChatEntry', () => {
  it('hides the author header for grouped follow-ups and shows reply counts', () => {
    const onOpenReplies = vi.fn()
    const { rerender } = render(
      <ChannelChatEntry
        message={msg({ id: 'root', author: user('alice'), body: 'hello @bob' })}
        showHeader
        replyCount={2}
        onOpenReplies={onOpenReplies}
      />,
    )
    expect(screen.getByText('User · alice')).toBeTruthy()
    expect(screen.getByText('@bob')).toBeTruthy()
    expect(screen.getByRole('button', { name: '2 replies' })).toBeTruthy()
    screen.getByRole('button', { name: '2 replies' }).click()
    expect(onOpenReplies).toHaveBeenCalledWith('root')

    rerender(
      <ChannelChatEntry
        message={msg({ id: 'follow', author: user('alice'), body: 'again' })}
        showHeader={false}
        replyCount={0}
      />,
    )
    expect(screen.queryByText('User · alice')).toBeNull()
    expect(screen.queryByRole('button', { name: /replies?/ })).toBeNull()
  })
})

describe('ChannelMessageBody', () => {
  it('renders fenced code with CodeBlock', () => {
    render(<ChannelMessageBody body={'before\n```ts\nconst n = 1\n```\nafter'} />)
    expect(screen.getByText('const n = 1')).toBeTruthy()
    expect(screen.getByText('before')).toBeTruthy()
    expect(screen.getByText('after')).toBeTruthy()
  })
})
