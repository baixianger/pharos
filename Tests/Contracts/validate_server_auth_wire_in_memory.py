#!/usr/bin/env python3
"""One original HTTP response on stdin. Never print body or validation errors."""
import json, sys
from jsonschema import Draft202012Validator
try:
    doc = json.load(open(sys.argv[1], encoding='utf-8'))
    item = json.load(sys.stdin)
    allowed = {('POST','/auth/sign-in/email'),('GET','/auth/get-session'),('GET','/auth/organization/list'),('POST','/auth/sign-out'),('POST','/auth/device/code'),('POST','/auth/device/token'),('GET','/auth/device'),('POST','/auth/device/approve')}
    if (item['method'], item['path']) not in allowed or type(item['status']) is not int or not 100 <= item['status'] <= 599:
        raise ValueError('invalid metadata')
    operation = doc['paths'][item['path']][item['method'].lower()]
    response = operation['responses'].get(str(item['status']), operation['responses'].get('default'))
    schema = response['content']['application/json']['schema']
    Draft202012Validator(schema).validate(item['body'])
    # Only names and scalar protocol metadata; never values, response text, or exception details.
    result = {'path': item['path'], 'method': item['method'], 'status': item['status'],
              'bodyType': type(item['body']).__name__,
              'isObject': isinstance(item['body'], dict)}
    print(json.dumps(result, separators=(',', ':')))
except Exception:
    print('auth response validation failed', file=sys.stderr)
    sys.exit(1)
