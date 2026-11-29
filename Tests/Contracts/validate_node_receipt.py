#!/usr/bin/env python3
"""Positive and negative examples for Node-local recovery operations."""
import json,sys
from jsonschema import Draft202012Validator
from referencing import Registry,Resource

doc=json.load(open(sys.argv[1],encoding='utf-8'))
reg=Registry().with_resource('urn:pharos:node',Resource.from_contents({'$schema':'https://json-schema.org/draft/2020-12/schema',**doc}))
def check(name,value,valid):
 errors=list(Draft202012Validator({'$ref':'urn:pharos:node#/components/schemas/'+name},registry=reg).iter_errors(value))
 assert (not errors)==valid,(name,value,[e.message for e in errors])
base={'sessionId':'s','requestId':'r','state':'not_found','turn':None}
for state in ['accepted','running','terminal','uncertain','not_found']: check('NodeRequestReceipt',{**base,'state':state},True)
check('NodeRequestReceipt',{**base,'state':'invented'},False)
turn={'turnId':'t','sessionId':'s','turnNumber':1,'status':'completed','createdAt':'now'}
check('NodeRequestReceipt',{**base,'state':'terminal','turn':turn},True)
check('NodeRequestReceipt',{**base,'turn':turn},False)
check('NodeRequestReceipt',{**base,'state':'terminal','turn':{**turn,'status':'interrupted'}},False)
check('NodeReceiptTurnPart',{'type':'text','text':'hello'},True)
check('NodeReceiptTurnPart',{'type':'toolCall','callId':'c','name':'n','status':'running'},True)
check('NodeReceiptTurnPart',{'type':'toolCall','callId':'c','status':'running'},False)
check('NodeReceiptTurnPart',{'type':'step','step':-1},False)
hitl={'sessionId':'s','kind':'approval','interactionId':'a','operationId':'o','status':'pending'}
for status in ['rejected','pending','applying','sentUnconfirmed','acknowledged','withdrawn','uncertain']: check('NodeHitlOperationReceipt',{**hitl,'status':status},True)
check('NodeHitlOperationReceipt',{**hitl,'kind':'other'},False)
check('NodeHitlOperationReceipt',{**hitl,'status':'sent'},False)
path='/api/v1/sessions/{sessionId}/interrupt-request'
schema=doc['paths'][path]['post']['requestBody']['content']['application/json']['schema']
v=Draft202012Validator(schema)
assert v.is_valid({'requestId':'r'}) and not v.is_valid({'requestId':''}) and not v.is_valid({'requestId':'r','extra':True})
print('Node recovery schema examples passed')
