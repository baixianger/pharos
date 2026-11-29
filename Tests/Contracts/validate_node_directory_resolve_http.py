#!/usr/bin/env python3
"""Compare redacted Node directory resolution wire records with Node OpenAPI."""
import json,sys
from jsonschema import Draft202012Validator
from referencing import Registry,Resource
D=json.load(open(sys.argv[1],encoding='utf-8'));records=json.load(open(sys.argv[2],encoding='utf-8'));R=Registry().with_resource('urn:pharos:node',Resource.from_contents({'$schema':'https://json-schema.org/draft/2020-12/schema',**D}))
op=D['paths']['/api/v1/node/directory/resolve']['post']
assert {200,400,403,503}<={r['status'] for r in records}
for r in records:
 assert r['operationId']=='resolveNodeDirectorySession'
 assert r.get('cacheControl')=='no-store'
 response=op['responses'][str(r['status'])]
 schema=response['content']['application/json']['schema']
 errors=list(Draft202012Validator({**schema,'components':D['components']},registry=R).iter_errors(r['response']))
 assert not errors,(r['status'],[e.message for e in errors])
 if r.get('request') is not None and r['status']==200:
  req=op['requestBody']['content']['application/json']['schema'];errors=list(Draft202012Validator({**req,'components':D['components']},registry=R).iter_errors(r['request']))
  assert not errors,[e.message for e in errors]
print(f'Validated {len(records)} Node directory resolution records')
