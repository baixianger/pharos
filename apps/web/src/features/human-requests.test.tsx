// @vitest-environment jsdom
import { describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach } from 'vitest'
import { HumanRequests, type HumanRequestsProps } from './human-requests'
import type { HumanRequest } from '@/data/human-requests'
afterEach(()=>{cleanup();localStorage.clear();vi.restoreAllMocks()})
const row: HumanRequest={id:'r',channelId:'c',threadId:'t',kind:'clarification',question:'Which path?',options:[],eligible:'members',expiresAt:null,revision:4,state:'pending',delivery:null,sourceKind:'thread',sourceId:'t',sourceRevision:'1',sourceHash:'thread'}
function setup() {
  const client={feedbackReview:vi.fn(),confirmFeedbackReview:vi.fn(),list:vi.fn().mockResolvedValue([row]),create:vi.fn(),decide:vi.fn().mockResolvedValue({id:'d',delivery:'pending'})}
  const props:HumanRequestsProps={tenantId:'tenant',channelId:'c',threadId:'t',principal:'alice',accountRevision:1,identityKind:'user',role:'member',client}
  return {client,props}
}
describe('HumanRequests',()=>{
  it('answers without a Session with the displayed revision',async()=>{
    const {client,props}=setup(); render(<HumanRequests {...props}/>)
    fireEvent.change(await screen.findByLabelText('Answer Which path?'),{target:{value:'Path A'}});fireEvent.click(screen.getByText('Reply'))
    await waitFor(()=>expect(client.decide).toHaveBeenCalledWith('tenant','c','r',4,{optionId:null,text:'Path A'},expect.any(String),expect.any(AbortSignal)))
  })
  it('hides answer actions from agents and removed members',async()=>{
    const {props}=setup();const view=render(<HumanRequests {...props} identityKind="agent" />)
    await screen.findByText('Which path?');expect(screen.queryByText('Reply')).toBeNull()
    view.rerender(<HumanRequests {...props} role={null} />);await screen.findByText('Which path?');expect(screen.queryByText('Reply')).toBeNull()
  })
  it('clears old account and scope while new load is pending',async()=>{
    const {client,props}=setup();const view=render(<HumanRequests {...props}/>);await screen.findByText('Which path?')
    client.list.mockImplementationOnce(()=>new Promise(()=>{}));view.rerender(<HumanRequests {...props} channelId="other" accountRevision={2}/>);expect(screen.queryByText('Which path?')).toBeNull();expect(screen.getByRole('status').textContent).toBe('Loading')
  })
  it('shows pending delivery without claiming execution',async()=>{
    const {client,props}=setup();client.list.mockResolvedValue([{...row,state:'answered',delivery:'pending'}]);render(<HumanRequests {...props}/>);await screen.findByText('Response awaiting delivery');expect(screen.queryByText('Reply')).toBeNull()
  })
  it('does not allow feedback review until the full payload is available',async()=>{
    const {client,props}=setup();client.list.mockResolvedValue([{...row,sourceKind:'feedback'}]);render(<HumanRequests {...props}/>);await screen.findByText('Full review unavailable');expect(screen.queryByText('Reply')).toBeNull()
  })

  it('requires explicit full-content confirmation before approval',async()=>{
    const {client,props}=setup();const feedback={...row,kind:'approval' as const,eligible:'reviewers' as const,sourceKind:'feedback',sourceId:'receipt',sourceRevision:'config',sourceHash:'a'.repeat(64),options:[{id:'approve',label:'Approve'},{id:'reject',label:'Reject'}]};client.list.mockResolvedValue([feedback]);client.feedbackReview.mockResolvedValue({title:'Title',body:'Complete body',repository:'owner/repo',returnToThread:true,reviewThreadId:'t',sourceThreadId:'source',payloadHash:feedback.sourceHash,sourceRevision:'config'});client.confirmFeedbackReview.mockResolvedValue(undefined);
    render(<HumanRequests {...props} role="reviewer"/>);fireEvent.click(await screen.findByText('Review full feedback'));await screen.findByText('Complete body');expect(screen.queryByText('Approve')).toBeNull();
    fireEvent.click(screen.getByText('I reviewed the full feedback'));await screen.findByText('Approve');expect(client.confirmFeedbackReview).toHaveBeenCalledTimes(1);fireEvent.click(screen.getByText('Approve'));await waitFor(()=>expect(client.decide).toHaveBeenCalledWith('tenant','c','r',4,{optionId:'approve',text:null},expect.any(String),expect.any(AbortSignal)))
  })
  it('blocks feedback approval when confirmation fails',async()=>{
    const {client,props}=setup();const feedback={...row,kind:'approval' as const,eligible:'reviewers' as const,sourceKind:'feedback',sourceId:'receipt',sourceRevision:'config',sourceHash:'a'.repeat(64),options:[{id:'approve',label:'Approve'},{id:'reject',label:'Reject'}]};client.list.mockResolvedValue([feedback]);client.feedbackReview.mockResolvedValue({title:'Title',body:'Complete body',repository:'owner/repo',returnToThread:false,reviewThreadId:'t',sourceThreadId:'source',payloadHash:feedback.sourceHash,sourceRevision:'config'});client.confirmFeedbackReview.mockRejectedValue(new Error());render(<HumanRequests {...props} role="reviewer"/>);fireEvent.click(await screen.findByText('Review full feedback'));await screen.findByText('Complete body');fireEvent.click(screen.getByText('I reviewed the full feedback'));await screen.findByText('Review could not be confirmed.');expect(screen.queryByText('Approve')).toBeNull();expect(client.decide).not.toHaveBeenCalled()
  })

})
it('never routes evidence approval through the generic decision action',async()=>{
 const {client,props}=setup();client.list.mockResolvedValue([{...row,kind:'approval',eligible:'reviewers',sourceKind:'product_feedback_evidence',sourceHash:'a'.repeat(64),options:[{id:'approve',label:'Approve'},{id:'reject',label:'Reject'}]}]);render(<HumanRequests {...props} role="reviewer"/>);expect(await screen.findByRole('button',{name:'Review evidence'})).toBeTruthy();expect(screen.queryByRole('button',{name:'Approve'})).toBeNull();expect(client.decide).not.toHaveBeenCalled()
})
it('retains a clarification click across focus refresh and submits once after authorization',async()=>{
 const {client,props}=setup();let finish!:(v:boolean)=>void;const authorizeAction=vi.fn(()=>new Promise<boolean>(resolve=>{finish=resolve}));const view=render(<HumanRequests {...props} authorizeAction={authorizeAction}/>);const input=await screen.findByLabelText('Answer Which path?');fireEvent.change(input,{target:{value:'Use A'}});const reply=screen.getByRole('button',{name:'Reply'});fireEvent.pointerDown(reply);view.rerender(<HumanRequests {...props} suspended authorizeAction={authorizeAction}/>);fireEvent.click(reply);expect(client.decide).not.toHaveBeenCalled();finish(true);await waitFor(()=>expect(client.decide).toHaveBeenCalledTimes(1));expect(client.decide.mock.calls[0][4]).toEqual({optionId:null,text:'Use A'})
})
it('does not submit a choice when fresh authorization is denied',async()=>{
 const {client,props}=setup();client.list.mockResolvedValue([{...row,kind:'choice',options:[{id:'a',label:'Choice A'},{id:'b',label:'Choice B'}]}]);let finish!:(v:boolean)=>void;const authorizeAction=vi.fn(()=>new Promise<boolean>(resolve=>{finish=resolve}));const view=render(<HumanRequests {...props} authorizeAction={authorizeAction}/>);const choice=await screen.findByRole('button',{name:'Choice A'});fireEvent.pointerDown(choice);view.rerender(<HumanRequests {...props} suspended authorizeAction={authorizeAction}/>);fireEvent.click(choice);finish(false);await screen.findByText('Could not confirm. Refresh before trying again.');expect(client.decide).not.toHaveBeenCalled()
})
it('keeps an uncertain answer locked across remount and does not resend',async()=>{
 const {client,props}=setup();client.decide.mockRejectedValue(new Error('lost'));const v=render(<HumanRequests {...props}/>);const input=await screen.findByLabelText('Answer Which path?');fireEvent.change(input,{target:{value:'Use A'}});fireEvent.click(screen.getByRole('button',{name:'Reply'}));await screen.findByText('Could not confirm. Refresh before trying again.');v.unmount();render(<HumanRequests {...props} accountRevision={2}/>);const next=await screen.findByLabelText('Answer Which path?');fireEvent.change(next,{target:{value:'Use A'}});fireEvent.click(screen.getByRole('button',{name:'Reply'}));await screen.findByText('Could not confirm. Refresh before trying again.');expect(client.decide).toHaveBeenCalledTimes(1)
})
it('shows an unsupported source without exposing its text or generic controls',async()=>{const {client,props}=setup();client.list.mockResolvedValue([{...row,sourceKind:'future_private_source',question:'Private opaque question'}]);render(<HumanRequests {...props}/>);await screen.findByText('Unsupported request');expect(screen.queryByText('Private opaque question')).toBeNull();expect(screen.queryByText('Reply')).toBeNull();expect(client.decide).not.toHaveBeenCalled()})
it('offers the dedicated security review only to a human reviewer',async()=>{const {client,props}=setup();client.list.mockResolvedValue([{...row,kind:'approval',eligible:'reviewers',sourceKind:'feedback_security_release',sourceId:'receipt',sourceRevision:'1',sourceHash:'a'.repeat(64),options:[{id:'publish',label:'Publish'},{id:'keep_private',label:'Keep private'}]}]);const v=render(<HumanRequests {...props} role="member"/>);await screen.findByText('Private feedback release');expect(screen.queryByRole('button',{name:'Review private feedback'})).toBeNull();v.rerender(<HumanRequests {...props} role="reviewer"/>);await screen.findByRole('button',{name:'Review private feedback'});expect(client.decide).not.toHaveBeenCalled();v.rerender(<HumanRequests {...props} role="reviewer" identityKind="agent"/>);await screen.findByText('Private feedback release');expect(screen.queryByRole('button',{name:'Review private feedback'})).toBeNull()})


it('creates a choice request once with trimmed nonempty choices and minimum two options',async()=>{
 const {client,props}=setup();let resolve!:(v:unknown)=>void;client.create.mockImplementation(()=>new Promise(r=>{resolve=r}));render(<HumanRequests {...props}/>);await screen.findByText('Which path?');
 fireEvent.click(screen.getByRole('radio',{name:'Choice'}));fireEvent.change(screen.getByLabelText('Question'),{target:{value:'  Pick one  '}});const choices=screen.getByLabelText('Choices, one per line');fireEvent.change(choices,{target:{value:'  A  \n  \n'}});expect((screen.getByRole('button',{name:'Ask'}) as HTMLButtonElement).disabled).toBe(true);
 fireEvent.change(choices,{target:{value:'  A  \n  \n B  '}});fireEvent.click(screen.getByRole('button',{name:'Ask'}));await waitFor(()=>expect(client.create).toHaveBeenCalledTimes(1));expect(client.create).toHaveBeenCalledWith('tenant','c','t',{kind:'choice',question:'Pick one',options:[{id:'1',label:'A'},{id:'2',label:'B'}],eligible:'members',expiresAt:null},expect.any(String),expect.any(AbortSignal));expect((screen.getByRole('button',{name:'Ask'}) as HTMLButtonElement).disabled).toBe(true);resolve({});
})
it('does not create a request after authorization fails',async()=>{
 const {client,props}=setup();render(<HumanRequests {...props} authorizeAction={async()=>false}/>);await screen.findByText('Which path?');fireEvent.change(screen.getByLabelText('Question'),{target:{value:'Question'}});fireEvent.click(screen.getByRole('button',{name:'Ask'}));await screen.findByText('Could not confirm. Refresh before trying again.');expect(client.create).not.toHaveBeenCalled();
})

it('keeps Choice selected on a second click and preserves drafts across type changes',async()=>{
 const {props}=setup();render(<HumanRequests {...props}/>);await screen.findByText('Which path?');
 fireEvent.change(screen.getByLabelText('Question'),{target:{value:'Draft question'}});
 const choice=screen.getByRole('radio',{name:'Choice'});fireEvent.click(choice);fireEvent.change(screen.getByLabelText('Choices, one per line'),{target:{value:'A\nB'}});
 fireEvent.click(choice);expect(screen.getByLabelText('Choices, one per line')).toBeTruthy();expect(choice.getAttribute('aria-checked')).toBe('true');
 fireEvent.click(screen.getByRole('radio',{name:'Clarification'}));expect(screen.queryByLabelText('Choices, one per line')).toBeNull();
 expect((screen.getByLabelText('Question') as HTMLInputElement).value).toBe('Draft question');fireEvent.click(screen.getByRole('radio',{name:'Choice'}));expect((screen.getByLabelText('Choices, one per line') as HTMLTextAreaElement).value).toBe('A\nB');
})
it('preserves an unknown create request key across remount without sending another create',async()=>{
 const {client,props}=setup();client.create.mockRejectedValue(new Error('lost'));const v=render(<HumanRequests {...props}/>);await screen.findByText('Which path?');
 fireEvent.change(screen.getByLabelText('Question'),{target:{value:'Draft question'}});fireEvent.click(screen.getByRole('button',{name:'Ask'}));await screen.findByText('Could not confirm. Refresh before trying again.');
 const requestId=client.create.mock.calls[0][4] as string;const {pendingStorageKey}=await import('@/data/superagent-desk');const key=await pendingStorageKey({account:'alice',tenant:'tenant',principal:'alice',channel:'c',agent:'human:create:t'});expect(localStorage.getItem(key)).toBe(requestId);v.unmount();
 render(<HumanRequests {...props} accountRevision={2}/>);await screen.findByText('Which path?');fireEvent.change(screen.getByLabelText('Question'),{target:{value:'Draft question'}});fireEvent.click(screen.getByRole('button',{name:'Ask'}));await screen.findByText('Could not confirm. Refresh before trying again.');expect(client.create).toHaveBeenCalledTimes(1);expect(localStorage.getItem(key)).toBe(requestId);
})

it('shows the empty component only for a successful empty request list', async () => {
 const {client,props}=setup();client.list.mockResolvedValue([]);render(<HumanRequests {...props}/>);expect((await screen.findByText('No requests')).closest('[data-slot="empty"]')).toBeTruthy()
})
it('does not show an empty request list when loading or unavailable', async () => {
 const {client,props}=setup();client.list.mockRejectedValue(new Error('offline'));render(<HumanRequests {...props}/>);expect(screen.queryByText('No requests')).toBeNull();await waitFor(()=>expect(screen.getByText(/Requests unavailable/)).toBeTruthy());expect(screen.queryByText('No requests')).toBeNull()
})
