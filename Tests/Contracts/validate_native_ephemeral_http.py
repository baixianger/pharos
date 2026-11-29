#!/usr/bin/env python3
"""Compare redacted Native wire, never print request/response values on failure.

For a secret-bearing request the fixture writes request={"redacted":true}.
Its marker is evidence of fixture assertions, not JSON Schema validation.
Secret-bearing successful claim response retains the response envelope and
command metadata, replaces command.answer with {"redacted":true}, and sets
responseRedacted=true. The response schema only asserts that answer is an object.
"""
import json,sys
from jsonschema import Draft202012Validator
from referencing import Registry,Resource
def main():
    D=json.load(open(sys.argv[1],encoding='utf-8')); records=json.load(open(sys.argv[2],encoding='utf-8')); R=Registry().with_resource('urn:pharos:server',Resource.from_contents({'$schema':'https://json-schema.org/draft/2020-12/schema',**D}))
    ops={v['operationId']:v for p in D['paths'].values() for m,v in p.items() if m in {'get','post','put','delete','patch'} and isinstance(v,dict) and 'operationId' in v}
    expected = {('enqueueNativeHumanAnswer', '200'): 4, ('claimNativeHumanAnswer', '200'): 3, ('publishNativeHumanGrant', '200'): 1, ('getNativeHumanAnswerStatus', '200'): 1}
    from collections import Counter
    assert Counter((r['operationId'], str(r['status'])) for r in records) == expected, 'unexpected receipt coverage'
    redacted_requests=0
    schema_requests=0
    for r in records:
     oid=r['operationId']; op=ops[oid]; status=str(r['status']); assert r.get('cacheControl')=='no-store',(oid,status,'cache-control')
     if r.get('responseRedacted'):
      assert oid=='claimNativeHumanAnswer' and r['response']['command']['answer']=={'redacted':True},(oid,status,'response-redaction')
     schema=op['responses'][status]['content']['application/json']['schema'];v=Draft202012Validator({**schema,'components':D['components']},registry=R)
     assert v.is_valid(r['response']),(oid,status,'invalid-response')
     req=r.get('request')
     if req=={'redacted':True}:
      assert r.get('requestValidation') in {'validated-in-memory','shape-checked-in-memory'},(oid,status,'missing-in-memory-check')
      redacted_requests+=1
     elif req is not None and 200<=r['status']<300 and 'requestBody' in op:
      schema=op['requestBody']['content']['application/json']['schema'];v=Draft202012Validator({**schema,'components':D['components']},registry=R)
      assert v.is_valid(req),(oid,status,'invalid-request')
      schema_requests+=1
    assert schema_requests == 1 and redacted_requests == 4, 'unexpected request coverage'
    assert sum(bool(r.get('responseRedacted')) for r in records) == 3, 'unexpected redacted response coverage'
    print(f'Validated {len(records)} response envelopes and {schema_requests} visible request against schema; {redacted_requests} redacted requests rely only on fixture shape checks')

if __name__ == '__main__':
    try:
        main()
    except Exception:
        print('Native ephemeral receipt validation failed', file=sys.stderr)
        sys.exit(1)
