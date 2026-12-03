import { describe, expect, it, vi } from 'vitest'
import { createSuperAgentClient, DeskError } from './superagent-desk'
const ok = (value: unknown) => new Response(JSON.stringify(value), { status: 200, headers: {'Content-Type':'application/json'} })
describe('SuperAgent wire', () => {
  it('keeps private sends private and uses a request key without self-reported identity', async () => {
    const fetcher = vi.fn().mockResolvedValue(ok({messageId:'m',runId:'r',status:'accepted'}))
    await createSuperAgentClient(fetcher).send('t','c','hello','key',undefined,new AbortController().signal)
    const [url, options] = fetcher.mock.calls[0]
    expect(url).toBe('/api/v1/tenants/t/channels/c/superagent/messages')
    expect(JSON.parse(options.body)).toEqual({body:'hello'})
    expect(options.headers['Idempotency-Key']).toBe('key')
    expect(options.credentials).toBe('include')
  })
  it('reports lost POST receipt as uncertain and recovers by GET without resending', async () => {
    const fetcher=vi.fn().mockRejectedValueOnce(new TypeError('network')).mockResolvedValueOnce(ok({messageId:'m',runId:'r',status:'running',blockedReason:null}))
    const client=createSuperAgentClient(fetcher); const signal=new AbortController().signal
    await expect(client.send('t','c','hello','key',undefined,signal)).rejects.toMatchObject({uncertain:true})
    expect(await client.recover('t','c','key',signal)).toEqual({messageId:'m',runId:'r',status:'running',blockedReason:null})
    expect(fetcher.mock.calls[1][0]).toContain('/requests/key')
    expect(fetcher.mock.calls[1][1].method).toBe('GET')
    expect(fetcher).toHaveBeenCalledTimes(2)
  })
  it('passes pagination cursor and rejects invalid status', async () => {
    const fetcher=vi.fn().mockResolvedValueOnce(ok({messages:[],previousCursor:null})).mockResolvedValueOnce(ok({runId:'r',status:'invented'}))
    const client=createSuperAgentClient(fetcher); const signal=new AbortController().signal
    await client.messages('t','c','12',signal)
    expect(fetcher.mock.calls[0][0]).toContain('window=latest&limit=50&before=12')
    await expect(client.run('t','c','r',signal)).rejects.toBeInstanceOf(DeskError)
  })
})

it('distinguishes a definite admission refusal from an ambiguous failure', async () => {
  const fetcher = vi.fn().mockResolvedValueOnce(Response.json({error:{code:'notAccepted'}},{status:503}))
    .mockResolvedValueOnce(Response.json({error:{code:'unavailable'}},{status:503}))
  const client = createSuperAgentClient(fetcher); const signal = new AbortController().signal
  await expect(client.send('t','c','draft','first',undefined,signal)).rejects.toMatchObject({status:503,uncertain:false})
  await expect(client.send('t','c','draft','second',undefined,signal)).rejects.toMatchObject({status:503,uncertain:true})
})
