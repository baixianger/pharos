#!/usr/bin/env python3
"""Positive/negative schema examples for private security release reviews."""
import json,sys
from jsonschema import Draft202012Validator
from referencing import Registry,Resource
D=json.load(open(sys.argv[1],encoding='utf-8'));R=Registry().with_resource('urn:pharos:server',Resource.from_contents({'$schema':'https://json-schema.org/draft/2020-12/schema',**D}))
def check(n,v,valid):
 e=list(Draft202012Validator({'$ref':'urn:pharos:server#/components/schemas/'+n},registry=R).iter_errors(v));assert (not e)==valid,(n,v,[x.message for x in e])
check('ServerSecurityReleaseRequest',{'reviewThreadId':'t'},True)
check('ServerSecurityReleaseRequest',{'reviewThreadId':'t','previousRequestId':None},True)
check('ServerSecurityReleaseRequest',{'reviewThreadId':'t','extra':1},False)
b={'revision':1,'payloadHash':'h','sourceRevision':'v','answer':{'optionId':'publish'}}
check('ServerSecurityReleaseDecision',b,True)
check('ServerSecurityReleaseDecision',{**b,'answer':{'optionId':'keep_private','text':None}},True)
check('ServerSecurityReleaseDecision',{**b,'answer':{'optionId':'publish','text':'x'}},False)
check('ServerSecurityReleaseDecision',{**b,'answer':{'optionId':'other'}},False)
check('ServerSecurityReleaseDecision',{k:v for k,v in b.items() if k!='payloadHash'},False)
ops={v['operationId']:v for p in D['paths'].values() for k,v in p.items() if k in {'get','post','put','patch','delete'} and isinstance(v,dict) and 'operationId' in v}
assert {'requestFeedbackSecurityRelease','getFeedbackSecurityReview','confirmFeedbackSecurityReviewView','decideFeedbackSecurityReview'} <= ops.keys()
assert ops['decideFeedbackSecurityReview']['responses']['403']['content']['application/json']['schema']['properties']['error']['properties']['code']['enum']==['forbidden','reviewRequired']
print('Security release four operations and schema examples passed')
