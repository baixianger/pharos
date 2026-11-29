"""Cross-check serialized Rust DTOs with published schema, including drift controls."""
import copy
import json
import os
from pathlib import Path
from jsonschema import Draft202012Validator
from jsonschema.exceptions import ValidationError

root = Path(__file__).resolve().parents[2]
doc = json.loads((root / 'contracts/openapi/current.json').read_text())
samples = json.loads(Path(os.environ['PHAROS_KANBAN_DTO_SAMPLES']).read_text())
assert len(samples) >= 6


def check(document):
    components = document['components']
    names = ['ChannelKanbanCard', 'ChannelKanbanBoard', 'CreateChannelKanbanCardRequest', 'UpdateChannelKanbanCardRequest']
    for name in names:
        actual = next(row['body'] for row in samples if row['schema'] == name)
        declared = components['schemas'][name]
        # The first real DTO instance has every optional field populated; keys are
        # independent of schema and fail if a field is added, removed or renamed.
        assert set(actual) == set(declared['properties']), (name, set(actual), set(declared['properties']))
    for row in samples:
        schema = {'$ref':'#/components/schemas/'+row['schema'], 'components':components}
        Draft202012Validator(schema).validate(row['body'])

check(doc)
for mutate in ['remove', 'type']:
    broken = copy.deepcopy(doc)
    properties = broken['components']['schemas']['ChannelKanbanCard']['properties']
    if mutate == 'remove': del properties['sessionId']
    else: properties['sessionId']['type'] = 'integer'
    try:
        check(broken)
    except (AssertionError, ValidationError):
        print('DTO drift negative control rejected:', mutate)
    else:
        raise AssertionError('DTO schema drift was accepted: '+mutate)
print('Real serde DTO instances match schema properties and values')
