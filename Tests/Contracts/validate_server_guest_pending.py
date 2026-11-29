#!/usr/bin/env python3
"""Exercise Guest pending-mutation HTTP shapes, including key constraints."""
import json,sys
from jsonschema import Draft202012Validator

doc=json.load(open(sys.argv[1],encoding='utf-8'))
paths=[('/api/v1/tenants/{host}/guest-invitations/{invite}/revoke','revoked'),('/api/v1/guest-invitations/{host}/{invite}/decline','declined'),('/api/v1/tenants/{host}/human-guest-invitations/{invite}/revoke','revoked'),('/api/v1/human-guest-invitations/{host}/{invite}/decline','declined')]
for path,field in paths:
 op=doc['paths'][path]['post']
 key=next(p['schema'] for p in op['parameters'] if p['name']=='Idempotency-Key')
 check=Draft202012Validator(key)
 for v in ['a','a-_.~','x'*128]: assert check.is_valid(v),(path,v)
 for v in ['', '.', '..','a/b','a b','x'*129,'å']: assert not check.is_valid(v),(path,v)
 ok=Draft202012Validator(op['responses']['200']['content']['application/json']['schema'])
 assert ok.is_valid({field:True}) and not ok.is_valid({field:False}) and not ok.is_valid({})
 assert 'requestBody' not in op
print('Four Guest pending routes: key and response examples passed')
