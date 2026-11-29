#!/usr/bin/env python3
"""Check the two configured Host webhook declarations; not a cryptographic verifier."""
import json
import sys
from jsonschema import Draft202012Validator
from openapi_spec_validator import validate_spec

with open(sys.argv[1], encoding='utf-8') as stream:
    doc = json.load(stream)
validate_spec(doc)
for provider, operation, signature, delivery, event, good, bad in [
    ('github', 'receiveHostedGithubWebhook', 'x-hub-signature-256', 'x-github-delivery', 'x-github-event', 'sha256=' + 'a' * 64, ['a' * 64, 'sha256=' + 'z' * 64, 'sha256=' + 'a' * 63]),
    ('linear', 'receiveHostedLinearWebhook', 'linear-signature', 'linear-delivery', 'linear-event', 'A' * 64, ['sha256=' + 'a' * 64, 'q' * 64, 'a' * 63]),
]:
    op = doc['paths'][f'/webhooks/{provider}/{{subscriptionId}}']['post']
    assert op['operationId'] == operation
    assert op['security'] == []
    params = {(p['in'], p['name']): p for p in op['parameters']}
    assert params['path', 'subscriptionId']['required'] is True
    assert params['header', signature]['required'] is True
    assert params['header', delivery]['required'] is True
    assert params['header', event]['required'] is False
    signature_validator = Draft202012Validator(params['header', signature]['schema'])
    assert signature_validator.is_valid(good)
    for value in bad:
        assert not signature_validator.is_valid(value)
    delivery_validator = Draft202012Validator(params['header', delivery]['schema'])
    assert delivery_validator.is_valid('synthetic-delivery')
    assert not delivery_validator.is_valid('')
    assert set(op['responses']) >= {'200','400','403','404','409','413','503'}
    for status in ('200','400','403','404','409','413','503'):
        assert 'content' not in op['responses'][status], (provider, status)
    assert '*/*' in op['requestBody']['content']
    assert not any(p.get('in') == 'header' and p['name'].lower() in ('authorization','cookie','content-type','origin') for p in op['parameters'])
print('Two Host webhook operations and header schema controls passed; HTTP, signature verification and byte limits remain unverified')
