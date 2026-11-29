#!/usr/bin/env python3
"""Examples for explicitly published Server directory metadata."""
import json,sys
from jsonschema import Draft202012Validator
from referencing import Registry,Resource
D=json.load(open(sys.argv[1],encoding='utf-8'));R=Registry().with_resource('urn:pharos:server',Resource.from_contents({'$schema':'https://json-schema.org/draft/2020-12/schema',**D}))
def check(n,v,valid):
 e=list(Draft202012Validator({'$ref':'urn:pharos:server#/components/schemas/'+n},registry=R).iter_errors(v));assert (not e)==valid,(n,v,[x.message for x in e])
check('ServerDirectoryPresenceInput',{'displayName':'Mac'},True)
check('ServerDirectoryPresenceInput',{'displayName':'Mac','extra':1},False)
x={'name':'Session','providerType':None,'projectRef':None,'channelIds':['c1']}
check('ServerDirectorySessionInput',x,True)
check('ServerDirectorySessionInput',{k:v for k,v in x.items() if k!='providerType'},False)
check('ServerDirectorySessionInput',{**x,'channelIds':['c1','c1']},False)
check('ServerDirectorySessionInput',{**x,'channelIds':['bad/path']},False)
check('ServerDirectorySessionInput',{**x,'extra':1},False)
node={'nodeId':'n','displayName':'Mac','ownerPrincipalId':'p','presence':'recent','lastSeenAt':1}
check('ServerDirectoryNode',node,True);check('ServerDirectoryNode',{**node,'presence':'online'},False)
session={'sessionRef':'s','nodeId':'n','name':'Session','providerType':None,'projectRef':None,'ownerPrincipalId':'p','channelIds':[],'presence':'unknown','lastSeenAt':None}
check('ServerDirectorySession',session,True)
ops={v['operationId']:v for p in D['paths'].values() for k,v in p.items() if k in {'get','post','put','patch','delete'} and isinstance(v,dict) and 'operationId' in v}
assert {'listServerDirectoryNodes','publishServerNodePresence','publishServerDirectorySession','removeServerDirectorySession','listServerDirectorySessions'} <= ops.keys()
assert ops['listServerDirectorySessions']['security']==[{'ServerSessionCookie':[]},{'ServerSecureSessionCookie':[]}]
assert ops['publishServerDirectorySession']['security']==[{'NodeCredential':[]}]
print('Directory five operations and schema examples passed')
