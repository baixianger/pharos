#!/usr/bin/env python3
"""Package reviewed Web-only overlay inputs; no image build or remote action."""
import argparse
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import tarfile

ROOT = Path(__file__).resolve().parents[2]
BASE_TAG = 'pharos-server:build-20261123-517f8b5aa53d'
BASE_ID = 'sha256:1f02a78993a6135abdf4aba3b296fe9dc159e2708b478a6ad82527a67c36b978'
OVERLAY = ('Deploy/pharos-server/Dockerfile.web-overlay', 'Deploy/pharos-server/Dockerfile.web-overlay.dockerignore')
base_spec = importlib.util.spec_from_file_location('pharos_package_source', Path(__file__).with_name('package_source.py'))
base = importlib.util.module_from_spec(base_spec)
base_spec.loader.exec_module(base)


def snapshot():
    # Reuse the frozen packager's Web selection, path restrictions, and symlink checks.
    selected = [path for path in base.candidate_files() if path.relative_to(ROOT).parts[:2] == ('apps', 'web')]
    selected.extend(ROOT / name for name in OVERLAY)
    result = {}
    for path in sorted(selected):
        relative = path.relative_to(ROOT)
        if base.forbidden(relative) or path.is_symlink() or not path.is_file():
            raise ValueError('prohibited or missing input: ' + str(relative))
        if any(parent.is_symlink() for parent in path.parents if parent != ROOT and ROOT in parent.parents):
            raise ValueError('linked parent: ' + str(relative))
        before = path.stat()
        data = path.read_bytes()
        after = path.stat()
        if (before.st_ino, before.st_size, before.st_mtime_ns) != (after.st_ino, after.st_size, after.st_mtime_ns):
            raise RuntimeError('input changed while reading: ' + str(relative))
        result[relative.as_posix()] = data
    return result


def hashes(files):
    return {name: hashlib.sha256(data).hexdigest() for name, data in files.items()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path, help='New .tar.gz; never overwrites an existing file')
    args = parser.parse_args()
    output = args.output.absolute()
    if not output.name.endswith('.tar.gz') or output.exists() or output.is_symlink():
        parser.error('output must be a new .tar.gz')
    files = snapshot()
    manifest = {'format': 1, 'source': 'working-tree', 'purpose': 'web-only-overlay', 'base_image_tag': BASE_TAG, 'base_image_id': BASE_ID, 'web_profile': 'production', 'backend': 'inherited; not rebuilt', 'files': hashes(files)}
    if hashes(snapshot()) != manifest['files']:
        raise RuntimeError('source changed during packaging; freeze and retry')
    manifest_bytes = (json.dumps(manifest, indent=2, sort_keys=True) + '\n').encode()
    archive_files = {**files, 'SOURCE-MANIFEST.json': manifest_bytes}
    output.parent.mkdir(parents=True, exist_ok=True)
    with open(output, 'xb') as raw:
        with tarfile.open(fileobj=raw, mode='w:gz') as archive:
            for name, data in sorted(archive_files.items()):
                info = tarfile.TarInfo(name); info.size = len(data); info.mode = 0o644; info.mtime = 0
                archive.addfile(info, io.BytesIO(data))
    with tarfile.open(output, 'r:gz') as archive:
        names = archive.getnames()
        if len(names) != len(set(names)) or set(names) != set(archive_files):
            raise RuntimeError('archive member mismatch')
        for member in archive.getmembers():
            path = Path(member.name)
            if not member.isfile() or path.is_absolute() or '..' in path.parts or base.forbidden(path):
                raise RuntimeError('forbidden archive member')
            if hashlib.sha256(archive.extractfile(member).read()).digest() != hashlib.sha256(archive_files[member.name]).digest():
                raise RuntimeError('archive digest mismatch')
    if hashes(snapshot()) != manifest['files']:
        raise RuntimeError('source changed during archive creation; output is invalid, freeze and choose a new output')
    print(json.dumps({'archive': str(output), 'sha256': hashlib.sha256(output.read_bytes()).hexdigest(), 'files': len(files), 'manifest_sha256': hashlib.sha256(manifest_bytes).hexdigest(), 'base_image_id': BASE_ID}))


if __name__ == '__main__':
    main()
