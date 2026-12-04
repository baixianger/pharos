// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { SuperAgentDesk } from './superagent-desk'
import type { SuperAgent, SuperAgentClient } from '@/data/superagent-desk'
afterEach(() => { cleanup(); localStorage.clear(); vi.restoreAllMocks() })
it('discards late results and aborts the old identity request', async () => {
  let finish!: (a: SuperAgent[]) => void
  let oldSignal!: AbortSignal
  const client: SuperAgentClient = {
    list: vi.fn((tenant, signal) => { if (tenant === 'old') { oldSignal=signal; return new Promise<SuperAgent[]>(resolve => { finish=resolve }) } return Promise.resolve([{channelId:'new',agentId:'a',availability:'ready' as const}]) }),
    messages: vi.fn(async () => ({messages:[],nextCursor:null})),
    send: vi.fn(), recover: vi.fn(), run: vi.fn(), cancel:vi.fn(),
  }
  const props = {tenant:'old',account:'a',principal:'u',authRevision:1,channels:[{id:'old',name:'Old channel'},{id:'new',name:'New channel'}],onOpenThread:vi.fn(),client}
  const view=render(<SuperAgentDesk {...props} />)
  view.rerender(<SuperAgentDesk {...props} tenant="new" />)
  expect(oldSignal.aborted).toBe(true)
  finish([{channelId:'old',agentId:'a',availability:'ready' as const}])
  expect(await screen.findByText('New channel')).toBeTruthy()
  expect(screen.queryByText('Old channel')).toBeNull()
})
it('keeps uncertain key across channel navigation and checks it without sending again', async () => {
  const client: SuperAgentClient = {
    list: vi.fn(async () => [{channelId:'a',agentId:'agent',availability:'ready' as const}, {channelId:'b',agentId:'agent',availability:'ready' as const}]),
    messages: vi.fn(async () => ({messages:[],nextCursor:null})),
    send: vi.fn(async () => { throw new Error('lost') }),
    cancel:vi.fn(), recover: vi.fn(async () => ({messageId:'m',runId:'r',status:'running' as const,blockedReason:null})), run:vi.fn(),
  }
  render(<SuperAgentDesk tenant="t" account="a" principal="u" authRevision={1} channels={[{id:'a',name:'Alpha'},{id:'b',name:'Beta'}]} onOpenThread={vi.fn()} client={client} />)
  fireEvent.click(await screen.findByText('Alpha'))
  fireEvent.change(screen.getByRole('textbox',{name:'Message'}),{target:{value:'hello'}})
  await waitFor(() => expect((screen.getByRole('button',{name:'Send'}) as HTMLButtonElement).disabled).toBe(false))
  fireEvent.click(screen.getByRole('button',{name:'Send'}))
  await waitFor(() => expect(client.send).toHaveBeenCalledOnce())
  await screen.findByText('Send status unknown')
  fireEvent.click(screen.getByText('Beta')); fireEvent.click(screen.getByText('Alpha'))
  fireEvent.click(screen.getByText('Check send status'))
  await waitFor(() => expect(client.recover).toHaveBeenCalledOnce())
  expect(client.send).toHaveBeenCalledOnce()
})
it('restores an uncertain request after reload only for the same identity', async () => {
  const client: SuperAgentClient = {
    list: vi.fn(async () => [{channelId:'a',agentId:'agent',availability:'ready' as const}]),
    messages: vi.fn(async () => ({messages:[],nextCursor:null})),
    send: vi.fn(async () => { throw new Error('receipt lost') }),
    cancel:vi.fn(), recover: vi.fn(async () => ({messageId:'m',runId:'r',status:'running' as const,blockedReason:null})), run:vi.fn(),
  }
  const props={tenant:'reload-tenant',account:'owner',principal:'u',authRevision:1,channels:[{id:'a',name:'Alpha'}],onOpenThread:vi.fn(),client}
  const view=render(<SuperAgentDesk {...props} />)
  fireEvent.click(await screen.findByText('Alpha'))
  fireEvent.change(screen.getByRole('textbox',{name:'Message'}),{target:{value:'private text'}})
  await waitFor(() => expect((screen.getByRole('button',{name:'Send'}) as HTMLButtonElement).disabled).toBe(false))
  fireEvent.click(screen.getByRole('button',{name:'Send'}))
  await screen.findByText('Send status unknown')
  const stored=Object.entries(localStorage).filter(([key]) => key.startsWith('pharos.superagent.pending.'))
  expect(stored).toHaveLength(1)
  expect(JSON.stringify(stored)).not.toContain('private text')
  view.unmount()
  const other=render(<SuperAgentDesk {...props} account="other" />)
  fireEvent.click(await screen.findByText('Alpha'))
  await waitFor(() => expect((screen.getByRole('button',{name:'Send'}) as HTMLButtonElement).disabled).toBe(true))
  expect(screen.queryByRole('button',{name:'Check send status'})).toBeNull()
  other.unmount()
  render(<SuperAgentDesk {...props} authRevision={2} />)
  fireEvent.click(await screen.findByText('Alpha'))
  fireEvent.click(await screen.findByRole('button',{name:'Check send status'}))
  await waitFor(() => expect(client.recover).toHaveBeenCalledOnce())
  expect(client.send).toHaveBeenCalledOnce()
  expect(vi.mocked(client.recover).mock.calls[0][2]).toBe(stored[0][1])
})
it('does not POST if durable storage fails', async () => {
  const client: SuperAgentClient = {
    list: vi.fn(async () => [{channelId:'a',agentId:'agent',availability:'ready' as const}]),
    messages: vi.fn(async () => ({messages:[],nextCursor:null})), send:vi.fn(), recover:vi.fn(), run:vi.fn(), cancel:vi.fn(),
  }
  const set = vi.spyOn(Storage.prototype,'setItem').mockImplementation(() => { throw new Error('blocked') })
  render(<SuperAgentDesk tenant="storage" account="a" principal="u" authRevision={1} channels={[{id:'a',name:'Alpha'}]} onOpenThread={vi.fn()} client={client} />)
  fireEvent.click(await screen.findByText('Alpha'))
  fireEvent.change(screen.getByRole('textbox',{name:'Message'}),{target:{value:'hello'}})
  await waitFor(() => expect((screen.getByRole('button',{name:'Send'}) as HTMLButtonElement).disabled).toBe(false))
  fireEvent.click(screen.getByRole('button',{name:'Send'}))
  await screen.findByText('Send storage unavailable')
  expect(client.send).not.toHaveBeenCalled()
  set.mockRestore()
})
it('opens the real feedback form only for the selected known channel',async()=>{
 vi.spyOn(globalThis,'fetch').mockImplementation(async input=>String(input).endsWith('/feedback/config')?new Response(JSON.stringify({configured:{repository:'pai/pharos',revision:'1',reviewRequired:false}})):new Response('{}',{status:404}))
 const client:SuperAgentClient={list:vi.fn(async()=>[{channelId:'c',agentId:'a',availability:'ready' as const}]),messages:vi.fn(async()=>({messages:[],nextCursor:null})),send:vi.fn(),recover:vi.fn(),run:vi.fn(),cancel:vi.fn()}
 render(<SuperAgentDesk tenant="t" account="u" principal="u" authRevision={1} channels={[{id:'c',name:'Alpha',threads:[{id:'th',title:'Discussion'}]}]} onOpenThread={()=>{}} client={client}/>);fireEvent.click(await screen.findByRole('button',{name:'Alpha'}));fireEvent.click(await screen.findByRole('button',{name:'Feedback'}));expect(await screen.findByRole('radio',{name:'Private security'})).toBeTruthy();expect(screen.getByRole('radio',{name:'Public feedback'}).getAttribute('aria-checked')).toBe('false')
})
it('renders scoped message items and prepends an older page without losing the draft', async () => {
  const client: SuperAgentClient = {
    list: vi.fn(async () => [{channelId:'a',agentId:'agent',availability:'ready' as const}]),
    messages: vi.fn(async (_tenant, _channel, cursor) => cursor
      ? {messages:[{id:'older',runId:'r',role:'assistant' as const,body:'Earlier'}],nextCursor:null}
      : {messages:[{id:'newer',runId:'r',role:'user' as const,body:'Recent'}],nextCursor:'cursor-1'}),
    send:vi.fn(), recover:vi.fn(), run:vi.fn(async()=>({status:'completed' as const,blockedReason:null})), cancel:vi.fn(),
  }
  const view=render(<SuperAgentDesk tenant="t" account="owner" principal="u" authRevision={1} channels={[{id:'a',name:'Alpha'}]} onOpenThread={vi.fn()} client={client} />)
  fireEvent.click(await screen.findByRole('button',{name:'Alpha'}))
  await screen.findByText('Recent')
  fireEvent.change(screen.getByRole('textbox',{name:'Message'}),{target:{value:'draft'}})
  fireEvent.click(screen.getByRole('button',{name:'Older messages'}))
  await screen.findByText('Earlier')
  const items=Array.from(view.container.querySelectorAll('[data-slot="message-scroller-item"]'))
  expect(items.map(item=>item.getAttribute('data-message-id'))).toEqual(['older','newer'])
  expect(items[0].textContent).toContain('Earlier'); expect(items[1].textContent).toContain('Recent')
  expect((screen.getByRole('textbox',{name:'Message'}) as HTMLInputElement).value).toBe('draft')
  expect(client.messages).toHaveBeenCalledWith('t','a','cursor-1',expect.any(AbortSignal))
  expect(client.send).not.toHaveBeenCalled()
})
it('refreshes an accepted run until it completes', async () => {
  const client: SuperAgentClient = {
    list: vi.fn(async () => [{channelId:'a',agentId:'agent',availability:'ready' as const}]),
    messages: vi.fn(async () => ({messages:[],nextCursor:null})),
    send: vi.fn(async () => ({messageId:'m',runId:'r'})),
    recover: vi.fn(), cancel:vi.fn(),
    run: vi.fn(async () => ({status:'completed' as const,blockedReason:null})),
  }
  render(<SuperAgentDesk tenant="t" account="a" principal="u" authRevision={1} channels={[{id:'a',name:'Alpha'}]} onOpenThread={vi.fn()} client={client} />)
  fireEvent.click(await screen.findByText('Alpha'))
  fireEvent.change(screen.getByRole('textbox',{name:'Message'}),{target:{value:'hello'}})
  await waitFor(() => expect((screen.getByRole('button',{name:'Send'}) as HTMLButtonElement).disabled).toBe(false))
  fireEvent.click(screen.getByRole('button',{name:'Send'}))
  expect(await screen.findByText('completed · Refresh', {}, {timeout: 4000})).toBeTruthy()
  expect(client.run).toHaveBeenCalledTimes(1)
})
it('sends dispatch consent with a new thread and requires a thread scope otherwise', async () => {
  const client: SuperAgentClient = {
    list: vi.fn(async () => [{channelId:'a',agentId:'agent',availability:'ready' as const}]),
    messages: vi.fn(async () => ({messages:[],nextCursor:null})),
    send: vi.fn(async () => ({messageId:'m',runId:'r'})), recover:vi.fn(), cancel:vi.fn(), run:vi.fn(async () => ({status:'completed' as const,blockedReason:null})),
  }
  render(<SuperAgentDesk tenant="dispatch" account="owner" principal="u" authRevision={1} channels={[{id:'a',name:'Alpha'}]} onOpenThread={vi.fn()} client={client} />)
  fireEvent.click(await screen.findByText('Alpha'))
  fireEvent.change(screen.getByRole('textbox',{name:'Message'}),{target:{value:'Create and dispatch'}})
  fireEvent.click(screen.getByRole('button',{name:'Public actions'}))
  fireEvent.click(await screen.findByRole('button',{name:'Dispatch task'}))
  fireEvent.click(screen.getByRole('button',{name:'Send'}))
  await screen.findByText('Select a target thread')
  expect(client.send).not.toHaveBeenCalled()
  for (const name of ['New thread','Create task','Post message']) fireEvent.click(screen.getByRole('button',{name}))
  fireEvent.click(screen.getByRole('button',{name:'Send'}))
  await waitFor(() => expect(client.send).toHaveBeenCalledOnce())
  const consent = vi.mocked(client.send).mock.calls[0][4]
  expect(consent?.actions).toHaveLength(4)
  expect(consent?.actions).toEqual(expect.arrayContaining(['create_thread','create_task','publish_message','dispatch_task']))
  expect(consent?.threadIds).toEqual([])
})
it('shows a retryable block and cancels the owned run', async () => {
  const client: SuperAgentClient = {
    list:vi.fn(async()=>[{channelId:'a',agentId:'agent',availability:'ready' as const,schedulerHealth:{progress:'stale' as const,lastProgressMs:1,lastCronSuccessMs:null,lastCronErrorMs:2,lastCronError:'routine claim unavailable'}}]),
    messages:vi.fn(async()=>({messages:[],nextCursor:null})), send:vi.fn(async()=>({messageId:'m',runId:'r'})), recover:vi.fn(),
    run:vi.fn(async()=>({status:'blocked' as const,blockedReason:'scope_mismatch' as const})), cancel:vi.fn(async()=>({status:'cancelled' as const,blockedReason:null})),
  }
  render(<SuperAgentDesk tenant="blocked" account="owner" principal="u" authRevision={1} channels={[{id:'a',name:'Alpha'}]} onOpenThread={vi.fn()} client={client} />)
  fireEvent.click(await screen.findByText('Alpha'))
  expect(screen.queryByText('Scheduler progress stale')).toBeNull()
  fireEvent.click(screen.getByRole('button',{name:'Agent details'}))
  expect(screen.getByText('Scheduler progress stale')).toBeTruthy()
  expect(screen.getByText('Cron tick failed: routine claim unavailable')).toBeTruthy()
  fireEvent.change(screen.getByRole('textbox',{name:'Message'}),{target:{value:'work'}})
  await waitFor(()=>expect((screen.getByRole('button',{name:'Send'}) as HTMLButtonElement).disabled).toBe(false))
  fireEvent.click(screen.getByRole('button',{name:'Send'}))
  await screen.findByRole('button',{name:'Blocked: binding changed · Refresh'}, {timeout:4000})
  fireEvent.click(screen.getByRole('button',{name:'Cancel run'}))
  await screen.findByRole('button',{name:'cancelled · Refresh'})
  expect(client.cancel).toHaveBeenCalledOnce()
})
