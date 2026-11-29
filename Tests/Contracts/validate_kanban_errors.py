"""Validate observed service and extractor responses against published operation/status/media schemas."""
import copy
import json
import os
from pathlib import Path
from jsonschema import Draft202012Validator
from jsonschema.exceptions import ValidationError

root = Path(__file__).resolve().parents[2]
doc = json.loads((root/'contracts/openapi/current.json').read_text())
samples = json.loads(Path(os.environ['PHAROS_KANBAN_ERROR_SAMPLES']).read_text())
assert len(samples) >= 58

def validate(document, cases):
    errors = []
    for case in cases:
        try:
            op = document['paths'][case['pathTemplate']][case['method']]
            content = op['responses'][str(case['status'])]['content'][case['responseContentType']]
            schema = {'allOf':[content['schema']], 'components': document['components']}
            value = case.get('responseBody')
            if 'responseText' in case:
                value = json.loads(case['responseText']) if case['responseContentType']=='application/json' else case['responseText']
            Draft202012Validator(schema).validate(value)
        except (KeyError, ValidationError, json.JSONDecodeError) as error:
            errors.append((case.get('case',case.get('responseBody',{}).get('error',{}).get('code')),case['method'],case['status'],case['responseContentType'],str(error).splitlines()[0]))
    return errors

issues = validate(doc,samples)
if issues:
    for issue in issues: print('MISMATCH',*issue)
    raise SystemExit(f'{len(issues)} observed responses disagree with OpenAPI')
print('Validated',len(samples),'actual service and extractor responses by operation, status and media type')
patch_path='/api/v1/channels/{channelId}/kanban/{cardId}'
patch=doc['paths'][patch_path]['patch']
request_schema={'allOf':[patch['requestBody']['content']['application/json']['schema']], 'components':doc['components']}
assert Draft202012Validator(request_schema).is_valid({'position':1.0})
for name in ('float-position','exponent-position'):
    assert next(row for row in samples if row.get('case') == name)['status'] == 400
assert patch['x-pharos-wire-constraints']['position']['examplesRejected'] == ['1.0','1e0']
assert patch['x-pharos-wire-constraints']['maximumRequestBodyBytes'] == 16777216
assert next(row for row in samples if row.get('case') == 'vendor-json')['status'] == 200
assert doc['paths']['/api/v1/channels/{channelId}/kanban']['post']['x-pharos-wire-constraints']['acceptedRequestMediaTypes']['structuredSyntaxSuffix'] == 'json'
print('Schema accepts mathematical 1.0 while actual HTTP rejects 1.0 and 1e0; +json media type accepted')
broken = copy.deepcopy(doc)
path='/api/v1/channels/{channelId}/kanban'
broken['paths'][path]['get']['responses']['409']['content']['application/json']['schema']={'$ref':'#/components/schemas/ChannelKanbanUnauthorized'}
assert validate(broken,samples), 'wrong 409 schema was accepted'
print('Mutated 409 response schema rejected')
