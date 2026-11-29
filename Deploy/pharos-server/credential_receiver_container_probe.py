#!/usr/bin/env python3
"""Isolated synthetic receiver acceptance; --execute is explicit and no-op by default."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import uuid

IMAGE = 'sha256:935c3c5b12357a7e10caa9c1e6ca5692344d97cf229832ef584be2cec9fc03df'
RELAY_HASH = '9f0fc0077ac224704ee64d3d61e555abdde6eefae69d7678ecbfe6c268e1b704'
AUTH = 'synthetic-auth-' + 'a' * 40
PASSWORD = 'synthetic-password-' + 'b' * 20
VERIFY = r'''import json, os, stat
from pathlib import Path
result={}
for key,name in (('root','/srv/pharos'),('data','/srv/pharos/data'),('secrets','/srv/pharos/secrets')):
 s=os.lstat(name); assert stat.S_ISDIR(s.st_mode)
 result[key]={'uid':s.st_uid,'gid':s.st_gid,'mode':format(stat.S_IMODE(s.st_mode),'04o')}
for key,name,expected in (('auth','/srv/pharos/secrets/auth-secret','synthetic-auth-'+'a'*40),('password','/srv/pharos/secrets/bootstrap-password','synthetic-password-'+'b'*20)):
 s=os.lstat(name); assert stat.S_ISREG(s.st_mode)
 result[key]={'uid':s.st_uid,'gid':s.st_gid,'mode':format(stat.S_IMODE(s.st_mode),'04o'),'content_matches':Path(name).read_text()==expected}
print(json.dumps(result))
'''
EXPECTED_META = {
    'root': {'uid': 10001, 'gid': 10001, 'mode': '0700'},
    'data': {'uid': 10001, 'gid': 10001, 'mode': '0700'},
    'secrets': {'uid': 10001, 'gid': 10001, 'mode': '0700'},
    'auth': {'uid': 10001, 'gid': 10001, 'mode': '0600', 'content_matches': True},
    'password': {'uid': 10001, 'gid': 10001, 'mode': '0600', 'content_matches': True},
}


def run(args, *, data=None, timeout=30):
    return subprocess.run(args, input=data, capture_output=True, timeout=timeout)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--execute', action='store_true', help='Run isolated synthetic container')
    parser.add_argument('--report', type=Path, help='New report file; required with --execute')
    args = parser.parse_args()
    if not args.execute:
        print('Dry plan: isolated networkless container, synthetic inputs, no host mounts; no Docker action.')
        return 0
    if args.report is None:
        parser.error('--report is required with --execute')
    report = args.report.absolute()
    if report.exists() or report.is_symlink() or not report.parent.is_dir():
        parser.error('report must be new and its parent must exist')
    relay = Path(__file__).with_name('credential_delivery.py')
    if relay.is_symlink() or hashlib.sha256(relay.read_bytes()).hexdigest() != RELAY_HASH:
        print('Reviewed relay source does not match.', file=sys.stderr)
        return 1
    spec = importlib.util.spec_from_file_location('credential_delivery', relay)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    name = 'pharos-receiver-check-' + uuid.uuid4().hex
    container = None
    phase = 'image-check'
    ok = False
    receipt = {
        'status': 'failed', 'phase': phase, 'synthetic': True,
        'probe_sha256': hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        'relay_sha256': RELAY_HASH, 'receiver_sha256': hashlib.sha256(module.RECEIVER.encode()).hexdigest(),
        'container_name': name, 'container_id': None, 'isolation': None,
        'first_created': False, 'first_metadata': None, 'repeat_refused': False,
        'second_metadata': None, 'contents_unchanged': False,
        'remove_succeeded': False, 'inspect_absent': False, 'ps_absent': False, 'cleaned': False,
    }
    try:
        image = run(['docker', 'image', 'inspect', '--format', '{{.Id}}', IMAGE])
        if image.returncode != 0 or image.stdout.decode().strip() != IMAGE: raise RuntimeError('image')
        phase = 'create'
        create = run(['docker', 'create', '--name', name, '--label', 'pharos.receiver.synthetic=true', '--pull', 'never', '--network', 'none', '--hostname', 'nearto-staging', '--user', '0:0', '--read-only', '--tmpfs', '/srv:rw,nosuid,nodev,noexec,mode=0755', '--cap-drop', 'ALL', '--cap-add', 'CHOWN', '--cap-add', 'FOWNER', '--cap-add', 'DAC_OVERRIDE', '--security-opt', 'no-new-privileges', IMAGE, 'python3', '-c', 'import time; time.sleep(300)'])
        if create.returncode != 0: raise RuntimeError('create')
        created_id = create.stdout.decode().strip()
        if len(created_id) != 64 or any(ch not in '0123456789abcdef' for ch in created_id): raise RuntimeError('container-id')
        container = created_id
        receipt['container_id'] = container
        phase = 'container-isolation'
        inspected = run(['docker', 'inspect', container])
        if inspected.returncode != 0: raise RuntimeError('inspect')
        data = json.loads(inspected.stdout)[0]
        config, host = data['Config'], data['HostConfig']
        tmpfs = host['Tmpfs'] or {}
        isolation = {
            'image_id': data['Image'], 'hostname': config['Hostname'], 'user': config['User'],
            'network_mode': host['NetworkMode'], 'readonly_rootfs': host['ReadonlyRootfs'],
            'tmpfs': tmpfs, 'binds': host['Binds'] or [], 'mounts': data['Mounts'],
            'cap_add': host['CapAdd'] or [], 'cap_drop': host['CapDrop'] or [],
            'security_opt': host['SecurityOpt'] or [], 'label': (config['Labels'] or {}).get('pharos.receiver.synthetic'),
        }
        receipt['isolation'] = isolation
        if (isolation['image_id'] != IMAGE or config['Image'] != IMAGE or isolation['hostname'] != 'nearto-staging' or isolation['user'] != '0:0' or isolation['network_mode'] != 'none' or not isolation['readonly_rootfs'] or isolation['binds'] or isolation['mounts'] or set(tmpfs) != {'/srv'} or not {'rw','nosuid','nodev','noexec','mode=0755'}.issubset(set(tmpfs['/srv'].split(','))) or {cap.removeprefix('CAP_') for cap in isolation['cap_add']} != {'CHOWN','FOWNER','DAC_OVERRIDE'} or {cap.removeprefix('CAP_') for cap in isolation['cap_drop']} != {'ALL'} or not any(opt in ('no-new-privileges','no-new-privileges:true') for opt in isolation['security_opt']) or isolation['label'] != 'true'):
            raise RuntimeError('isolation')
        if run(['docker', 'start', container]).returncode != 0: raise RuntimeError('start')
        payload = json.dumps({'auth': AUTH, 'password': PASSWORD}, separators=(',', ':')).encode()
        phase = 'first-receiver'
        first = run(['docker', 'exec', '-i', container, 'python3', '-c', module.RECEIVER], data=payload)
        expected = {'status': 'created', 'files': ['auth-secret', 'bootstrap-password'], 'uid': 10001, 'gid': 10001, 'mode': '0600'}
        if first.returncode != 0 or json.loads(first.stdout) != expected: raise RuntimeError('first')
        receipt['first_created'] = True
        phase = 'verify-created'
        first_verify = run(['docker', 'exec', container, 'python3', '-c', VERIFY])
        if first_verify.returncode != 0: raise RuntimeError('verify')
        first_meta = json.loads(first_verify.stdout)
        receipt['first_metadata'] = first_meta
        if first_meta != EXPECTED_META: raise RuntimeError('metadata')
        phase = 'repeat-receiver'
        repeat = run(['docker', 'exec', '-i', container, 'python3', '-c', module.RECEIVER], data=payload)
        if repeat.returncode == 0 or json.loads(repeat.stdout) != {'status': 'failed', 'stage': 'already-exists'}: raise RuntimeError('repeat')
        receipt['repeat_refused'] = True
        phase = 'verify-unchanged'
        second_verify = run(['docker', 'exec', container, 'python3', '-c', VERIFY])
        if second_verify.returncode != 0: raise RuntimeError('unchanged')
        second_meta = json.loads(second_verify.stdout)
        receipt['second_metadata'] = second_meta
        if second_meta != EXPECTED_META: raise RuntimeError('unchanged')
        receipt['contents_unchanged'] = True
        ok = True
        phase = 'complete'
    except (OSError, subprocess.TimeoutExpired, ValueError, KeyError, IndexError, RuntimeError):
        ok = False
    finally:
        if container:
            try:
                removed = run(['docker', 'rm', '-f', container])
                inspected = run(['docker', 'inspect', container])
                remaining = run(['docker', 'ps', '-aq', '--no-trunc', '--filter', f'id={container}'])
                receipt['remove_succeeded'] = removed.returncode == 0
                receipt['inspect_absent'] = inspected.returncode != 0
                receipt['ps_absent'] = remaining.returncode == 0 and not remaining.stdout.strip()
                receipt['cleaned'] = receipt['remove_succeeded'] and receipt['inspect_absent'] and receipt['ps_absent']
            except (OSError, subprocess.TimeoutExpired):
                pass
        receipt.update(status='passed' if ok and receipt['cleaned'] else 'failed', phase=phase)
        fd = os.open(report, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        with os.fdopen(fd, 'w', encoding='utf-8') as out:
            json.dump(receipt, out, indent=2); out.write('\n')
    print('Synthetic container check ' + receipt['status'] + '; see report.')
    return 0 if ok and receipt['cleaned'] else 1


if __name__ == '__main__':
    sys.exit(main())
