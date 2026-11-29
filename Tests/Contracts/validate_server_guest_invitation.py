#!/usr/bin/env python3
import json,sys
from jsonschema import Draft202012Validator
from referencing import Registry,Resource
D=json.load(open(sys.argv[1],encoding='utf-8')); R=Registry().with_resource('urn:pharos:server',Resource.from_contents({'$schema':'https://json-schema.org/draft/2020-12/schema',**D}))
def check(n,v,valid):
 e=list(Draft202012Validator({'$ref':'urn:pharos:server#/components/schemas/'+n},registry=R).iter_errors(v)); assert (not e)==valid,(n,v,[x.message for x in e])
base={'homeTenantId':'home','read':True,'post':False,'expiresAt':42,'historyMode':'all'}
for kind,field in [('Agent','agentId'),('Human','principalId')]:
 n='Server'+kind+'GuestInviteBody'; value={**base,field:'p'}; check(n,value,True); check(n,{**value,'read':False},False); check(n,{**value,'historyMode':'future'},False); check(n,{**value,'extra':1},False)
invite={'id':'i','channelId':'c','homeTenantId':'h','agentId':'a','ownerPrincipalId':'p','read':True,'post':False,'expiresAt':1,'historyMode':'all','status':'pending'}
check('ServerAgentGuestInvitation',invite,True)
check('ServerAgentGuestInvitation',{**invite,'status':'invalid'},False)
grant={**invite,'invitationId':'i','epoch':1,'status':'active'}
check('ServerAgentGuestGrant',grant,True)
check('ServerAgentGuestGrant',{**grant,'status':'pending'},False)
check('ServerGuestRevokeGrant',{'epoch':1},True)
check('ServerGuestRevokeGrant',{'epoch':0},False)
print('Guest invitation/grant examples passed')
