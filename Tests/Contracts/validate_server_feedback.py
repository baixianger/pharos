#!/usr/bin/env python3
"""Exercise classified Feedback wire examples in generated Server contract."""
import json,sys
from jsonschema import Draft202012Validator
from referencing import Registry,Resource

doc=json.load(open(sys.argv[1],encoding='utf-8'))
reg=Registry().with_resource('urn:pharos:server',Resource.from_contents({'$schema':'https://json-schema.org/draft/2020-12/schema',**doc}))
def check(name,value,valid):
 errs=list(Draft202012Validator({'$ref':'urn:pharos:server#/components/schemas/'+name},registry=reg).iter_errors(value))
 assert (not errs)==valid,(name,value,[e.message for e in errs])
base={'title':'title','body':'synthetic','configRevision':'v1'}
for klass in ['public_feedback','private_security']: check('ServerFeedbackSubmit',{**base,'securityClass':klass},True)
check('ServerFeedbackSubmit',base,False)
check('ServerFeedbackSubmit',{**base,'securityClass':'other'},False)
check('ServerFeedbackSubmit',{**base,'securityClass':'public_feedback','destination':'other'},False)
check('ServerFeedbackConfirm',{'payloadHash':'abc','sourceRevision':'1'},True)
check('ServerFeedbackConfirm',{'payloadHash':'abc','sourceRevision':'1','extra':True},False)
receipt={'receipt':'r','status':'accepted','issue':None,'sourceThreadId':None}
check('ServerFeedbackReceipt',receipt,True)
check('ServerFeedbackReceipt',{**receipt,'status':'published','issue':{'number':1,'url':'https://example.test'}},True)
check('ServerFeedbackReceipt',{**receipt,'status':'success'},False)
for route in ['/feedback','/agent-feedback']:
 op=doc['paths']['/api/v1/tenants/{tenantId}/channels/{channelId}'+route]['post']
 assert '202' in op['responses'] and '200' not in op['responses']
print('Classified Feedback schema examples passed')
