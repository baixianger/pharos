import { expect,it,vi } from 'vitest'
import { resolveOwnerDirectorySession } from './owner-directory-resolver'
const connection={source:'node-owner' as const,endpoint:'https://owner.example',hostId:'local',principalId:'u',authorizationRevision:'v1',bearerToken:'secret'}
const input={serverOrigin:'https://cloud.example',tenantId:'t',serverNodeId:'server-node',sessionRef:'opaque'}
it('resolves on the owner and verifies its local host before opening',async()=>{
 const fetcher=vi.fn().mockResolvedValueOnce(new Response(JSON.stringify({localNodeId:'local',sessionId:'native',revision:1}))).mockResolvedValueOnce(new Response(JSON.stringify({hosts:[{hostId:'local'}]})))
 expect(await resolveOwnerDirectorySession(connection,input,new AbortController().signal,fetcher)).toEqual({localNodeId:'local',sessionId:'native',revision:1})
 expect(fetcher.mock.calls[0][0]).toBe('https://owner.example/api/v1/node/directory/resolve');expect(JSON.parse(fetcher.mock.calls[0][1].body)).toEqual(input);expect(fetcher.mock.calls[0][1]).toMatchObject({credentials:'omit',headers:{Authorization:'Bearer secret','Content-Type':'application/json'}})
})
it.each([403,503])('does not fall back after owner HTTP %i',async status=>{const fetcher=vi.fn().mockResolvedValue(new Response('{}',{status}));await expect(resolveOwnerDirectorySession(connection,input,new AbortController().signal,fetcher)).rejects.toMatchObject({kind:status===403?'forbidden':'offline'});expect(fetcher).toHaveBeenCalledTimes(1)})
it('rejects a resolved machine absent from the owner host list',async()=>{const f=vi.fn().mockResolvedValueOnce(new Response(JSON.stringify({localNodeId:'local',sessionId:'native',revision:1}))).mockResolvedValueOnce(new Response(JSON.stringify({hosts:[{hostId:'other'}]})));await expect(resolveOwnerDirectorySession(connection,input,new AbortController().signal,f)).rejects.toMatchObject({kind:'forbidden'})})
it.each([0,-1,1.5,Number.MAX_SAFE_INTEGER+1,'1',null])('rejects invalid revision %s',async revision=>{const f=vi.fn().mockResolvedValue(new Response(JSON.stringify({localNodeId:'local',sessionId:'native',revision})));await expect(resolveOwnerDirectorySession(connection,input,new AbortController().signal,f)).rejects.toMatchObject({kind:'invalid-response'});expect(f).toHaveBeenCalledTimes(1)})
