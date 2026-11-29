#!/usr/bin/env python3
"""Validate an Auth request from stdin without reporting request values."""
import json
import sys
from jsonschema import Draft202012Validator

ALLOWED = {('POST', '/auth/sign-in/email'), ('GET', '/auth/get-session'),
           ('GET', '/auth/organization/list'), ('POST', '/auth/sign-out'),
           ('POST', '/auth/device/code'), ('POST', '/auth/device/token'),
           ('GET', '/auth/device'), ('POST', '/auth/device/approve')}


def validate_inline(schema, value):
    def reject_refs(node):
        if isinstance(node, dict):
            if '$ref' in node:
                raise ValueError('unsupported reference')
            for child in node.values():
                reject_refs(child)
        elif isinstance(node, list):
            for child in node:
                reject_refs(child)
    reject_refs(schema)
    return Draft202012Validator(schema).is_valid(value)


def valid(doc, item):
    method, path = item['method'], item['path']
    if (method, path) not in ALLOWED:
        raise ValueError('unsupported')
    op = doc['paths'][path][method.lower()]
    query = item.get('query', {})
    if not isinstance(query, dict):
        raise ValueError('query')
    for param in op.get('parameters', []):
        if param.get('in') != 'query':
            continue
        name = param['name']
        if name not in query:
            if param.get('required', False):
                return False
        elif not validate_inline(param['schema'], query[name]):
            return False
    if 'requestBody' in op:
        request = op['requestBody']
        if 'body' not in item:
            return not request.get('required', False)
        content = request['content']
        media = item.get('contentType')
        if media not in content:
            return False
        return validate_inline(content[media]['schema'], item['body'])
    return 'body' not in item


def main():
    doc = json.load(open(sys.argv[1], encoding='utf-8'))
    if len(sys.argv) == 3 and sys.argv[2] == '--self-test':
        cases = [
            ({'method':'GET','path':'/auth/device','query':{'user_code':'synthetic'}}, True),
            ({'method':'GET','path':'/auth/device','query':{}}, False),
            ({'method':'POST','path':'/auth/device/token','contentType':'application/json','body':{'grant_type':'urn:ietf:params:oauth:grant-type:device_code','device_code':'synthetic','client_id':'pharos-cli'}}, True),
            ({'method':'POST','path':'/auth/device/token','contentType':'application/json','body':{'grant_type':'bad','device_code':'synthetic','client_id':'pharos-cli'}}, False),
            ({'method':'POST','path':'/auth/device/token','contentType':'text/plain','body':{}}, False),
            ({'method':'POST','path':'/auth/device/token','contentType':'application/json','body':{'grant_type':'urn:ietf:params:oauth:grant-type:device_code','device_code':'synthetic','client_id':'wrong'}}, False),
            ({'method':'POST','path':'/auth/device/token','contentType':'application/json','body':{'grant_type':'urn:ietf:params:oauth:grant-type:device_code','client_id':'pharos-cli'}}, False),
            ({'method':'POST','path':'/auth/device/token','contentType':'application/json','body':[]}, False),
        ]
        for request, expected in cases:
            assert valid(doc, request) is expected
        print('request schema controls passed')
        return
    raw = sys.stdin.buffer.read(65537)
    if len(raw) > 65536:
        raise ValueError('input too large')
    if valid(doc, json.loads(raw)):
        print('request schema valid')
    else:
        print('request schema invalid', file=sys.stderr)
        sys.exit(1)


if __name__ == '__main__':
    try:
        main()
    except Exception:
        print('request schema validation error', file=sys.stderr)
        sys.exit(2)
