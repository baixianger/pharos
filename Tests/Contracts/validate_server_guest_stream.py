#!/usr/bin/env python3
import json,sys
from jsonschema import Draft202012Validator
from referencing import Registry,Resource
D=json.load(open(sys.argv[1],encoding='utf-8')); R=Registry().with_resource('urn:pharos:server',Resource.from_contents({'$schema':'https://json-schema.org/draft/2020-12/schema',**D}))
def check(n,v,valid):
 e=list(Draft202012Validator({'$ref':'urn:pharos:server#/components/schemas/'+n},registry=R).iter_errors(v)); assert (not e)==valid,(n,v,[x.message for x in e])
msg={'id':'m','channelId':'c','threadId':None,'text':'x','replyTo':None,'authorKind':'unknown','authorHomeTenant':None,'authorAgentId':None,'authorPrincipalId':None}
check('ServerGuestMessage',msg,True); check('ServerGuestMessage',{k:v for k,v in msg.items() if k!='authorKind'},False)
check('ServerAgentGuestMessageBody',{'body':'x','replyTo':'m'},True); check('ServerAgentGuestMessageBody',{'body':'x','replyToMessageId':'m'},False)
check('ServerHumanGuestMessageBody',{'body':'x','replyToMessageId':'m'},True); check('ServerHumanGuestMessageBody',{'body':'x','replyTo':'m'},False)
check('ServerGuestThreadBody',{'title':'x'},True); check('ServerGuestThreadBody',{'title':'x','extra':1},False)
print('Guest stream schema examples passed')
