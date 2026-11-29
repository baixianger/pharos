#!/usr/bin/env python3
"""Compare redacted HTTP records with their generated Server operation schemas.

This verifies only records supplied. It does not assert all operations or statuses
were exercised. Fixtures should record operationId, status, cacheControl, request,
and response; credentials and private payloads must not be recorded.
"""
import json,sys
from jsonschema import Draft202012Validator
from referencing import Registry,Resource
D=json.load(open(sys.argv[1],encoding='utf-8')); records=json.load(open(sys.argv[2],encoding='utf-8'))
R=Registry().with_resource('urn:pharos:server',Resource.from_contents({'$schema':'https://json-schema.org/draft/2020-12/schema',**D}))
ops={v['operationId']:v for path in D['paths'].values() for method,v in path.items() if method in {'get','post','put','patch','delete'} and isinstance(v,dict) and 'operationId' in v}
assert records
for r in records:
 op=ops[r['operationId']]; status=str(r['status']); assert r['cacheControl']=='no-store',(r['operationId'],status)
 schema=op['responses'][status]['content']['application/json']['schema']
 errors=list(Draft202012Validator({**schema,'components':D['components']},registry=R).iter_errors(r['response']))
 assert not errors,(r['operationId'],status,[e.message for e in errors])
 if r.get('request') is not None and 200<=r['status']<300 and 'requestBody' in op:
  req=op['requestBody']['content']['application/json']['schema']; errors=list(Draft202012Validator({**req,'components':D['components']},registry=R).iter_errors(r['request']))
  assert not errors,(r['operationId'],[e.message for e in errors])
print(f"Validated {len(records)} HTTP records across {len({r['operationId'] for r in records})} operations; unobserved operations remain unverified")
