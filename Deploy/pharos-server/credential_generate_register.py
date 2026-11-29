#!/usr/bin/env python3
"""Prepare two new centrally registered Pharos credentials; default is dry-run.

Production execution needs separate review and authorization. No remote action,
bootstrap, password disclosure, or existing credential replacement is performed.
"""
import argparse
import json
import os
from pathlib import Path
import secrets
import stat
import subprocess
import sys
import tempfile

HELPER = '/Users/baixianger/brainstorm/skills/credential-registry/scripts/credential_registry.py'
REGISTRY_ROOT = Path('/Users/baixianger/brainstorm/.credentials')
EXPECTED_CHECK_ERRORS = frozenset({
    'orphan secret file: /Users/baixianger/brainstorm/.credentials/secrets/ssh-personal-mac-mesh.key.pub',
    'orphan secret file: /Users/baixianger/brainstorm/.credentials/secrets/ssh-personal-amd395.key.pub',
})
FILTERED_LIST = ['list', '--provider', 'pharos', '--owner-type', 'personal', '--binding-type', 'project', '--project', 'pharos', '--environment', 'production']
RECORDS = (
    {'id': 'pharos-production-server-auth-secret', 'alias': 'production-server-auth', 'purpose': 'runtime', 'var': 'PHAROS_SERVER_AUTH_SECRET'},
    {'id': 'pharos-production-bootstrap-operator-password', 'alias': 'production-bootstrap-operator', 'purpose': 'deployment', 'var': 'PHAROS_BOOTSTRAP_OPERATOR_PASSWORD'},
)


def registry_call(args):
    # Capture and suppress helper stdout/stderr; they are never copied into receipts.
    result = subprocess.run([sys.executable, HELPER, '--root', str(REGISTRY_ROOT), *args], capture_output=True, timeout=30)
    if args == ['check']:
        try:
            diagnostics = result.stderr.decode('utf-8').splitlines()
        except UnicodeDecodeError:
            raise RuntimeError('registry check diagnostics differ')
        if result.returncode != 1 or result.stdout != b'' or len(diagnostics) != len(EXPECTED_CHECK_ERRORS) or set(diagnostics) != EXPECTED_CHECK_ERRORS:
            raise RuntimeError('registry check diagnostics differ')
        return b'known-baseline'
    if result.returncode != 0:
        raise RuntimeError('registry operation failed')
    return result.stdout


def validate_central_file(entry, row):
    expected = 'secrets/' + entry['id'] + '.env'
    if row.get('secret_file') != expected:
        raise RuntimeError('credential index mismatch')
    parent = REGISTRY_ROOT / 'secrets'
    if REGISTRY_ROOT.resolve(strict=True) != REGISTRY_ROOT or parent.resolve(strict=True) != parent:
        raise RuntimeError('symlinked registry path')
    dirfd = os.open(parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fd = os.open(entry['id'] + '.env', os.O_RDONLY | os.O_NOFOLLOW, dir_fd=dirfd)
        try:
            info = os.fstat(fd)
            if not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid() or stat.S_IMODE(info.st_mode) != 0o600:
                raise RuntimeError('unsafe registered credential file')
        finally:
            os.close(fd)
    finally:
        os.close(dirfd)


def metadata_matches(row, entry):
    return all(row.get(key) == expected for key, expected in {
        'credential_id': entry['id'], 'provider': 'pharos', 'alias': entry['alias'],
        'owner_type': 'personal', 'company': '', 'binding_type': 'project', 'project': 'pharos',
        'purpose': entry['purpose'], 'provider_scope': 'pharos.constpi.com',
        'environment': 'production', 'access_level': 'read-write', 'kind': 'env', 'variables': entry['var'], 'status': 'active',
    }.items())


def perform(call=registry_call, scratch_parent='/private/tmp', random_value=secrets.token_urlsafe, validate_file=validate_central_file):
    receipt = {'status': 'failed', 'phase': 'preflight', 'records': {entry['id']: 'not-started' for entry in RECORDS}, 'scratch_cleanup': 'not-created'}
    scratch = None
    dirfd = None
    pending = None
    pending_inode = None
    previous_value = None
    try:
        call(['check'])
        output = call(['list']).decode('utf-8')
        existing = {line.split('\t', 1)[0] for line in output.splitlines()}
        if any(entry['id'] in existing for entry in RECORDS):
            raise RuntimeError('pre-existing credential')
        parent = Path(scratch_parent)
        if parent.is_symlink() or not parent.is_dir():
            raise RuntimeError('invalid scratch parent')
        scratch = tempfile.mkdtemp(prefix='pharos-registry-', dir=str(parent))
        dirfd = os.open(scratch, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        info = os.fstat(dirfd)
        if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid() or stat.S_IMODE(info.st_mode) != 0o700:
            raise RuntimeError('unsafe scratch')
        receipt['scratch_cleanup'] = 'pending'
        for entry in RECORDS:
            receipt['phase'] = 'generating'
            pending = entry['id'] + '.env'
            fd = os.open(pending, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600, dir_fd=dirfd)
            try:
                info = os.fstat(fd)
                pending_inode = (info.st_dev, info.st_ino)
                if not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid() or stat.S_IMODE(info.st_mode) != 0o600:
                    raise RuntimeError('unsafe scratch file')
                value = random_value(48)
                if not isinstance(value, str) or len(value) < 32 or not all(c.isascii() and (c.isalnum() or c in '_-') for c in value):
                    raise RuntimeError('invalid generated value')
                if value == previous_value: raise RuntimeError('generated values must differ')
                previous_value = value
                data = (entry['var'] + '=' + value + '\n').encode('ascii')
                offset = 0
                while offset < len(data): offset += os.write(fd, data[offset:])
                os.fsync(fd)
            finally:
                os.close(fd)
            receipt['phase'] = 'importing'
            receipt['records'][entry['id']] = 'unknown'
            call(['import-env', '--id', entry['id'], '--provider', 'pharos', '--alias', entry['alias'], '--owner-type', 'personal', '--binding-type', 'project', '--project', 'pharos', '--purpose', entry['purpose'], '--provider-scope', 'pharos.constpi.com', '--environment', 'production', '--access-level', 'read-write', '--source', os.path.join(scratch, pending), '--var', entry['var']])
            receipt['phase'] = 'verifying'
            call(['check'])
            row = json.loads(call(['show', entry['id']]))
            if not metadata_matches(row, entry): raise RuntimeError('metadata mismatch')
            validate_file(entry, row)
            filtered = call(FILTERED_LIST).decode('utf-8')
            if sum(line.split('\t', 1)[0] == entry['id'] for line in filtered.splitlines()) != 1:
                raise RuntimeError('filtered list mismatch')
            receipt['records'][entry['id']] = 'registered-and-checked'
            info = os.stat(pending, dir_fd=dirfd, follow_symlinks=False)
            if not stat.S_ISREG(info.st_mode) or (info.st_dev, info.st_ino) != pending_inode:
                raise RuntimeError('scratch changed')
            os.unlink(pending, dir_fd=dirfd)
            pending = None
            pending_inode = None
        receipt['status'] = 'registered'
        receipt['phase'] = 'complete'
    except Exception:
        # Fail closed: imports may have committed even if their response was lost.
        receipt['status'] = 'failed-or-unknown'
    finally:
        if dirfd is not None:
            try:
                if pending is not None and pending_inode is not None:
                    info = os.stat(pending, dir_fd=dirfd, follow_symlinks=False)
                    if stat.S_ISREG(info.st_mode) and (info.st_dev, info.st_ino) == pending_inode:
                        os.unlink(pending, dir_fd=dirfd)
                    else:
                        raise RuntimeError('scratch changed')
                os.close(dirfd)
                dirfd = None
                os.rmdir(scratch)
                receipt['scratch_cleanup'] = 'complete'
            except Exception:
                if dirfd is not None: os.close(dirfd)
                receipt['scratch_cleanup'] = 'manual-review-required'
                receipt['status'] = 'failed-or-unknown'
        elif scratch is not None:
            receipt['scratch_cleanup'] = 'manual-review-required'
            receipt['status'] = 'failed-or-unknown'
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--execute', action='store_true', help='Generate and centrally register (requires separate authorization)')
    parser.add_argument('--report', type=Path, help='New metadata-only receipt; required with --execute')
    args = parser.parse_args()
    if not args.execute:
        print('Dry plan: generate two separate values and register centrally; no action taken.')
        return 0
    if args.report is None: parser.error('--report is required with --execute')
    report = args.report.absolute()
    fd = os.open(report, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    receipt = perform()
    with os.fdopen(fd, 'w', encoding='utf-8') as out:
        json.dump(receipt, out, indent=2); out.write('\n')
    print('Credential registration ' + receipt['status'] + '; see metadata receipt.')
    return 0 if receipt['status'] == 'registered' else 1


if __name__ == '__main__':
    sys.exit(main())
