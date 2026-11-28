import { expect, it, vi } from 'vitest'
import { createHostedDirectoryClient } from './hosted-directory'
it('reads only the authorized tenant directory and rejects malformed or unexpected state',async()=>{
 const fetcher=vi.fn().mockResolvedValueOnce(new Response(JSON.stringify({nodes:[{nodeId:'n',displayName:'Mac',ownerPrincipalId:'u',presence:'unknown',lastSeenAt:null,secret:'discard'}]}))).mockResolvedValueOnce(new Response(JSON.stringify({sessions:[{sessionRef:'opaque',nodeId:'n',name:'Work',providerType:null,projectRef:null,ownerPrincipalId:'u',channelIds:['c'],presence:'stale',lastSeenAt:42,token:'discard'}]}))).mockResolvedValueOnce(new Response(JSON.stringify({nodes:[{nodeId:'n',displayName:'Mac',ownerPrincipalId:'u',presence:'online',lastSeenAt:null}]})))
 const api=createHostedDirectoryClient(fetcher);const signal=new AbortController().signal
 expect(await api.nodes('tenant',signal)).toEqual([{nodeId:'n',displayName:'Mac',ownerPrincipalId:'u',presence:'unknown',lastSeenAt:null}])
 expect(await api.sessions('tenant',signal)).toEqual([{sessionRef:'opaque',nodeId:'n',name:'Work',providerType:null,projectRef:null,ownerPrincipalId:'u',channelIds:['c'],presence:'stale',lastSeenAt:42}])
 expect(fetcher.mock.calls[0][0]).toBe('/api/v1/tenants/tenant/nodes');expect(fetcher.mock.calls[0][1].credentials).toBe('include')
 await expect(api.nodes('tenant',signal)).rejects.toThrow('Directory unavailable')
})
it('does not turn a forbidden response into an empty directory',async()=>{
 const api=createHostedDirectoryClient(vi.fn().mockResolvedValue(new Response('{}',{status:403})))
 await expect(api.sessions('t',new AbortController().signal)).rejects.toMatchObject({status:403})
})
