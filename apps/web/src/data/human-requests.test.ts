import { describe, expect, it, vi } from 'vitest'
import { createHumanRequestsClient } from './human-requests'
const row = { id:'r', channelId:'c', threadId:'t', kind:'choice', question:'Choose', options:[{id:'a',label:'A'}], eligible:'members', expiresAt:null, revision:1, state:'pending', delivery:null, sourceKind:'thread',sourceId:'t',sourceRevision:'1',sourceHash:'thread' }
describe('human request transport', () => {
  it('uses scoped paths and hides unknown and Node sources', async () => {
    const fetcher = vi.fn().mockResolvedValue(new Response(JSON.stringify({requests:[row,{...row,id:'n',sourceKind:'node'},{...row,id:'f',sourceKind:'feedback'}]})))
    expect(await createHumanRequestsClient(fetcher).list('tenant','c','t',new AbortController().signal)).toEqual([row,{...row,id:'n',sourceKind:'node'},{...row,id:'f',sourceKind:'feedback'}])
    expect(fetcher.mock.calls[0][0]).toBe('/api/v1/tenants/tenant/channels/c/human-requests?threadId=t')
  })
  it('sends exact revision and idempotency key', async () => {
    const answer={optionId:'a',text:null};const fetcher=vi.fn().mockResolvedValue(new Response(JSON.stringify({decision:{id:'d',requestId:'r',revision:1,answer,delivery:'pending'}})))
    expect(await createHumanRequestsClient(fetcher).decide('tenant','c','r',1,answer,'operation',new AbortController().signal)).toEqual({id:'d',delivery:'pending'})
    expect(fetcher.mock.calls[0][1]).toMatchObject({credentials:'include',headers:{'Content-Type':'application/json','Idempotency-Key':'operation'},body:JSON.stringify({revision:1,answer})})
  })
  it('rejects another channel', async () => {
    const client=createHumanRequestsClient(vi.fn().mockResolvedValue(new Response(JSON.stringify({requests:[{...row,channelId:'other'}]}))))
    await expect(client.list('tenant','c',undefined,new AbortController().signal)).rejects.toThrow()
  })
  it('rejects a feedback payload with a different hash or thread', async () => {
    const feedback={...row,sourceKind:'feedback',sourceId:'receipt',sourceRevision:'config',sourceHash:'a'.repeat(64)}
    const fetcher=vi.fn().mockResolvedValue(new Response(JSON.stringify({title:'Title',body:'Body',repository:'owner/repo',returnToThread:true,reviewThreadId:'t',sourceThreadId:'source',payloadHash:'b'.repeat(64),sourceRevision:'config'})))
    await expect(createHumanRequestsClient(fetcher).feedbackReview('tenant','c',feedback as never,new AbortController().signal)).rejects.toThrow()
  })

  it('confirms the exact viewed payload using POST', async () => {
    const feedback={...row,sourceKind:'feedback',sourceId:'receipt',sourceRevision:'config',sourceHash:'a'.repeat(64)}
    const fetcher=vi.fn().mockResolvedValue(new Response(JSON.stringify({ok:true})));await createHumanRequestsClient(fetcher).confirmFeedbackReview('tenant','c',feedback as never,new AbortController().signal)
    expect(fetcher.mock.calls[0][0]).toBe('/api/v1/tenants/tenant/channels/c/feedback/receipt/reviews/r/view');expect(fetcher.mock.calls[0][1]).toMatchObject({method:'POST',body:JSON.stringify({payloadHash:feedback.sourceHash,sourceRevision:'config'})})
  })

  it('accepts a review thread distinct from the return thread', async () => {
    const feedback={...row,sourceKind:'feedback',sourceId:'receipt',sourceRevision:'config',sourceHash:'a'.repeat(64)}
    const fetcher=vi.fn().mockResolvedValue(new Response(JSON.stringify({title:'Title',body:'Body',repository:'owner/repo',returnToThread:true,reviewThreadId:'t',sourceThreadId:'other',payloadHash:feedback.sourceHash,sourceRevision:'config'})))
    expect((await createHumanRequestsClient(fetcher).feedbackReview('tenant','c',feedback as never,new AbortController().signal)).sourceThreadId).toBe('other')
  })

})
