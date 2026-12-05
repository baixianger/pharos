// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { SessionWorkspace } from './session-workspace'

const clients: Array<{ close: ReturnType<typeof vi.fn>; invoke: ReturnType<typeof vi.fn>; openStream: ReturnType<typeof vi.fn> }> = []
vi.mock('@/data/owner-session', () => ({ createOwnerSession: () => { const client = { close: vi.fn(), invoke: vi.fn().mockResolvedValue([]), openStream: vi.fn() }; clients.push(client); return client } }))
const connection = { source: 'node-owner' as const, endpoint: 'https://owner.example', principalId: 'p', nodeId: 'm', authorizationRevision: '1', bearerToken: 'private' }
const selection = { nodeId: 'm', sessionId: 's' }
class Port { close = vi.fn(); postMessage = vi.fn(); onmessage: ((event: MessageEvent) => void) | null = null }
const channels: Array<{ port1: Port; port2: Port }> = []
class Channel { port1 = new Port(); port2 = new Port(); constructor() { channels.push(this) } }
afterEach(() => { cleanup(); vi.unstubAllGlobals(); clients.length = 0; channels.length = 0 })
describe('SessionWorkspace isolation', () => {
  it('offers only retained terminal output after the owner reports that capability', async () => {
    vi.stubGlobal('MessageChannel', Channel)
    render(<SessionWorkspace connection={connection} selection={selection} frameUrl="/dsh-session/index.html" />)
    const frame = screen.getByTitle('Session') as HTMLIFrameElement
    const post = vi.spyOn(frame.contentWindow!, 'postMessage')
    const live = clients.at(-1)!
    live.invoke.mockResolvedValue({ capabilities: [{ section: 'terminal', capability: 'supported' }], sections: { terminal: { sessions: [{ id: 't' }] } } })
    fireEvent.load(frame)
    const init = post.mock.calls[0][0] as { nonce: string }
    channels[0].port1.onmessage?.({ data: { type: 'ready', nonce: init.nonce } } as MessageEvent)
    channels[0].port1.onmessage?.({ data: { type: 'call', id: 1, method: 'surface', args: ['s'] } } as MessageEvent)
    await waitFor(() => expect(screen.getByRole('button', { name: 'Terminal output (read-only)' })).toBeTruthy())
    fireEvent.click(screen.getByRole('button', { name: 'Terminal output (read-only)' }))
    expect(channels[0].port1.postMessage).toHaveBeenCalledWith({ type: 'open-terminal', sessionId: 's' })
    expect(screen.getByRole('button', { name: 'Reconnect read-only terminal output' })).toBeTruthy()
  })
  it('shows a stop outcome and checks it without issuing another stop', async () => {
    vi.stubGlobal('MessageChannel', Channel)
    render(<SessionWorkspace connection={connection} selection={selection} frameUrl="/dsh-session/index.html" />)
    const frame=screen.getByTitle('Session') as HTMLIFrameElement
    const post=vi.spyOn(frame.contentWindow!, 'postMessage'); const live=clients.at(-1)!
    live.invoke.mockImplementation(async (method: string) => method === 'stopSession' ? {state:'unknown'} : method === 'recoverInterrupts' ? [{state:'unknown'}] : [])
    fireEvent.load(frame);const init=post.mock.calls[0][0] as {nonce:string}
    channels[0].port1.onmessage?.({data:{type:'ready',nonce:init.nonce}} as MessageEvent)
    channels[0].port1.onmessage?.({data:{type:'call',id:8,method:'stopSession',args:['s']}} as MessageEvent)
    await waitFor(() => expect(screen.getByText('Stop outcome is unknown. Check the node record.')).toBeTruthy())
    fireEvent.click(screen.getByRole('button',{name:'Check stop status'}))
    await waitFor(() => expect(live.invoke).toHaveBeenCalledWith('recoverInterrupts',['s']))
    expect(live.invoke.mock.calls.filter(([method]) => method === 'stopSession')).toHaveLength(1)
  })
  it('closes the old port and owner connection and replaces the frame when account scope changes', () => {
    vi.stubGlobal('MessageChannel', Channel)
    const view = render(<SessionWorkspace connection={connection} selection={selection} frameUrl="/dsh-session/index.html" />)
    const first = screen.getByTitle('Session') as HTMLIFrameElement
    const live = clients.at(-1)!
    const post = vi.spyOn(first.contentWindow!, 'postMessage')
    fireEvent.load(first)
    expect(post).toHaveBeenCalledOnce()
    expect(channels).toHaveLength(1)
    const init = post.mock.calls[0][0] as { nonce: string; sessionId: string }
    expect(init.sessionId).toBe('s')
    expect(first.src).toContain(`nonce=${init.nonce}`)
    channels[0].port1.onmessage?.({ data: { type: 'call', id: 1, method: 'history', args: ['s'] } } as MessageEvent)
    expect(live.invoke).not.toHaveBeenCalled()
    channels[0].port1.onmessage?.({ data: { type: 'ready', nonce: init.nonce } } as MessageEvent)
    channels[0].port1.onmessage?.({ data: { type: 'call', id: 1, method: 'history', args: ['s'] } } as MessageEvent)
    expect(live.invoke).toHaveBeenCalledOnce()
    view.rerender(<SessionWorkspace connection={{ ...connection, authorizationRevision: '2' }} selection={selection} frameUrl="/dsh-session/index.html" />)
    expect(screen.getByTitle('Session')).not.toBe(first)
    expect(channels[0].port1.close).toHaveBeenCalledOnce()
    expect(live.close).toHaveBeenCalledOnce()
  })
})

describe('SessionWorkspace boot timeout', () => {
  it('shows an actionable error when the frame never loads', () => {
    vi.useFakeTimers()
    try {
      render(<SessionWorkspace connection={connection} selection={selection} frameUrl="/dsh-session/index.html" />)
      expect(screen.getByText('Connecting to live updates…')).toBeTruthy()
      act(() => { vi.advanceTimersByTime(15000) })
      expect(screen.getByText('Unable to open this session.')).toBeTruthy()
      expect(screen.getByRole('button', { name: 'Retry' })).toBeTruthy()
    } finally { vi.useRealTimers() }
  })
  it('shows an actionable error when the loaded frame never becomes ready', () => {
    vi.useFakeTimers()
    vi.stubGlobal('MessageChannel', Channel)
    try {
      render(<SessionWorkspace connection={connection} selection={selection} frameUrl="/dsh-session/index.html" />)
      fireEvent.load(screen.getByTitle('Session'))
      act(() => { vi.advanceTimersByTime(15000) })
      expect(screen.getByText('Unable to open this session.')).toBeTruthy()
    } finally { vi.useRealTimers() }
  })
})

describe('SessionWorkspace retry fences', () => {
  it('replaces the timed-out frame and starts a fresh bounded attempt', () => {
    vi.useFakeTimers()
    try {
      render(<SessionWorkspace connection={connection} selection={selection} frameUrl="/dsh-session/index.html" />)
      const first = screen.getByTitle('Session')
      act(() => vi.advanceTimersByTime(15000))
      fireEvent.click(screen.getByRole('button', { name: 'Retry' }))
      expect(screen.getByTitle('Session')).not.toBe(first)
      expect(screen.getByText('Connecting to live updates…')).toBeTruthy()
      act(() => vi.advanceTimersByTime(15000))
      expect(screen.getByText('Unable to open this session.')).toBeTruthy()
    } finally { vi.useRealTimers() }
  })
  it('ignores the old timer and old port after a scope change', () => {
    vi.useFakeTimers(); vi.stubGlobal('MessageChannel', Channel)
    try {
      const view = render(<SessionWorkspace connection={connection} selection={selection} frameUrl="/dsh-session/index.html" />)
      const frame = screen.getByTitle('Session') as HTMLIFrameElement
      const post = vi.spyOn(frame.contentWindow!, 'postMessage')
      fireEvent.load(frame)
      const nonce = (post.mock.calls[0][0] as { nonce: string }).nonce
      const oldPort = channels[0].port1
      act(() => vi.advanceTimersByTime(10000))
      view.rerender(<SessionWorkspace connection={{ ...connection, authorizationRevision: '2' }} selection={selection} frameUrl="/dsh-session/index.html" />)
      act(() => { oldPort.onmessage?.({ data: { type: 'ready', nonce } } as MessageEvent); oldPort.onmessage?.({ data: { type: 'boot-error' } } as MessageEvent); vi.advanceTimersByTime(5000) })
      expect(screen.getByText('Connecting to live updates…')).toBeTruthy()
      expect(screen.queryByText('Unable to open this session.')).toBeNull()
      act(() => vi.advanceTimersByTime(10000))
      expect(screen.getByText('Unable to open this session.')).toBeTruthy()
    } finally { vi.useRealTimers() }
  })
  it('ignores an old owner recovery response after the frame changes scope', async () => {
    vi.stubGlobal('MessageChannel', Channel)
    let finish!: (value: unknown) => void
    const view = render(<SessionWorkspace connection={connection} selection={selection} frameUrl="/dsh-session/index.html" />)
    const first = screen.getByTitle('Session') as HTMLIFrameElement
    const live = clients.at(-1)!
    live.invoke.mockImplementation((method: string) => method === 'recoverSubmission' ? new Promise(resolve => { finish = resolve }) : Promise.resolve([]))
    const post = vi.spyOn(first.contentWindow!, 'postMessage')
    fireEvent.load(first)
    const nonce = (post.mock.calls[0][0] as { nonce: string }).nonce
    act(() => { channels[0].port1.onmessage?.({ data: { type: 'ready', nonce } } as MessageEvent); channels[0].port1.onmessage?.({ data: { type: 'recovery-status', sessionId: 's', ok: true } } as MessageEvent) })
    expect(finish).toBeDefined()
    view.rerender(<SessionWorkspace connection={{ ...connection, authorizationRevision: '2' }} selection={selection} frameUrl="/dsh-session/index.html" />)
    await act(async () => { finish({ state: 'pending' }); await Promise.resolve() })
    expect(screen.getByText('Connecting to live updates…')).toBeTruthy()
    expect(screen.queryByText('A previous submission is still uncertain.')).toBeNull()
  })
})

it('cancels the boot deadline after successful recovery', async () => {
  vi.useFakeTimers(); vi.stubGlobal('MessageChannel', Channel)
  try {
    render(<SessionWorkspace connection={connection} selection={selection} frameUrl="/dsh-session/index.html" />)
    const frame = screen.getByTitle('Session') as HTMLIFrameElement
    const post = vi.spyOn(frame.contentWindow!, 'postMessage')
    fireEvent.load(frame)
    const nonce = (post.mock.calls[0][0] as { nonce: string }).nonce
    await act(async () => { channels[0].port1.onmessage?.({ data: { type: 'ready', nonce } } as MessageEvent); channels[0].port1.onmessage?.({ data: { type: 'recovery-status', sessionId: 's', ok: true } } as MessageEvent); await Promise.resolve() })
    act(() => vi.advanceTimersByTime(15000))
    expect(screen.queryByText('Unable to open this session.')).toBeNull()
    expect(screen.queryByText('Connecting to live updates…')).toBeNull()
  } finally { vi.useRealTimers() }
})


it('offers a new frame after history recovery fails without retrying a stop', async () => {
  vi.stubGlobal('MessageChannel', Channel)
  render(<SessionWorkspace connection={connection} selection={selection} frameUrl="/dsh-session/index.html" />)
  const first=screen.getByTitle('Session') as HTMLIFrameElement
  const post=vi.spyOn(first.contentWindow!, 'postMessage');const live=clients.at(-1)!
  fireEvent.load(first);const nonce=(post.mock.calls[0][0] as {nonce:string}).nonce
  act(()=>{channels[0].port1.onmessage?.({data:{type:'ready',nonce}} as MessageEvent);channels[0].port1.onmessage?.({data:{type:'recovery-status',sessionId:'s',ok:false}} as MessageEvent)})
  expect(screen.getByText('Unable to recover session history.')).toBeTruthy()
  expect(first.hidden).toBe(true)
  fireEvent.click(screen.getByRole('button',{name:'Retry'}))
  expect(screen.getByTitle('Session')).not.toBe(first);expect(live.close).toHaveBeenCalledOnce()
  expect((screen.getByTitle('Session') as HTMLIFrameElement).hidden).toBe(false)
  expect(live.invoke.mock.calls.filter(([method])=>method==='stopSession')).toHaveLength(0)
})

it('keeps an explicit unsupported-history result and stops the failed frame without attaching', async () => {
  vi.stubGlobal('MessageChannel', Channel)
  render(<SessionWorkspace connection={connection} selection={selection} frameUrl="/dsh-session/index.html" />)
  const frame = screen.getByTitle('Session') as HTMLIFrameElement
  const post = vi.spyOn(frame.contentWindow!, 'postMessage')
  const live = clients.at(-1)!
  live.invoke.mockRejectedValue(Object.assign(new Error('unsupported'), { code: 'historyUnsupported' }))
  fireEvent.load(frame)
  const { nonce } = post.mock.calls[0][0] as { nonce: string }
  act(() => {
    channels[0].port1.onmessage?.({ data: { type: 'ready', nonce } } as MessageEvent)
    channels[0].port1.onmessage?.({ data: { type: 'call', id: 1, method: 'history', args: ['s'] } } as MessageEvent)
  })
  expect(await screen.findByText('History unavailable for this agent.')).toBeTruthy()
  act(() => channels[0].port1.onmessage?.({ data: { type: 'recovery-status', sessionId: 's', ok: false } } as MessageEvent))
  expect(screen.getByText('History unavailable for this agent.')).toBeTruthy()
  expect(frame.hidden).toBe(true)
  expect(channels[0].port1.close).toHaveBeenCalledOnce()
  act(() => channels[0].port1.onmessage?.({ data: { type: 'call', id: 2, method: 'sendMessage', args: ['s', 'blocked'] } } as MessageEvent))
  expect(live.invoke.mock.calls.map(([method]) => method)).toEqual(['history'])
})
