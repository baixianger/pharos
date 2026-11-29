#!/usr/bin/env python3
"""Positive and negative examples for Node directory resolution draft."""
import json,sys
from jsonschema import Draft202012Validator
from referencing import Registry,Resource
D=json.load(open(sys.argv[1],encoding='utf-8'));R=Registry().with_resource('urn:pharos:node',Resource.from_contents({'$schema':'https://json-schema.org/draft/2020-12/schema',**D}))
def check(n,v,valid):
 errors=list(Draft202012Validator({'$ref':'urn:pharos:node#/components/schemas/'+n},registry=R).iter_errors(v));assert (not errors)==valid,(n,v,[e.message for e in errors])
req={'serverOrigin':'https://fixture.test','tenantId':'t','serverNodeId':'n','sessionRef':'s'}
check('NodeDirectoryResolveRequest',req,True);check('NodeDirectoryResolveRequest',{**req,'extra':1},False);check('NodeDirectoryResolveRequest',{**req,'sessionRef':''},False);check('NodeDirectoryResolveRequest',{k:v for k,v in req.items() if k!='serverNodeId'},False)
r={'localNodeId':'local','sessionId':'session','revision':1}
check('NodeDirectoryResolveResponse',r,True);check('NodeDirectoryResolveResponse',{**r,'revision':9007199254740991},True)
for revision in [0,9007199254740992,'1']:check('NodeDirectoryResolveResponse',{**r,'revision':revision},False)
op=D['paths']['/api/v1/node/directory/resolve']['post'];assert op['security']==[{'PharosOwnerBearer':[]}]
print('Node directory resolution draft examples passed')
