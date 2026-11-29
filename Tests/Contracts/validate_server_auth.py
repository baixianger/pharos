#!/usr/bin/env python3
"""Validate staged curated operations and meaningful request/response shape controls."""
import json, sys
from jsonschema import Draft202012Validator
from openapi_spec_validator import validate_spec

doc = json.load(open(sys.argv[1], encoding='utf-8'))
validate_spec(doc)
p = doc['paths']
ops = {'/auth/sign-in/email':'post','/auth/get-session':'get','/auth/organization/list':'get','/auth/sign-out':'post','/auth/device/code':'post','/auth/device/token':'post','/auth/device':'get','/auth/device/approve':'post'}
for path, method in ops.items():
    op = p[path][method]
    assert op['x-pharos-schema-status'] == 'incomplete'
    assert '200' in op['responses']
assert '/auth/sign-up/email' not in p
for path in ['/auth/device/approve','/auth/organization/list']:
    assert p[path][ops[path]]['security']
assert p['/auth/device']['get']['security'] == []

def schema(path):
    return p[path]['post']['requestBody']['content']['application/json']['schema']
def accepts(s, value):
    return Draft202012Validator(s).is_valid(value)
code = schema('/auth/device/code')
assert accepts(code, {'client_id':'pharos-cli'})
assert not accepts(code, {'client_id':'other'})
assert not accepts(code, {})
token = schema('/auth/device/token')
assert accepts(token, {'client_id':'pharos-cli','device_code':'example','grant_type':'urn:ietf:params:oauth:grant-type:device_code'})
assert not accepts(token, {'client_id':'pharos-cli','device_code':'example','grant_type':'invalid'})
assert not accepts(schema('/auth/device/approve'), {'userCode':3})
assert not accepts(schema('/auth/sign-in/email'), {'email':'a@example.test'})
assert accepts(p['/auth/get-session']['get']['responses']['200']['content']['application/json']['schema'], None)
print('Curated auth schema controls passed; no HTTP or credential behavior established.')
