#!/usr/bin/env python3
"""Build current Web sources into a private fixture without changing the worktree."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess

REPO = Path(__file__).resolve().parents[1]
ITEMS = [
    'apps/web/src',
    'apps/web/registry-blocks',
    'apps/web/public',
    'apps/web/package.json',
    'apps/web/package-lock.json',
    'apps/web/index.html',
    'apps/web/vite.config.ts',
    'apps/web/tsconfig.json',
    'apps/web/tsconfig.app.json',
    'apps/web/tsconfig.node.json',
    'apps/web/dsh-session-build/src',
    'apps/web/dsh-session-build/package.json',
    'apps/web/dsh-session-build/package-lock.json',
    'apps/web/dsh-session-build/vite.config.ts',
    'apps/web/dsh-session-build/vite.isolated.config.ts',
    'apps/web/dsh-session-build/isolated-session.html',
    'apps/web/vendor/dsh',
    'THIRD_PARTY_NOTICES.md',
]

def digest(path):
    h = hashlib.sha256()
    with path.open('rb') as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b''):
            h.update(chunk)
    return h.hexdigest()

def inventory(root):
    found = {}
    for item in ITEMS:
        base = root / item
        if base.is_symlink() or not base.exists():
            raise RuntimeError('missing or linked input: ' + item)
        paths = [base] if base.is_file() else sorted(base.rglob('*'))
        for path in paths:
            relative = path.relative_to(base).parts
            if (item == 'apps/web/dsh-session-build/src' and 'fixtures' in relative) or (item == 'apps/web/public' and 'dsh-session' in relative):
                continue
            if path.is_symlink():
                raise RuntimeError('linked input: ' + str(path.relative_to(root)))
            if path.is_file():
                found[path.relative_to(root).as_posix()] = digest(path)
    return found

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', required=True, type=Path)
    args = parser.parse_args()
    root = args.root.resolve(strict=True)
    output = root / 'build-root'
    if output.exists() or output.is_symlink():
        raise RuntimeError('build-root already exists')
    before = inventory(REPO)
    for item in ITEMS:
        src, dst = REPO / item, output / item
        dst.parent.mkdir(parents=True, exist_ok=True)
        if src.is_dir():
            ignored = shutil.ignore_patterns('fixtures') if item == 'apps/web/dsh-session-build/src' else shutil.ignore_patterns('dsh-session') if item == 'apps/web/public' else None
            shutil.copytree(src, dst, ignore=ignored)
        else:
            shutil.copy2(src, dst)
    copied = inventory(output)
    after_copy = inventory(REPO)
    if before != copied or before != after_copy:
        raise RuntimeError('Web inputs changed while copying')
    for project in ('apps/web', 'apps/web/dsh-session-build'):
        dependency_dir = REPO / project / 'node_modules'
        if not dependency_dir.is_dir():
            raise RuntimeError('existing dependencies missing for ' + project)
        os.symlink(dependency_dir, output / project / 'node_modules')
    env = {'PATH': '/opt/homebrew/bin:/usr/bin:/bin', 'VITE_PHAROS_PROFILE': 'production'}
    commands = [
        ('apps/web/dsh-session-build', ['/opt/homebrew/bin/node', 'node_modules/vite/bin/vite.js', 'build', '--config', 'vite.isolated.config.ts']),
        ('apps/web', ['/opt/homebrew/bin/node', 'node_modules/vite/bin/vite.js', 'build']),
    ]
    with (root / 'web-build.log').open('w') as log:
        for cwd, cmd in commands:
            result = subprocess.run(cmd, cwd=output / cwd, env=env, stdout=log, stderr=subprocess.STDOUT)
            if result.returncode:
                raise RuntimeError('Vite build failed in ' + cwd)
            if cwd == 'apps/web/dsh-session-build':
                shutil.copy2(output / 'THIRD_PARTY_NOTICES.md', output / 'apps/web/public/dsh-session/THIRD_PARTY_NOTICES.md')
    after = inventory(REPO)
    changed = sorted(name for name in before.keys() | after.keys() if before.get(name) != after.get(name))
    built = output / 'apps/web/dist'
    if not (built / 'index.html').is_file() or not (built / 'dsh-session/index.html').is_file():
        raise RuntimeError('built Web or isolated Session index missing')
    manifest = {'coherentDuringBuild': not changed, 'sourceChanges': changed, 'inputs': before, 'output': {p.relative_to(built).as_posix(): digest(p) for p in sorted(built.rglob('*')) if p.is_file()}}
    (root / 'web-build-manifest.json').write_text(json.dumps(manifest, indent=2, sort_keys=True) + '\n')
    print(json.dumps({'dist': str(built), 'coherentDuringBuild': not changed, 'sourceChanges': changed, 'files': len(manifest['output'])}))

if __name__ == '__main__':
    main()
