import { expect, it, vi } from 'vitest'
import { createFeedbackClient } from './feedback'
it('submits only reviewed payload and never repeats a lost POST on lookup',async()=>{
 const fetcher=vi.fn().mockRejectedValueOnce(new Error('lost')).mockResolvedValueOnce(new Response(JSON.stringify({receipt:'r',status:'accepted',issue:null,sourceThreadId:'thread'})))
 const api=createFeedbackClient(fetcher);const signal=new AbortController().signal
 await expect(api.submit('tenant','channel',{securityClass:'public_feedback',title:'Title',body:'Public',configRevision:'1',sourceThreadId:'thread',returnToThread:false},'key',signal)).rejects.toMatchObject({uncertain:true})
 const result=await api.lookup('tenant','channel','key',signal)
 expect(result.status).toBe('accepted')
 expect(JSON.parse(fetcher.mock.calls[0][1].body)).toEqual({securityClass:'public_feedback',title:'Title',body:'Public',configRevision:'1',sourceThreadId:'thread',returnToThread:false})
 expect(fetcher.mock.calls[0][1].headers['Idempotency-Key']).toBe('key')
 expect(fetcher.mock.calls[1][1].method).toBe('GET')
 expect(fetcher).toHaveBeenCalledTimes(2)
})
it('loads the configured review requirement and treats missing config as disabled',async()=>{
 const fetcher=vi.fn().mockResolvedValueOnce(new Response(JSON.stringify({configured:{repository:'pai/pharos',revision:'v1',reviewRequired:true}}))).mockResolvedValueOnce(new Response(JSON.stringify({configured:null})))
 const api=createFeedbackClient(fetcher);const signal=new AbortController().signal
 expect(await api.config('t','c',signal)).toEqual({repository:'pai/pharos',revision:'v1',reviewRequired:true})
 expect(await api.config('t','c',signal)).toBeNull()
})
