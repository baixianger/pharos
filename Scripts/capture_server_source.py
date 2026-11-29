#!/usr/bin/env python3
"""Capture and independently verify a Pharos Server source archive."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tarfile

ROOT = Path(__file__).resolve().parents[1]
PACKAGER = ROOT / 'Deploy/pharos-server/package_source.py'
spec = importlib.util.spec_from_file_location('package_source', PACKAGER)
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)

def hashes(files):
    return {name: hashlib.sha256(data).hexdigest() for name, data in sorted(files.items())}

def changes(a, b):
    return sorted(name for name in a.keys() | b.keys() if a.get(name) != b.get(name))

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('archive', type=Path)
    parser.add_argument('evidence', type=Path)
    args = parser.parse_args()
    archive, evidence = args.archive.absolute(), args.evidence.absolute()
    if archive.exists() or evidence.exists() or archive.is_symlink() or evidence.is_symlink():
        parser.error('archive and evidence must be new files')
    evidence.parent.mkdir(parents=True, exist_ok=True)
    report = {'result': 'failed', 'archive': str(archive), 'packager_sha256': hashlib.sha256(PACKAGER.read_bytes()).hexdigest()}
    try:
        before = hashes(package.snapshot())
        report['before'] = before
        result = subprocess.run([sys.executable, str(PACKAGER), str(archive)], capture_output=True, text=True)
        report['packager_exit'] = result.returncode
        report['packager_stdout'] = result.stdout.strip()
        report['packager_stderr'] = result.stderr.strip()
        after = hashes(package.snapshot())
        report['after'] = after
        report['source_changes'] = changes(before, after)
        if not archive.is_file():
            raise RuntimeError('packager produced no archive')
        with tarfile.open(archive, 'r:gz') as tar:
            members = tar.getmembers()
            if any(not m.isfile() for m in members) or len({m.name for m in members}) != len(members):
                raise RuntimeError('archive contains non-files or duplicate names')
            archived = {}
            for member in members:
                stream = tar.extractfile(member)
                if stream is None:
                    raise RuntimeError('archive member unreadable')
                archived[member.name] = stream.read()
            manifest = json.loads(archived.pop('SOURCE-MANIFEST.json'))
        archived_hashes = hashes(archived)
        report['archive_changes'] = changes(before, archived_hashes)
        report['manifest_changes'] = changes(archived_hashes, manifest['files'])
        report['archive_sha256'] = hashlib.sha256(archive.read_bytes()).hexdigest()
        report['file_count'] = len(before)
        if result.returncode or report['source_changes'] or report['archive_changes'] or report['manifest_changes']:
            raise RuntimeError('capture or independent hash comparison failed')
        report['result'] = 'pass'
    except Exception as exc:
        report['error'] = str(exc)
    evidence.write_text(json.dumps(report, indent=2, sort_keys=True) + '\n', encoding='utf-8')
    print(json.dumps({key: report.get(key) for key in ('result', 'error', 'packager_exit', 'file_count', 'archive_sha256', 'source_changes', 'archive_changes', 'manifest_changes')}))
    return 0 if report['result'] == 'pass' else 1

if __name__ == '__main__':
    raise SystemExit(main())
