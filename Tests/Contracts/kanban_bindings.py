"""Validate captured exchanges against their published operation and actual status."""
import json
import os
from pathlib import Path
from jsonschema import Draft202012Validator


def captured_exchanges():
    samples = []
    for name in ('PHAROS_KANBAN_HTTP_BINDINGS', 'PHAROS_KANBAN_WEB_BINDINGS'):
        path = Path(os.environ[name])
        value = json.loads(path.read_text())
        if not value:
            raise AssertionError(f'{name} has no exchanges')
        samples.extend(value)
    return samples


def validate_bindings(doc, samples):
    observed = set()
    for sample in samples:
        operation = doc['paths'][sample['pathTemplate']][sample['method']]
        status = str(sample['status'])
        content = operation['responses'][status]['content'][sample['responseContentType']]
        schema = {'allOf': [content['schema']], 'components': doc['components']}
        Draft202012Validator(schema).validate(sample['responseBody'])
        if 'requestBody' in sample:
            content = operation['requestBody']['content'][sample['requestContentType']]
            schema = {'allOf': [content['schema']], 'components': doc['components']}
            accepted = Draft202012Validator(schema).is_valid(sample['requestBody'])
            if accepted != sample['expectedRequestValid']:
                raise AssertionError(f"request schema disagrees with real fixture: {sample['method']} {sample['pathTemplate']} {status}")
        observed.add((sample['method'], sample['pathTemplate'], status))
    root = '/api/v1/channels/{channelId}/kanban'
    required = {('get',root,'401'), ('post',root,'200'), ('get',root,'200'),
                ('patch',root+'/{cardId}','200'), ('delete',root+'/{cardId}','200')}
    if not required <= observed:
        raise AssertionError(f'missing operation/status samples: {required - observed}')
    return len(samples)
