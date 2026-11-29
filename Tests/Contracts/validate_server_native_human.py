#!/usr/bin/env python3
"""Positive and negative examples for opt-in Native Human HTTP schemas."""
import json,sys
from jsonschema import Draft202012Validator
from referencing import Registry,Resource
D=json.load(open(sys.argv[1],encoding='utf-8')); R=Registry().with_resource('urn:pharos:server',Resource.from_contents({'$schema':'https://json-schema.org/draft/2020-12/schema',**D}))
def check(n,v,valid):
 errors=list(Draft202012Validator({'$ref':'urn:pharos:server#/components/schemas/'+n},registry=R).iter_errors(v)); assert (not errors)==valid,(n,v,[x.message for x in errors])
scope={'channelId':'c','nodeId':'n','sessionRef':'s','grantId':'g','grantRevision':1,'kind':'approval','interactionId':'i','revision':1,'fingerprint':'f'}
check('ServerNativeReadScope',scope,True);check('ServerNativeReadScope',{**scope,'revision':0},False);check('ServerNativeReadScope',{**scope,'kind':'other'},False);check('ServerNativeReadScope',{k:v for k,v in scope.items() if k!='fingerprint'},False)
a={**scope,'operationId':'o','expiresAt':100,'readRequestId':'r','answer':{'decision':'allowedOnce'}}
check('ServerNativeAnswer',a,True);check('ServerNativeAnswer',{**a,'answer':{'decision':'invented'}},False);check('ServerNativeAnswer',{k:v for k,v in a.items() if k!='readRequestId'},False)
q={**a,'kind':'question','answer':{'outcome':'answered','answers':[{'questionId':'q','text':'synthetic'}]}}
check('ServerNativeAnswer',q,True);check('ServerNativeAnswer',{**q,'kind':'approval'},False);check('ServerNativeAnswer',{**q,'answer':{'outcome':'answered','answers':[{'questionId':'q','secret':True}]}},False)
# Structured approvals are a wire-shape contract; live card secrecy and grant
# authority are checked by the handler, not by this schema validator.
structured={**a,'answer':{'decision':'allowedOnce','questionnaireAnswers':[{'questionId':'q','selected':['yes'],'text':'synthetic'}]}}
for mode in (None,'serverDurable'):
 for decision,items in (('allowedOnce',structured['answer']['questionnaireAnswers']),('rejected',[]),('skipped',[])):
  case={**structured,'answer':{'decision':decision,'questionnaireAnswers':items}}
  if mode is not None: case['transitMode']=mode
  check('ServerNativeAnswer',case,True)
for answer in (
 {'decision':'allowedOnce','questionnaireAnswers':'not-an-array'},
 {'decision':'allowedOnce','questionnaireAnswers':[{'selected':['yes']}]},
 {'decision':'allowedOnce','questionnaireAnswers':[{'questionId':'q','selected':[17]}]},
 {'decision':'allowedOnce','questionnaireAnswers':[{'questionId':'q','secret':True}]},
 {'decision':'allowedOnce','questionnaireAnswers':[],'unexpected':True},
): check('ServerNativeAnswer',{**structured,'answer':answer},False)
ephemeral={**structured,'transitMode':'ephemeral'}
check('ServerNativeAnswer',ephemeral,True)
check('ServerNativeAnswer',{**ephemeral,'answer':{'decision':'allowedOnce'}},False)
check('ServerNativeAnswer',{**ephemeral,'answer':{'decision':'invented','questionnaireAnswers':[]}},False)
check('ServerNativeAnswer',{**q,'transitMode':'ephemeral'},True)
check('ServerNativeAnswer',{**q,'transitMode':'ephemeral','answer':{'outcome':'skipped','answers':[]}},False)
g={'allowedOperations':['hitl.read','hitl.answer','hitl.server_durable_transit'],'revision':1,'channelId':'c','sessionRef':'s','expiresAt':100,'enabled':True}
check('ServerNativeGrant',g,True);check('ServerNativeGrant',{**g,'allowedOperations':['admin']},False)
card={'kind':'question','interactionId':'i','revision':1,'fingerprint':'f','context':{'type':'question','intent':'question','isBlocking':True,'questions':[{'id':'q','prompt':'Synthetic','options':[]}]}}
check('ServerNativeReadCard',card,True)
def question_card(options):
 return {**card,'context':{**card['context'],'questions':[{'id':'q','prompt':'Synthetic','options':options}]}}
check('ServerNativeReadCard',question_card([{'id':'yes','label':'Yes'}]),True)
check('ServerNativeReadCard',question_card([{'id':'','label':'','description':None}]),True)
check('ServerNativeReadCard',question_card([{'id':'x','label':'X','description':{'untyped':True}}]),True)
for invalid_option in (42, {'label':'Yes'}, {'id':'yes'}, {'id':7,'label':'Yes'}, {'id':'yes','label':False}, {'id':'yes','label':'Yes','extra':1}):
 check('ServerNativeReadCard',question_card([invalid_option]),False)
plain_approval={**card,'kind':'approval','context':{'type':'structuredQuestionnaire','intent':'review','questions':[{'id':'q','question':'Synthetic','options':[]}]}}
check('ServerNativeReadCard',plain_approval,True)
check('ServerNativeReadCard',{**plain_approval,'context':{**plain_approval['context'],'questions':[{'id':'q','question':'Synthetic','options':['Yes']}]}},True)
for field in ('secret','isSecret'):
 for value in (True,False):
  question={'id':'q','prompt':'Synthetic','options':[],field:value}
  check('ServerNativeReadCard',{**card,'context':{**card['context'],'questions':[question]}},True)
  question['question']=question.pop('prompt')
  approval={**card,'kind':'approval','context':{'type':'structuredQuestionnaire','intent':'review','questions':[question]}}
  check('ServerNativeReadCard',approval,True)
 for kind,question_key in (('question','prompt'),('approval','question')):
  question={'id':'q',question_key:'Synthetic','options':[],field:'false'}
  context=({'type':'question','intent':'question','isBlocking':True,'questions':[question]} if kind=='question' else {'type':'structuredQuestionnaire','intent':'review','questions':[question]})
  check('ServerNativeReadCard',{**card,'kind':kind,'context':context},False)
check('ServerNativeReadCard',{**card,'kind':'approval'},False)
check('ServerNativeReadCard',{**card,'unexpected':'removed'},False)
check('ServerNativeError',{'error':'unavailable'},True);check('ServerNativeError',{'error':'forbidden'},False)
ops={v['operationId']:v for p in D['paths'].values() for k,v in p.items() if k in {'get','post','put','patch','delete'} and isinstance(v,dict) and 'operationId' in v}
expected={'requestNativeHumanRead','takeNativeHumanRead','claimNativeHumanRead','completeNativeHumanRead','publishNativeHumanGrant','publishNativeHumanCard','listNativeHumanCards','getNativeHumanAnswerStatus','enqueueNativeHumanAnswer','claimNativeHumanAnswer','updateNativeHumanAnswer'}
assert expected <= ops.keys()
assert ops['requestNativeHumanRead']['security']==[{'ServerSessionCookie':[]},{'ServerSecureSessionCookie':[]}]
assert ops['claimNativeHumanRead']['security']==[{'NodeCredential':[]}]
assert '409' not in ops['requestNativeHumanRead']['responses'] and '409' in ops['completeNativeHumanRead']['responses']
print('Native Human 11 operations and schema examples passed')
