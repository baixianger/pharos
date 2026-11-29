#!/usr/bin/env python3
"""Compare redacted organization provisioning HTTP records with Server OpenAPI."""
import json,sys
from jsonschema import Draft202012Validator
from referencing import Registry,Resource
D=json.load(open(sys.argv[1],encoding='utf-8')); records=json.load(open(sys.argv[2],encoding='utf-8'))
R=Registry().with_resource('urn:pharos:server',Resource.from_contents({'$schema':'https://json-schema.org/draft/2020-12/schema',**D}))
op=D['paths']['/api/v1/organizations/{organizationId}/tenant']['post']
assert len([r for r in records if r['status']==200]) >= 2
assert len([r for r in records if r['status']==403]) >= 2
for r in records:
 assert r['operationId']=='provisionOrganizationTenant' and r['request'] is None and r['cacheControl']=='no-store'
 schema=op['responses'][str(r['status'])]['content']['application/json']['schema']
 errors=list(Draft202012Validator({**schema,'components':D['components']},registry=R).iter_errors(r['response']))
 assert not errors,(r['status'],[e.message for e in errors])
print(f'Validated {len(records)} organization provisioning HTTP records')
