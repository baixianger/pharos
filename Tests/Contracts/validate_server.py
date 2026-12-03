"""Validate the generated Server subset and negative JSON Schema examples."""
import json
from pathlib import Path
from jsonschema import Draft202012Validator
from openapi_spec_validator import validate_spec

root = Path(__file__).resolve().parents[2]
doc = json.loads((root / 'contracts/openapi/server.json').read_text())
validate_spec(doc)

def check(label, schema, good, bad):
    validator = Draft202012Validator(dict(schema, components=doc['components']))
    for value in good:
        validator.validate(value)
    for value in bad:
        assert not validator.is_valid(value), (label, value)
    print(f'{label}: {len(good)} accepted, {len(bad)} rejected')

def component(name, good, bad):
    check(name, {'$ref': '#/components/schemas/' + name}, good, bad)

component('ServerPrincipal', [{'id':'p'}], [{}, {'id': 1}])
component('ServerTenantList', [{'tenants':[{'tenantId':'t','orgId':'o'}]}], [{'tenants':[{'tenantId':'t'}]}, {'tenants':{}}])
component('TenantProjectList', [{'projects':[{'projectId':'p','name':'n','locations':[]}]}], [{'projects':[{'projectId':'p'}]}, {'projects':None}])
component('CreateTenantProject', [{'name':'n','location':{'hostId':'h','path':'/x'}}], [{'name':'n'}, {'name':'n','location':{'hostId':'h','path':'/x'},'extra':1}, {'name':'n','location':{'hostId':'h','path':'/x','extra':1}}])
component('NodeChallenge', [{'challengeId':'c','nonce':'n','expiresAt':123}], [{'challengeId':'c','nonce':'n'}, {'challengeId':'c','nonce':'n','expiresAt':'123'}])
component('NodeStatus', [{'nodeId':'n','localNodeId':'l','status':'active'}], [{'nodeId':'n','localNodeId':'l','status':'offline'}, {'nodeId':'n'}])
component('NodeEnrollResponse', [{'nodeId':'n','credential':'secret'}], [{'nodeId':'n'}, {'nodeId':1,'credential':'x'}])
component('NodeRevokeResponse', [{'revoked':True}], [{'revoked':False}, {}])
proof = {'version':1,'serverOrigin':'https://example.test','tenant':'t','principal':'p','challengeId':'c','nonce':'n','expiresAt':1,'localNodeId':'l','publicKey':'k'}
component('NodeEnrollRequest', [{'proof':proof,'signature':'s'}], [{'proof':proof}, {'proof':proof,'signature':'s','extra':True}, {'proof':dict(proof, version=2),'signature':'s'}])
path = '/api/v1/tenants/{tenantId}/nodes/challenges'
check('Node challenge 403', doc['paths'][path]['post']['responses']['403']['content']['application/json']['schema'], [{'error':{'code':'forbidden','message':'Access denied'},'contractsVersion':'0.2.0'}], [{'error':{'code':'unauthorized','message':'x'},'contractsVersion':'0.2.0'}, {'error':{'code':'forbidden'}}])
check('Node challenge body', doc['paths'][path]['post']['requestBody']['content']['application/json']['schema'], [{}], [{'unexpected':1}, [], None])
print('OpenAPI 3.1 specification valid; schema examples exercised against generated snapshot')
actor = {'kind':'agent','actorId':'a','ownerPrincipalId':'p','sessionRef':None}
component('HostedActor', [actor, dict(actor, kind='user', sessionRef='s')], [{k:v for k,v in actor.items() if k != 'sessionRef'}, dict(actor, kind='node'), dict(actor, sessionRef=1)])
component('HostedMember', [dict(actor, role='owner'), dict(actor, role='member'), dict(actor, role='reviewer')], [dict(actor, role='admin'), actor])
component('HostedMemberRequest', [{'role':'member'}, {'role':'reviewer','extra':True}], [{}, {'role':'owner'}, {'role':None}])
local_author = dict(actor, origin='local', homeTenantId=None)
guest_author = dict(actor, origin='guest', homeTenantId='home-tenant', sessionRef=None)
message = {'id':'m','threadId':'t','author':local_author,'body':'hi','replyToMessageId':None,'createdAtMs':None}
component('HostedMessageList',
          [{'messages':[message]}, {'messages':[dict(message, author=guest_author, replyToMessageId='previous-message', createdAtMs=123)]}],
          [{'messages':[dict(message, author={k:v for k,v in local_author.items() if k != 'origin'})]},
           {'messages':[dict(message, author={k:v for k,v in local_author.items() if k != 'homeTenantId'})]},
           {'messages':[dict(message, author=dict(local_author, origin=1))]},
           {'messages':[dict(message, author=dict(guest_author, homeTenantId=7))]},
           {'messages':[dict(message, author=dict(local_author, homeTenantId='home-tenant'))]},
           {'messages':[dict(message, author=dict(guest_author, sessionRef='local-session'))]},
           {'messages':[dict(message, author=dict(local_author, sessionRef=3))]},
           {'messages':[{k:v for k,v in message.items() if k != 'replyToMessageId'}]},
           {'messages':[{k:v for k,v in message.items() if k != 'createdAtMs'}]},
           {'messages':[dict(message, replyToMessageId=1)]},
           {'messages':[dict(message, createdAtMs='123')]},
           {'messages':[{'body':'hi'}]}])
component('HostedMessageRequest', [{'body':'hi'}, {'body':'hi','replyToMessageId':None}, {'body':'hi','replyToMessageId':'previous-message'}], [{}, {'body':None}, {'body':'hi','extra':1}, {'body':'hi','replyToMessageId':1}])
base = '/api/v1/tenants/{tenantId}'
for suffix in ['/channels/{channelId}/members/{principalId}', '/channels/{channelId}/agents/{agentId}']:
    op = doc['paths'][base + suffix]['put']
    assert all('ServerAgentBearer' not in item for item in op['security'])
    assert op['x-pharos-schema-status'] == 'complete'
for method in ['get', 'post']:
    op = doc['paths'][base + '/threads/{threadId}/messages'][method]
    assert {'ServerAgentBearer': []} in op['security']
    assert op['x-pharos-schema-status'] == 'complete'
assert doc['x-pharos-coverage'] == 'partial'
print('Membership rejects Agent authentication; message operations advertise Agent capability boundaries; coverage remains partial')
agent = {'id':'a','name':'n','ownerPrincipalId':'p','providerType':None,'sessionRef':None,'expiresAt':2000000000,'revoked':False,'capabilities':['channel.read']}
component('ServerAgentMetadata', [agent], [dict(agent, membershipInstance='hidden'), {k:v for k,v in agent.items() if k != 'sessionRef'}, dict(agent, revoked='false'), dict(agent, capabilities=['human.approve'])])
component('ServerAgentCreate', [{'name':'n','expiresAt':2000000000,'capabilities':['channel.read']}, {'name':'n','providerType':'codex','sessionRef':'s','expiresAt':2000000000,'capabilities':['channel.post','task.create']}], [{'name':'n','expiresAt':2000000000,'capabilities':['human.approve']}, {'name':'n','expiresAt':2000000000,'capabilities':['channel.read','channel.read']}, {'name':'n','expiresAt':2000000000,'capabilities':[]}, {'name':'n','expiresAt':2000000000,'capabilities':['channel.read'],'ownerPrincipalId':'forged'}, {'name':'n','expiresAt':2000000000,'capabilities':['channel.read'],'sessionRef':'s'}, {'name':'n','expiresAt':2000000000,'capabilities':['channel.read'],'providerType':None,'sessionRef':'s'}])
component('ServerAgentCreated', [{'agent':agent,'token':'pha1_secret'}], [{'agent':agent}, {'agent':agent,'token':'phn1_node'}])
component('ServerAgentRevoked', [{'revoked':True}], [{'revoked':False}, {}])
registry = doc['paths'][base + '/agents']
assert registry['post']['responses']['201']['content']['application/json']['schema']['$ref'].endswith('/ServerAgentCreated')
assert all(code in registry['post']['responses'] for code in ('400','401','403','413','415','503'))
for op in [registry['get'], registry['post'], doc['paths'][base + '/agents/{agentId}/revoke']['post']]:
    assert op['security'] == [{'ServerSessionCookie':[]}, {'ServerSecureSessionCookie':[]}]
    assert op['x-pharos-schema-status'] == 'incomplete'
print('Registry operations require cookie sessions; 413/415 and one-time credential represented')
all_agent_caps = ['channel.read','channel.post','task.create','task.dispatch','review.request','feedback.submit']
component('ServerAgentMetadata', [dict(agent, capabilities=all_agent_caps)], [dict(agent, capabilities=all_agent_caps + ['human.approve'])])
component('ServerAgentCreate', [{'name':'n','expiresAt':2000000000,'capabilities':['feedback.submit']}, {'name':'n','expiresAt':2000000000,'capabilities':all_agent_caps}], [{'name':'n','expiresAt':2000000000,'capabilities':['feedback.submit','feedback.submit']}, {'name':'n','expiresAt':2000000000,'capabilities':['feedback.delete']}])
