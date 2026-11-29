#!/usr/bin/env python3
"""Compare redacted, source-bound Node HTTP records with generated OpenAPI."""
import json,sys
from jsonschema import Draft202012Validator
from referencing import Registry,Resource

doc=json.load(open(sys.argv[1],encoding='utf-8'))
records=json.load(open(sys.argv[2],encoding='utf-8'))
reg=Registry().with_resource('urn:pharos:node',Resource.from_contents({'$schema':'https://json-schema.org/draft/2020-12/schema',**doc}))
ops={v['operationId']:v for path in doc['paths'].values() for method,v in path.items() if method in {'get','post','put','patch','delete'} and isinstance(v,dict) and 'operationId' in v}
required={('interruptNodeRequest',200),('interruptNodeRequest',409),('interruptNodeRequest',502),('getNodeRequestReceipt',200),('getNodeHitlOperationReceipt',200),('getNodeHitlOperationReceipt',404)}
assert required <= {(r['operationId'],r['status']) for r in records}
for rec in records:
 op=ops[rec['operationId']]; resp=op['responses'][str(rec['status'])]['content']['application/json']['schema']
 validator=Draft202012Validator({**resp,'components':doc['components']},registry=reg)
 errors=list(validator.iter_errors(rec['response']))
 assert not errors,(rec['operationId'],rec['status'],[e.message for e in errors])
 if rec.get('request') is not None and 200 <= rec['status'] < 300:
  req=op['requestBody']['content']['application/json']['schema']; errors=list(Draft202012Validator(req,registry=reg).iter_errors(rec['request']))
  assert not errors,(rec['operationId'],[e.message for e in errors])
print(f'Validated {len(records)} redacted Node HTTP records against Node OpenAPI')
