"""Prove each public validator fails independently for each incorrect response ref."""
import copy
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

root = Path(__file__).resolve().parents[2]
original = json.loads((root / 'contracts/openapi/current.json').read_text())
path = '/api/v1/channels/{channelId}/kanban'
with tempfile.TemporaryDirectory(prefix='kanban-control-') as directory:
    staged = Path(directory)
    tests = staged / 'Tests/Contracts'
    contracts = staged / 'contracts/openapi'
    tests.mkdir(parents=True)
    contracts.mkdir(parents=True)
    shutil.copyfile(root / 'contracts/openapi/protected.json', contracts / 'protected.json')
    for name in ('validate_kanban.py', 'validate_kanban_wave3.py', 'kanban_bindings.py'):
        shutil.copyfile(root / 'Tests/Contracts' / name, tests / name)
    for method, status, wrong in [('get','401','ChannelKanbanCard'), ('post','200','ChannelKanbanUnauthorized')]:
        doc = copy.deepcopy(original)
        doc['paths'][path][method]['responses'][status]['content']['application/json']['schema']['$ref'] = '#/components/schemas/' + wrong
        (contracts / 'current.json').write_text(json.dumps(doc))
        for name in ('validate_kanban.py', 'validate_kanban_wave3.py'):
            result = subprocess.run([sys.executable, str(tests / name)], env=os.environ, capture_output=True, text=True)
            if result.returncode == 0 or 'ValidationError' not in result.stderr:
                raise AssertionError(f'{name}: {method} {status} mutation did not fail via schema validation')
            print(f'{name}: {method.upper()} {status} wrong response ref rejected (exit {result.returncode})')
