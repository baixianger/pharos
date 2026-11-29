#!/usr/bin/env python3
"""Verify a built Server image in a new synthetic Linux diagnostic root.

This is an operator-invoked diagnostic, not a deployer. It never uses DNS,
existing state, registry credentials, or non-loopback networking.
"""
import argparse
import http.client as http_client
import json
import os
from pathlib import Path
import re
import secrets
import socket
import subprocess
import sys
import time
import uuid

ORIGIN = 'https://pharos.constpi.com'
HOST = 'pharos.constpi.com'
EMAIL = 'diagnostic@example.test'
LABEL = 'me.pai.pharos.diagnostic'
CONTEXT = {'root': None, 'currentCheck': 'input_validation', 'checks': [], 'http': [], 'cleanup': []}


def command(*args, capture=True, timeout=60):
    result = subprocess.run(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE if capture else subprocess.DEVNULL,
                            stderr=subprocess.PIPE, timeout=timeout, check=False, text=True)
    if result.returncode:
        raise RuntimeError('command failed: ' + Path(args[0]).name)
    return result.stdout.strip() if capture else ''


def checked_root(value):
    root = Path(value)
    if not root.is_absolute() or root == Path('/') or ',' in str(root):
        raise ValueError('diagnostic root must be an absolute path without commas')
    # Refuse traversal, symlink parents and /srv, including resolved aliases.
    if any(part in ('.', '..') for part in value.split('/')):
        raise ValueError('diagnostic root must not contain dot segments')
    if not root.parent.is_dir() or root.exists() or root.is_symlink():
        raise ValueError('parent must exist and diagnostic root must be new')
    if root.parent.resolve() != root.parent or root == Path('/srv') or Path('/srv') in root.parents:
        raise ValueError('symlink parents and /srv are forbidden')
    return root


def check_image(image):
    if not re.fullmatch(r'sha256:[0-9a-f]{64}', image):
        raise ValueError('image must be an immutable sha256 image ID')
    data = json.loads(command('docker', 'image', 'inspect', image))[0]
    if data.get('Id') != image or data.get('Os') != 'linux' or data.get('Config', {}).get('User') != '10001:10001':
        raise RuntimeError('image ID or configured runtime user does not match')


def inspect_owned(container, image, label):
    data = json.loads(command('docker', 'inspect', container))[0]
    if data.get('Id') != container or data.get('Image') != image or data.get('Config', {}).get('Labels', {}).get(LABEL) != label:
        raise RuntimeError('container ownership check failed')
    return data


def http(port, method, path, *, host=HOST, origin=ORIGIN, cookie=None, body=None, headers=None):
    connection = http_client.HTTPConnection('127.0.0.1', port, timeout=5)
    values = {'Host': host, 'Origin': origin}
    if cookie is not None:
        values['Cookie'] = cookie
    if headers:
        values.update(headers)
    payload = None
    if body is not None:
        values['Content-Type'] = 'application/json'
        payload = json.dumps(body).encode()
    attempt = {'method': method, 'path': path, 'status': None}
    CONTEXT['http'].append(attempt)
    try:
        connection.request(method, path, body=payload, headers=values)
        response = connection.getresponse()
        attempt['status'] = response.status
        raw = response.read()
        content_type = response.getheader('Content-Type', '')
        parsed = json.loads(raw) if 'application/json' in content_type and raw else raw
        return response.status, response.getheaders(), parsed
    finally:
        connection.close()


def header(headers, name):
    values = [value for key, value in headers if key.lower() == name.lower()]
    if len(values) != 1:
        raise RuntimeError('missing or repeated response header')
    return values[0]


def run(args):
    root = checked_root(args.diagnostic_root)
    if not 1024 <= args.port <= 65535:
        raise ValueError('diagnostic port must be between 1024 and 65535')
    os.mkdir(root, 0o700)
    CONTEXT['root'] = root
    CONTEXT['currentCheck'] = 'image_and_privilege_preflight'
    os.chmod(root, 0o700)
    check_image(args.image_id)
    command('sudo', '-n', 'true')
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', args.port))
    CONTEXT['currentCheck'] = 'prepare_private_state' 
    state = root / 'state-parent'
    os.mkdir(state, 0o700)
    secret_path, password_path = root / 'auth-secret', root / 'owner-password'
    secret = secrets.token_urlsafe(48)
    password = 'Synthetic-' + secrets.token_urlsafe(24)
    for path, value in ((secret_path, secret), (password_path, password)):
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(fd, 'w') as out:
            out.write(value + '\n')
    # Only these three new entries, never recursive and never the parent root.
    for path in (state, secret_path, password_path):
        command('sudo', '-n', 'chown', '10001:10001', '--', str(path))
    label = uuid.uuid4().hex
    containers = []
    results = CONTEXT['checks']
    common = ['--label', f'{LABEL}={label}', '--user', '10001:10001', '--read-only', '--cap-drop', 'ALL',
              '--security-opt', 'no-new-privileges', '--tmpfs', '/tmp:mode=1777',
              '--mount', f'type=bind,src={state},dst=/state',
              '--mount', f'type=bind,src={secret_path},dst=/run/pharos/secret,readonly']
    def create(extra, argv):
        cid = command('docker', 'create', *common, *extra, args.image_id, *argv)
        if not re.fullmatch(r'[0-9a-f]{64}', cid):
            raise RuntimeError('docker returned invalid container ID')
        containers.append(cid)
        inspect_owned(cid, args.image_id, label)
        return cid
    try:
        CONTEXT['currentCheck'] = 'bootstrap'
        bootstrap = create(['--network', 'none', '--mount', f'type=bind,src={password_path},dst=/run/pharos/password,readonly'],
            ['bootstrap', '/state/data', '/run/pharos/secret', '/run/pharos/password', EMAIL, 'Diagnostic', 'Diagnostic', 'diagnostic'])
        # Output may contain identity metadata; it is intentionally not logged.
        command('docker', 'start', '-a', bootstrap, capture=False, timeout=180)
        inspect_owned(bootstrap, args.image_id, label)
        exit_code = command('docker', 'inspect', '--format', '{{.State.ExitCode}}', bootstrap)
        if exit_code != '0':
            raise RuntimeError('bootstrap failed')
        results.append({'check': 'bootstrap', 'status': 'pass'})
        server = create(['--network', 'host'], ['serve', '/state/data', '/opt/pharos/web', '/run/pharos/secret', f'127.0.0.1:{args.port}'])
        def start():
            inspect_owned(server, args.image_id, label)
            command('docker', 'start', server)
            for _ in range(60):
                try:
                    status, _, _ = http(args.port, 'GET', '/ready')
                    if status == 200 and inspect_owned(server, args.image_id, label).get('State', {}).get('Running') is True:
                        return
                except (OSError, http_client.HTTPException):
                    pass
                time.sleep(0.5)
            raise RuntimeError('readiness did not pass')
        def login():
            status, headers, _ = http(args.port, 'POST', '/auth/sign-in/email', body={'email': EMAIL, 'password': password})
            if status != 200:
                raise RuntimeError('synthetic sign-in failed')
            cookies = [value for key, value in headers if key.lower() == 'set-cookie' and value.startswith('__Secure-better-auth.session_token=')]
            if len(cookies) != 1:
                raise RuntimeError('secure session cookie missing or repeated')
            parts = cookies[0].split(';')
            if not parts[0].startswith('__Secure-better-auth.session_token=') or not {'secure', 'httponly', 'samesite=lax', 'path=/'}.issubset({x.strip().lower() for x in parts[1:]}):
                raise RuntimeError('secure session cookie attributes failed')
            return parts[0]
        def logout(cookie):
            status, _, _ = http(args.port, 'POST', '/auth/sign-out', cookie=cookie, body={})
            if status != 200 or http(args.port, 'GET', '/api/v1/me', cookie=cookie)[0] != 401:
                raise RuntimeError('logout verification failed')
        CONTEXT['currentCheck'] = 'startup_and_routes'
        start()
        if http(args.port, 'GET', '/health')[0] != 200 or http(args.port, 'GET', '/health', host='evil.invalid')[0] != 400:
            raise RuntimeError('health or Host check failed')
        for static_path in ('/device', '/workspace'):
            status, headers, body = http(args.port, 'GET', static_path)
            if status != 200 or b'<html' not in body.lower() or 'text/html' not in header(headers, 'Content-Type'):
                raise RuntimeError('SPA deep-link check failed')
        for absent_path in ('/api/not-a-route', '/auth/not-a-route'):
            status, headers, body = http(args.port, 'GET', absent_path)
            if status != 404 or (isinstance(body, bytes) and b'<html' in body.lower()):
                raise RuntimeError('unknown API or auth route check failed')
        signup_status, _, _ = http(args.port, 'POST', '/auth/sign-up/email', body={'email': 'forbidden@example.test', 'password': password, 'name': 'Forbidden'})
        if signup_status not in (404, 405):
            raise RuntimeError('public signup was not denied as expected')
        CONTEXT['currentCheck'] = 'login_project_logout'
        cookie = login()
        if http(args.port, 'GET', '/api/v1/me', cookie=cookie)[0] != 200:
            raise RuntimeError('authenticated principal read failed')
        status, _, tenants = http(args.port, 'GET', '/api/v1/tenants', cookie=cookie)
        if status != 200 or not isinstance(tenants, dict) or len(tenants.get('tenants', [])) != 1:
            raise RuntimeError('tenant read failed')
        tenant = tenants['tenants'][0]['tenantId']
        path = '/api/v1/tenants/' + tenant + '/projects'
        project_body = {'name': 'Diagnostic Project', 'location': {'hostId': 'synthetic-host', 'path': '/diagnostic/work'}}
        if http(args.port, 'POST', path, origin='https://evil.invalid', cookie=cookie, body=project_body,
                headers={'Idempotency-Key': 'diagnostic-denied'})[0] != 403:
            raise RuntimeError('untrusted Origin was not denied')
        status, _, before_projects = http(args.port, 'GET', path, cookie=cookie)
        if status != 200 or before_projects.get('projects') != []:
            raise RuntimeError('untrusted Origin changed Project state')
        status, _, project = http(args.port, 'POST', path, cookie=cookie, body=project_body,
                                  headers={'Idempotency-Key': 'diagnostic-create'})
        if status != 201 or not isinstance(project, dict) or not project.get('projectId'):
            raise RuntimeError('project registration failed')
        project_id = project['projectId']
        logout(cookie)
        results.extend([{'check': 'ready_host_origin_cookie_login_project_logout', 'status': 'pass'}])
        CONTEXT['currentCheck'] = 'graceful_stop_and_restart'
        inspect_owned(server, args.image_id, label)
        command('docker', 'stop', '--time', '20', server, timeout=30)
        stopped = inspect_owned(server, args.image_id, label)
        if stopped.get('State', {}).get('Running') is not False or stopped.get('State', {}).get('ExitCode') != 0:
            raise RuntimeError('server did not stop gracefully')
        start()
        cookie = login()
        status, _, projects = http(args.port, 'GET', path, cookie=cookie)
        if status != 200 or not any(item.get('projectId') == project_id for item in projects.get('projects', [])):
            raise RuntimeError('project persistence check failed')
        logout(cookie)
        results.append({'check': 'restart_project_persistence_logout', 'status': 'pass'})
        CONTEXT['currentCheck'] = 'cleanup'
    finally:
        cleanup_failed = False
        for cid in reversed(containers):
            try:
                inspect_owned(cid, args.image_id, label)
                command('docker', 'rm', '-f', cid, timeout=30)
                CONTEXT['cleanup'].append({'container': cid, 'result': 'removed'})
            except Exception:
                CONTEXT['cleanup'].append({'container': cid, 'result': 'failed'})
                cleanup_failed = True
        if cleanup_failed:
            raise RuntimeError('owned container cleanup failed')
    CONTEXT['currentCheck'] = 'complete'
    write_report(args, 'pass')
    print('Synthetic image checks passed; diagnostic data and report retained.')


def write_report(args, outcome):
    root = CONTEXT['root']
    if root is None:
        return
    report = {'outcome': outcome, 'imageId': args.image_id, 'diagnosticPort': args.port,
              'currentCheck': CONTEXT['currentCheck'], 'checks': CONTEXT['checks'],
              'http': CONTEXT['http'], 'cleanup': CONTEXT['cleanup'],
              'scope': 'synthetic loopback HTTP; no public TLS or deployment validation'}
    report_path = root / 'diagnostic-result.json'
    fd = os.open(report_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, 'w') as out:
        json.dump(report, out, indent=2)
        out.write('\n')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--image-id', required=True, help='immutable sha256 Docker image ID')
    parser.add_argument('--diagnostic-root', required=True, help='new absolute private root outside /srv')
    parser.add_argument('--port', required=True, type=int, help='unused host loopback port, 1024–65535')
    args = parser.parse_args()
    try:
        run(args)
    except Exception as exc:
        # Never echo subprocess output, HTTP bodies or credential values.
        try:
            write_report(args, 'failed')
        except Exception:
            print('Could not save diagnostic failure report.', file=sys.stderr)
        print(f'Diagnostic stopped: {type(exc).__name__}', file=sys.stderr)
        return 1
    return 0

if __name__ == '__main__':
    sys.exit(main())
