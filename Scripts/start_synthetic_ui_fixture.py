#!/usr/bin/env python3
"""Start one isolated same-origin synthetic Host from an explicit binary and Web dist."""
import argparse
import hashlib
import http.cookiejar
import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import subprocess
import time
import urllib.error
import urllib.request


def digest(path):
    h = hashlib.sha256()
    with path.open('rb') as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b''):
            h.update(chunk)
    return h.hexdigest()


def files(root):
    result = {}
    for path in sorted(root.rglob('*')):
        if path.is_symlink():
            raise RuntimeError('symlink is not allowed in fixture Web dist')
        if path.is_file():
            result[path.relative_to(root).as_posix()] = digest(path)
    return result


def private(path, value):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, 'w') as output:
        output.write(value + '\n')


def validate_channels_response(response):
    if response.status != 200 or response.headers.get_content_type() != 'application/json':
        raise RuntimeError('Channels API did not return JSON success')
    cache_directives = {directive.strip().lower() for directive in response.headers.get('Cache-Control', '').split(',')}
    if 'no-store' not in cache_directives:
        raise RuntimeError('Channels API response is not no-store')
    try:
        data = json.load(response)
    except (ValueError, UnicodeDecodeError) as error:
        raise RuntimeError('Channels API returned invalid JSON') from error
    if not isinstance(data, dict) or not isinstance(data.get('channels'), list) or any(
        not isinstance(channel, dict) or not isinstance(channel.get('id'), str)
        or not isinstance(channel.get('name'), str) for channel in data['channels']
    ):
        raise RuntimeError('Channels API returned invalid structure')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', type=Path, required=True, help='existing private fixture directory containing only the captured host and metadata')
    parser.add_argument('--host-sha256', required=True)
    parser.add_argument('--dist', type=Path, required=True)
    parser.add_argument('--hostname', choices=('127.0.0.1', 'localhost'), default='127.0.0.1', help='browser origin hostname; the listener remains on IPv4 loopback')
    parser.add_argument('--collaboration-mode', choices=('legacy-init', 'preprovisioned'), default='legacy-init', help='initialize legacy collaboration or verify a preprovisioned store')
    args = parser.parse_args()
    root, dist = args.root.resolve(strict=True), args.dist.resolve(strict=True)
    binary = root / 'pharos-server-host'
    if not binary.is_file() or binary.is_symlink() or digest(binary) != args.host_sha256:
        raise RuntimeError('captured host binary does not match expected hash')
    if root.stat().st_mode & 0o077 or not (dist / 'index.html').is_file():
        raise RuntimeError('fixture root must be private and dist must contain index.html')
    for name in ('web', 'data', 'auth', 'password', 'bootstrap.json', 'host.log', 'fixture.json'):
        if (root / name).exists() or (root / name).is_symlink():
            raise RuntimeError('fixture output already exists: ' + name)
    before = files(dist)
    shutil.copytree(dist, root / 'web', symlinks=False)
    copied = files(root / 'web')
    if before != copied or before != files(dist):
        raise RuntimeError('Web dist changed during capture')
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        port = listener.getsockname()[1]
    if port in (18790, 49391):
        raise RuntimeError('reserved port selected; choose a fresh fixture root and retry')
    origin = f'http://{args.hostname}:{port}'
    env = {'PATH': '/usr/bin:/bin', 'PHAROS_PUBLIC_ORIGIN': origin}
    private(root / 'auth', secrets.token_urlsafe(48))
    password = secrets.token_urlsafe(32)
    private(root / 'password', password)
    bootstrap = subprocess.run([str(binary), 'bootstrap-local', str(root / 'data'), str(root / 'auth'), str(root / 'password'), 'fixture@example.test', 'Fixture', 'Synthetic', 'synthetic'], env=env, capture_output=True, text=True)
    (root / 'bootstrap.log').write_text(bootstrap.stdout + bootstrap.stderr)
    if bootstrap.returncode:
        raise RuntimeError('bootstrap failed; see private fixture log')
    state = json.loads(bootstrap.stdout)
    (root / 'bootstrap.json').write_text(json.dumps(state, indent=2) + '\n')
    # This fixture covers identity and hosted Channels only. Other stores and
    # worker configuration require separate, source-bound acceptance.
    operations = [('init-collaboration', state['tenant_id'])] if args.collaboration_mode == 'legacy-init' else []
    with (root / 'initialization.log').open('w') as log:
        for op in operations:
            command = [str(binary), op[0], str(root / 'data'), *op[1:]]
            # Administrative commands use the normal HostConfig validator; they
            # do not open a listener and must not inherit the loopback origin.
            result = subprocess.run(command, env={'PATH': '/usr/bin:/bin'}, stdout=log, stderr=subprocess.STDOUT)
            if result.returncode:
                raise RuntimeError('synthetic initialization failed: ' + op[0])
    log = (root / 'host.log').open('w')
    process = subprocess.Popen([str(binary), 'serve-local', str(root / 'data'), str(root / 'web'), str(root / 'auth'), f'127.0.0.1:{port}'], env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
    try:
        direct = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        for _ in range(100):
            if process.poll() is not None:
                raise RuntimeError('Host exited before readiness')
            try:
                with direct.open(origin + '/ready', timeout=1) as response:
                    if response.status == 200:
                        break
            except (urllib.error.URLError, TimeoutError):
                time.sleep(0.1)
        else:
            raise RuntimeError('Host readiness timed out')
        jar = http.cookiejar.CookieJar()
        client = urllib.request.build_opener(urllib.request.ProxyHandler({}), urllib.request.HTTPCookieProcessor(jar))
        payload = json.dumps({'email':'fixture@example.test','password':password}).encode()
        request = urllib.request.Request(origin + '/auth/sign-in/email', data=payload, headers={'Content-Type':'application/json','Origin':origin}, method='POST')
        with client.open(request, timeout=5) as response:
            if response.status != 200 or not list(jar):
                raise RuntimeError('synthetic cookie login failed')
        with client.open(origin + '/api/v1/me', timeout=5) as response:
            if response.status != 200 or json.load(response).get('id') != state['owner_id']:
                raise RuntimeError('cookie-authenticated identity failed')
        if args.collaboration_mode == 'preprovisioned':
            with client.open(origin + '/api/v1/tenants/' + state['tenant_id'] + '/channels', timeout=5) as response:
                validate_channels_response(response)
        with client.open(origin + '/', timeout=5) as response:
            if response.status != 200 or response.read() != (root / 'web/index.html').read_bytes():
                raise RuntimeError('same-origin Web index did not match captured dist')
        metadata = {'origin':origin,'pid':process.pid,'hostSha256':digest(binary),'webFiles':before,'ready':True,'cookieLoginVerified':True,'sameOriginIndexVerified':True,'workerConfigured':False}
        (root / 'fixture.json').write_text(json.dumps(metadata, indent=2, sort_keys=True) + '\n')
        print(json.dumps({'origin':origin,'pid':process.pid,'hostSha256':metadata['hostSha256'],'webFileCount':len(before),'ready':True,'cookieLoginVerified':True,'sameOriginIndexVerified':True,'workerConfigured':False}))
    except Exception:
        process.terminate()
        process.wait(timeout=10)
        raise

if __name__ == '__main__':
    main()
