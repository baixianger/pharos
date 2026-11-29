#!/usr/bin/env python3
"""Reviewed-route credential relay. Defaults to dry plan; never bootstraps.

Execution requires central credential-registry run-many injection and explicit
--execute. It creates only absent Pharos private paths; any partial or uncertain
result requires operator reconciliation. Do not log stdin, environment, or SSH
output. This file is not part of the frozen build context.
"""
import argparse
import json
import os
import shlex
import subprocess
import sys

# Fixed source passed as remote program text; secret values enter only on stdin.
RECEIVER = r'''import json, os, socket, stat, sys
os.umask(0o077)
def fail(stage):
    print(json.dumps({"status":"failed", "stage":stage}), flush=True)
    sys.exit(1)
def directory(parent, name, create=False):
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    try:
        fd = os.open(name, flags, dir_fd=parent)
    except FileNotFoundError:
        if not create: raise
        os.mkdir(name, 0o700, dir_fd=parent)
        fd = os.open(name, flags, dir_fd=parent)
        os.fchown(fd, 10001, 10001)
        os.fchmod(fd, 0o700)
        os.fsync(parent)
    st = os.fstat(fd)
    if not stat.S_ISDIR(st.st_mode) or st.st_uid != 10001 or st.st_gid != 10001 or stat.S_IMODE(st.st_mode) != 0o700:
        os.close(fd); raise ValueError("directory")
    return fd
try:
    if os.geteuid() != 0: fail("privilege")
    if socket.gethostname() != "nearto-staging": fail("target")
    raw = sys.stdin.buffer.read(16385)
    if len(raw) > 16384: fail("input")
    data = json.loads(raw)
    if not isinstance(data, dict) or set(data) != {"auth", "password"}: fail("input")
    for key, minimum in (("auth",32),("password",8)):
        v=data[key]
        if not isinstance(v,str) or len(v.encode()) < minimum or len(v.encode()) > 8192 or any(c in v for c in "\r\n\0"): fail("input")
    srv=os.open('/srv', os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    srv_stat = os.fstat(srv)
    if srv_stat.st_uid != 0 or srv_stat.st_gid != 0 or stat.S_IMODE(srv_stat.st_mode) & 0o022: fail("parent")
    root=directory(srv, 'pharos', True)
    secrets=directory(root, 'secrets', True)
    data_dir=directory(root, 'data', True)
    for parent,name in ((secrets,'auth-secret'),(secrets,'bootstrap-password'),(data_dir,'data')):
        try: os.stat(name, dir_fd=parent, follow_symlinks=False)
        except FileNotFoundError: continue
        fail("already-exists")
except Exception:
    fail("preflight")
created=[]
try:
    for key,name in (("auth","auth-secret"),("password","bootstrap-password")):
        fd=os.open(name, os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW, 0o600, dir_fd=secrets)
        created.append(name)
        os.fchown(fd,10001,10001); os.fchmod(fd,0o600)
        buf=data[key].encode(); offset=0
        while offset < len(buf): offset += os.write(fd,buf[offset:])
        os.fsync(fd); st=os.fstat(fd)
        if not stat.S_ISREG(st.st_mode) or st.st_uid!=10001 or st.st_gid!=10001 or stat.S_IMODE(st.st_mode)!=0o600: raise ValueError("file")
        os.close(fd)
    os.fsync(secrets)
except Exception:
    fail("partial-or-unknown")
print(json.dumps({"status":"created", "files":["auth-secret","bootstrap-password"], "uid":10001, "gid":10001, "mode":"0600"}), flush=True)
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--execute', action='store_true', help='Deliver centrally injected credentials (requires separate approval)')
    args = parser.parse_args()
    if not args.execute:
        print('Dry plan: central run-many -> mac-mini -> nearto-staging -> private Pharos files; no action taken.')
        return 0
    auth = os.environ.get('PHAROS_SERVER_AUTH_SECRET')
    password = os.environ.get('PHAROS_BOOTSTRAP_OPERATOR_PASSWORD')
    if not auth or not password:
        print('Required registry-injected inputs are absent.', file=sys.stderr)
        return 2
    payload = json.dumps({'auth': auth, 'password': password}, separators=(',', ':')).encode()
    if len(payload) > 16384:
        print('Registry-injected inputs exceed receiver limit.', file=sys.stderr)
        return 2
    options = ['-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes', '-o', 'ConnectTimeout=8']
    target = shlex.join(['sudo', '-n', 'python3', '-c', RECEIVER])
    middle = shlex.join(['ssh', *options, 'nearto-staging', target])
    cmd = ['ssh', *options, 'mac-mini', middle]
    try:
        result = subprocess.run(cmd, input=payload, capture_output=True, timeout=45)
    except (OSError, subprocess.TimeoutExpired):
        print('Delivery outcome unknown; inspect metadata before any retry.', file=sys.stderr)
        return 1
    try:
        receipt = json.loads(result.stdout)
    except (ValueError, UnicodeDecodeError):
        print('Delivery outcome unknown; inspect metadata before any retry.', file=sys.stderr)
        return 1
    expected = {'status': 'created', 'files': ['auth-secret', 'bootstrap-password'], 'uid': 10001, 'gid': 10001, 'mode': '0600'}
    if result.returncode != 0 or receipt != expected:
        print('Delivery failed or outcome unknown; inspect metadata before any retry.', file=sys.stderr)
        return 1
    print('Created both private Pharos credential files; metadata checks passed.')
    return 0


if __name__ == '__main__':
    sys.exit(main())
