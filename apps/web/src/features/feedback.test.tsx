// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { Feedback } from './feedback'
import type { FeedbackClient } from '@/data/feedback'
afterEach(()=>{cleanup();localStorage.clear();vi.restoreAllMocks()})
it('shows exact public payload before submitting and keeps unknown for GET recovery after remount',async()=>{
 const client:FeedbackClient={config:vi.fn(async()=> ({repository:'pai/pharos',revision:'1',reviewRequired:false})),submit:vi.fn(async()=>{throw new Error('lost')}),lookup:vi.fn(async()=>({receipt:'r',status:'accepted' as const,issue:null,sourceThreadId:null})),get:vi.fn()}
 const props={tenant:'t',channel:'c',account:'a',principal:'u',authRevision:1,client}
 const view=render(<Feedback {...props}/>)
 fireEvent.click(screen.getByRole('radio',{name:'Public feedback'}));fireEvent.change(screen.getByRole('textbox',{name:'Title'}),{target:{value:'Public title'}})
 fireEvent.change(screen.getByRole('textbox',{name:'Details'}),{target:{value:'Public details'}})
 await waitFor(()=>expect((screen.getByRole('button',{name:'Review feedback'}) as HTMLButtonElement).disabled).toBe(false))
 fireEvent.click(screen.getByRole('button',{name:'Review feedback'}))
 expect(screen.getByText('Public title')).toBeTruthy();expect(screen.getByText('Public details')).toBeTruthy();expect(client.submit).not.toHaveBeenCalled()
 fireEvent.click(screen.getByRole('button',{name:'Submit'})); await screen.findByText('Submission status unknown')
 view.unmount();render(<Feedback {...props} authRevision={2}/>)
 fireEvent.click(await screen.findByRole('button',{name:'Check submission status'}))
 await waitFor(()=>expect(client.lookup).toHaveBeenCalledOnce());expect(client.submit).toHaveBeenCalledOnce()
})
it('does not submit when durable request storage fails',async()=>{
 const client:FeedbackClient={config:vi.fn(async()=> ({repository:'pai/pharos',revision:'1',reviewRequired:false})),submit:vi.fn(),lookup:vi.fn(),get:vi.fn()}
 vi.spyOn(Storage.prototype,'setItem').mockImplementation(()=>{throw new Error('storage blocked')})
 render(<Feedback tenant="fail" channel="c" account="a" principal="u" authRevision={1} client={client}/>)
 fireEvent.click(screen.getByRole('radio',{name:'Public feedback'}));fireEvent.change(screen.getByRole('textbox',{name:'Title'}),{target:{value:'Title'}})
 fireEvent.change(screen.getByRole('textbox',{name:'Details'}),{target:{value:'Body'}})
 await waitFor(()=>expect((screen.getByRole('button',{name:'Review feedback'}) as HTMLButtonElement).disabled).toBe(false))
 fireEvent.click(screen.getByRole('button',{name:'Review feedback'}));fireEvent.click(screen.getByRole('button',{name:'Submit'}))
 await screen.findByText('Send storage unavailable');expect(client.submit).not.toHaveBeenCalled()
})
it('requires explicit consent to return updates to the discussion',async()=>{
 const client:FeedbackClient={config:vi.fn(async()=>({repository:'pai/pharos',revision:'v1',reviewRequired:false})),submit:vi.fn(async()=>({receipt:'r',status:'accepted' as const,issue:null,sourceThreadId:'thread'})),lookup:vi.fn(),get:vi.fn()}
 render(<Feedback tenant="consent" channel="c" account="a" principal="u" authRevision={1} sourceThreadId="thread" client={client}/>)
 fireEvent.click(screen.getByRole('radio',{name:'Public feedback'}));fireEvent.change(screen.getByRole('textbox',{name:'Title'}),{target:{value:'Title'}});fireEvent.change(screen.getByRole('textbox',{name:'Details'}),{target:{value:'Body'}})
 await waitFor(()=>expect((screen.getByRole('button',{name:'Review feedback'}) as HTMLButtonElement).disabled).toBe(false))
 const toggle=screen.getByRole('switch',{name:'Return to discussion'});expect(toggle.getAttribute('aria-checked')).toBe('false')
 fireEvent.click(toggle);fireEvent.click(screen.getByRole('button',{name:'Review feedback'}))
 expect(screen.getByText('Return updates to this discussion')).toBeTruthy();expect(screen.getByText(/pai\/pharos/)).toBeTruthy()
 fireEvent.click(screen.getByRole('button',{name:'Submit'}))
 await waitFor(()=>expect(client.submit).toHaveBeenCalledOnce())
 expect(vi.mocked(client.submit).mock.calls[0][2]).toEqual({securityClass:'public_feedback',title:'Title',body:'Body',configRevision:'v1',sourceThreadId:'thread',returnToThread:true})
})
it('restores a confirmed receipt after remount without sending again',async()=>{
 const receipt={receipt:'receipt-id',status:'accepted' as const,issue:null,sourceThreadId:null}
 const client:FeedbackClient={config:vi.fn(async()=>({repository:'pai/pharos',revision:'v1',reviewRequired:false})),submit:vi.fn(async()=>receipt),lookup:vi.fn(),get:vi.fn(async()=>({...receipt,status:'published' as const,issue:{number:4,url:'https://github.com/pai/pharos/issues/4'}}))}
 const props={tenant:'receipt',channel:'c',account:'a',principal:'u',authRevision:1,client}
 const view=render(<Feedback {...props}/>);fireEvent.click(screen.getByRole('radio',{name:'Public feedback'}));fireEvent.change(screen.getByRole('textbox',{name:'Title'}),{target:{value:'Title'}});fireEvent.change(screen.getByRole('textbox',{name:'Details'}),{target:{value:'Body'}})
 await waitFor(()=>expect((screen.getByRole('button',{name:'Review feedback'}) as HTMLButtonElement).disabled).toBe(false))
 fireEvent.click(screen.getByRole('button',{name:'Review feedback'}));fireEvent.click(screen.getByRole('button',{name:'Submit'}));await screen.findByRole('button',{name:'accepted · Refresh'})
 view.unmount();render(<Feedback {...props} authRevision={2}/>);await screen.findByRole('button',{name:'published · Refresh'});expect(client.get).toHaveBeenCalledOnce();expect(client.submit).toHaveBeenCalledOnce()
})
it('requires a separate review discussion when policy requires approval',async()=>{
 const client:FeedbackClient={config:vi.fn(async()=>({repository:'pai/pharos',revision:'v1',reviewRequired:true})),submit:vi.fn(async()=>({receipt:'r',status:'accepted' as const,issue:null,sourceThreadId:null})),lookup:vi.fn(),get:vi.fn()}
 const create=vi.fn(async()=>{});const props={tenant:'review',channel:'c',account:'a',principal:'u',authRevision:1,client,onCreateReviewThread:create}
 const view=render(<Feedback {...props}/>);fireEvent.click(screen.getByRole('radio',{name:'Public feedback'}));fireEvent.change(screen.getByRole('textbox',{name:'Title'}),{target:{value:'Title'}});fireEvent.change(screen.getByRole('textbox',{name:'Details'}),{target:{value:'Body'}})
 const createButton=await screen.findByRole('button',{name:'Create review discussion'});expect((screen.getByRole('button',{name:'Review feedback'}) as HTMLButtonElement).disabled).toBe(true)
 fireEvent.click(createButton);await waitFor(()=>expect(create).toHaveBeenCalledOnce())
 view.rerender(<Feedback {...props} reviewThreads={[{id:'review-thread',title:'Review room'}]}/>);fireEvent.click(screen.getByRole('radio',{name:'Review room'}))
 await waitFor(()=>expect((screen.getByRole('button',{name:'Review feedback'}) as HTMLButtonElement).disabled).toBe(false))
 fireEvent.click(screen.getByRole('button',{name:'Review feedback'}));fireEvent.click(screen.getByRole('button',{name:'Submit'}));await waitFor(()=>expect(client.submit).toHaveBeenCalledOnce())
 expect(vi.mocked(client.submit).mock.calls[0][2]).toEqual({securityClass:'public_feedback',title:'Title',body:'Body',configRevision:'v1',reviewThreadId:'review-thread',returnToThread:false})
})
it('requires an explicit classification and submits private feedback without a public preview',async()=>{
 const client:FeedbackClient={config:vi.fn(async()=>({repository:'pai/pharos',revision:'v1',reviewRequired:false})),submit:vi.fn(async()=>({receipt:'r',status:'accepted' as const,issue:null,sourceThreadId:null})),lookup:vi.fn(),get:vi.fn()}
 render(<Feedback tenant="private" channel="c" account="a" principal="u" authRevision={1} client={client}/> )
 fireEvent.change(screen.getByRole('textbox',{name:'Title'}),{target:{value:'Security title'}})
 fireEvent.change(screen.getByRole('textbox',{name:'Details'}),{target:{value:'Sensitive details'}})
 await screen.findByRole('radio',{name:'Private security'})
 expect((screen.getByRole('button',{name:'Review feedback'}) as HTMLButtonElement).disabled).toBe(true)
 fireEvent.click(screen.getByRole('radio',{name:'Private security'}))
 await waitFor(()=>expect((screen.getByRole('button',{name:'Review feedback'}) as HTMLButtonElement).disabled).toBe(false))
 fireEvent.click(screen.getByRole('button',{name:'Review feedback'}))
 expect(screen.getByText('This feedback stays private.')).toBeTruthy()
 expect(screen.queryByText(/may be published/)).toBeNull()
 fireEvent.click(screen.getByRole('button',{name:'Submit'}))
 await waitFor(()=>expect(client.submit).toHaveBeenCalledOnce())
 expect(vi.mocked(client.submit).mock.calls[0][2]).toMatchObject({securityClass:'private_security',title:'Security title',body:'Sensitive details'})
})
it('allows private intake without a review thread even when public review is required',async()=>{
 const client:FeedbackClient={config:vi.fn(async()=>({repository:'pai/pharos',revision:'v1',reviewRequired:true})),submit:vi.fn(async()=>({receipt:'r',status:'accepted' as const,issue:null,sourceThreadId:null})),lookup:vi.fn(),get:vi.fn()}
 render(<Feedback tenant="private-policy" channel="c" account="a" principal="u" authRevision={1} client={client}/> )
 fireEvent.change(screen.getByRole('textbox',{name:'Title'}),{target:{value:'Security title'}})
 fireEvent.change(screen.getByRole('textbox',{name:'Details'}),{target:{value:'Sensitive details'}})
 fireEvent.click(screen.getByRole('radio',{name:'Public feedback'}))
 await screen.findByRole('button',{name:'Create review discussion'})
 expect((screen.getByRole('button',{name:'Review feedback'}) as HTMLButtonElement).disabled).toBe(true)
 fireEvent.click(screen.getByRole('radio',{name:'Private security'}))
 expect(screen.queryByRole('button',{name:'Create review discussion'})).toBeNull()
 await waitFor(()=>expect((screen.getByRole('button',{name:'Review feedback'}) as HTMLButtonElement).disabled).toBe(false))
 fireEvent.click(screen.getByRole('button',{name:'Review feedback'}));fireEvent.click(screen.getByRole('button',{name:'Submit'}))
 await waitFor(()=>expect(client.submit).toHaveBeenCalledOnce())
 expect(vi.mocked(client.submit).mock.calls[0][2]).toEqual({securityClass:'private_security',title:'Security title',body:'Sensitive details',configRevision:'v1',returnToThread:false})
})
