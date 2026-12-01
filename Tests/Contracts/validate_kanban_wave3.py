"""Compare published JSON Schema with real Rust and configured web-router samples."""
import copy
import json
import os
from pathlib import Path
from jsonschema import Draft202012Validator
from jsonschema.exceptions import ValidationError
from openapi_spec_validator import validate_spec
from kanban_bindings import captured_exchanges, validate_bindings

root = Path(__file__).resolve().parents[2]
doc = json.loads((root / 'contracts/openapi/current.json').read_text())
protected = json.loads((root / 'contracts/openapi/protected.json').read_text())
validate_spec(doc)
validate_spec(protected)
exchanges = captured_exchanges()
print('Validated', validate_bindings(doc, exchanges), 'operation/status-bound HTTP exchanges')
for method, status, wrong in [('get', '401', 'ChannelKanbanCard'), ('post', '200', 'ChannelKanbanUnauthorized')]:
    mutated = copy.deepcopy(doc)
    mutated['paths']['/api/v1/channels/{channelId}/kanban'][method]['responses'][status]['content']['application/json']['schema']['$ref'] = '#/components/schemas/' + wrong
    try:
        validate_bindings(mutated, exchanges)
    except ValidationError:
        print(f'Negative control rejected: {method.upper()} {status} response ref')
    else:
        raise AssertionError(f'{method} {status} incorrect response schema was accepted')
def validator(name):
    return Draft202012Validator({'$ref': '#/components/schemas/' + name, 'components': doc['components']})

boundary = json.loads(Path(os.environ['PHAROS_KANBAN_BOUNDARY_SAMPLES']).read_text())
assert len(boundary) >= 60
for sample in boundary:
    assert validator(sample['schema']).is_valid(sample['body']) == sample['accepted'], sample
print('Python JSON Schema matched', len(boundary), 'real Rust boundary results')
auth = json.loads(Path(os.environ['PHAROS_KANBAN_AUTH_SAMPLES']).read_text())
for sample in auth:
    validator(sample['schema']).validate(sample['body'])
print('Validated', len(auth), 'configured and token-free Pharos daemon responses')
path = '/api/v1/channels/{channelId}/kanban'
for item_path, method in [(path, 'get'), (path, 'post'), (path + '/{cardId}', 'patch'), (path + '/{cardId}', 'delete')]:
    op = doc['paths'][item_path][method]
    assert op['security'] == []
    assert protected['paths'][item_path][method]['security'] == [{'PharosOwnerBearer': []}, {'PharosOwnerQueryToken': []}]
    assert op['x-pharos-auth-profiles']['api_router']['security'] == []
    assert len(op['x-pharos-auth-profiles']['pharos_daemon_with_token']['security']) == 2
codes = {400:'invalidRequest', 403:'forbiddenAdminAction', 404:'conversationNotFound', 500:'backendError', 502:'operationFailed'}
for code, error in codes.items():
    schema = doc['paths'][path]['get']['responses'][str(code)]['content']['application/json']['schema']['$ref'].split('/')[-1]
    sample = {'contractsVersion':'x', 'error':{'code':error,'message':'example'}}
    validator(schema).validate(sample)
    other = copy.deepcopy(sample); other['error']['code'] = 'forbiddenAdminAction' if code != 403 else 'invalidRequest'
    assert not validator(schema).is_valid(other), (code,other)
print('Status-specific error schemas rejected cross-status codes; protected default and deployment profiles verified')
assert validator('ChannelKanbanNotFound').is_valid({'contractsVersion':'x','error':{'code':'sessionNotFound','id':'card'}})
wire = json.loads(Path(os.environ['PHAROS_KANBAN_CONTRACT_SAMPLES']).read_text())
by_code = {'invalidRequest': 'ChannelKanbanInvalidRequest', 'forbiddenAdminAction': 'ChannelKanbanForbidden',
           'conversationNotFound': 'ChannelKanbanNotFound', 'sessionNotFound': 'ChannelKanbanNotFound',
           'unsupportedOperation': 'ChannelKanbanUnavailable', 'backendError': 'ChannelKanbanBackendError'}
errors = [sample['body'] for sample in wire if sample['schema'] == 'ChannelKanbanError']
for body in errors:
    validator(by_code[body['error']['code']]).validate(body)
assert len(errors) >= 6
print('Validated', len(errors), 'captured HTTP errors against status-specific schemas')
