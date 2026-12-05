#!/usr/bin/env python3
"""Exercise the real Linux user service against a disposable local Server.

Run only on an isolated CI host with a working systemd user manager. Secrets,
Node identity and the Server database are generated in a private temporary home.
"""
import argparse
import contextlib
import hashlib
import http.cookiejar
import json
import os
from pathlib import Path
import pty
import re
import secrets
import select
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request

repo = Path(__file__).resolve().parents[2]
binary = (repo / 'rust/target/debug/pharos').resolve()
server_binary = (repo / 'rust/target/debug/pharos-server-host').resolve()
helper = repo / 'Scripts/pharos-node'
def run(report):
    report['stage'] = 'preflight'
    assert sys.platform == 'linux' and binary.is_file() and server_binary.is_file()
    subprocess.run(['systemctl', '--user', 'show-environment'], check=True, stdout=subprocess.DEVNULL)
    with tempfile.TemporaryDirectory(prefix='pharos-service-acceptance-') as tmp:
        root = Path(tmp)
        root.chmod(0o700)
        home = root / 'home'
        home.mkdir(mode=0o700)
        node = home / 'node with spaces %'
        web = repo / 'apps/web/dist'
        assert (web / 'index.html').is_file(), 'built Web artifact missing'
        secret, password = root / 'secret', root / 'password'
        for path in (secret, password):
            path.write_text(secrets.token_urlsafe(48))
            path.chmod(0o600)
        env = os.environ.copy()
        # systemd resolves user units from the account's real configuration directory.
        config = Path.home() / '.config'
        env.update(XDG_CONFIG_HOME=str(config), PHAROS_NODE_HOME=str(node),
                   PHAROS_BINARY=str(binary))
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        origin = f'http://127.0.0.1:{port}'
        env['PHAROS_PUBLIC_ORIGIN'] = origin
        process = setup = None
        master = None
        unit = config / 'systemd/user/pharos-node.service'
        assert not unit.exists() and not unit.is_symlink(), 'existing Pharos service'
        try:
            report['stage'] = 'bootstrap'
            bootstrap = subprocess.run([str(server_binary), 'bootstrap-local', str(root/'server'),
                                        str(secret), str(password), 'owner@example.test', 'Owner',
                                        'Acceptance', 'acceptance'], env=env, check=True,
                                       capture_output=True, text=True)
            tenant = json.loads(bootstrap.stdout)['tenant_id']
            report['stage'] = 'server_start'
            process = subprocess.Popen([str(server_binary), 'serve-local', str(root/'server'), str(web),
                                        str(secret), f'127.0.0.1:{port}'], env=env,
                                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            jar = http.cookiejar.CookieJar()
            client = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar))
            def call(path, body=None):
                request = urllib.request.Request(origin+path,
                    data=None if body is None else json.dumps(body).encode(),
                    headers={'Origin': origin, 'Content-Type': 'application/json'})
                with client.open(request, timeout=5) as response:
                    return json.load(response)
            def wait(predicate, seconds=90):
                deadline = time.monotonic() + seconds
                while time.monotonic() < deadline:
                    try:
                        result = predicate()
                        if result: return result
                    except (OSError, ValueError):
                        pass
                    time.sleep(.5)
                raise RuntimeError('timed out waiting for service state')
            wait(lambda: urllib.request.urlopen(origin+'/ready', timeout=2).status == 200)
            call('/auth/sign-in/email', {'email':'owner@example.test', 'password':password.read_text()})
            report['stage'] = 'enrollment'
            master, slave = pty.openpty()
            setup = subprocess.Popen(['bash', str(helper), 'setup', '--base-url', origin,
                                      '--origin', origin, '--tenant', tenant], stdin=slave,
                                     stdout=slave, stderr=slave, env=env, start_new_session=True)
            os.close(slave)
            output = ''
            approved = confirmed = False
            deadline = time.monotonic() + 180
            while setup.poll() is None and time.monotonic() < deadline:
                if select.select([master], [], [], .25)[0]:
                    try: output += os.read(master, 16384).decode(errors='replace')
                    except OSError: break
                match = re.search(r'Open \S+ and enter code ([A-Za-z0-9-]+)', output)
                if match and not approved:
                    code = match.group(1)
                    call('/auth/device?user_code='+urllib.parse.quote(code))
                    call('/auth/device/approve', {'userCode':code})
                    approved = True
                    report['deviceApproved'] = True
                if not confirmed and 'Enroll this machine in tenant' in output and '[y/N]' in output:
                    os.write(master, b'y\n')
                    confirmed = True
                    report['enrollmentConfirmed'] = True
            if setup.poll() is None: raise RuntimeError('setup timed out')
            report['setupExit'] = setup.wait()
            assert report['setupExit'] == 0 and approved and confirmed, 'setup or enrollment failed'
            report['stage'] = 'service_online'
            def show(property):
                return subprocess.check_output(['systemctl','--user','show','pharos-node.service',
                                                '--property='+property,'--value'], text=True).strip()
            assert show('ActiveState') == 'active' and show('UnitFileState') == 'enabled'
            original_pid = int(show('MainPID'))
            assert original_pid > 1
            report['servicePid'] = original_pid
            subprocess.run(['bash', str(helper), 'status'], env=env, check=True, stdout=subprocess.DEVNULL)
            node_id = json.loads((node/'config/pharos/node/device.json').read_text())['nodeId']
            def server_online():
                nodes = call(f'/api/v1/tenants/{tenant}/nodes')['nodes']
                match = next((item for item in nodes if item['nodeId'] == node_id), None)
                capabilities = call(f'/api/v1/tenants/{tenant}/nodes/'+urllib.parse.quote(node_id, safe='')+'/capabilities')
                return match is not None and match['presence'] == 'recent' and capabilities['online'] is True
            wait(server_online)
            report['authenticatedHeartbeat'] = True
            # setup has exited: the actual service and authenticated heartbeat must survive it.
            assert setup.poll() == 0 and os.kill(original_pid, 0) is None
            report['survivedSetupExit'] = True
            report['stage'] = 'connector_recovery'
            receipt = node/'connection.json'
            old_connector = json.loads(receipt.read_text())['pid']
            os.kill(old_connector, signal.SIGKILL)
            wait(lambda: int(show('MainPID')) not in (0, original_pid), seconds=75)
            wait(lambda: subprocess.run(['bash', str(helper), 'status'], env=env,
                                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0,
                 seconds=120)
            new_connector = json.loads(receipt.read_text())['pid']
            assert new_connector != old_connector
            wait(server_online)
            report['connectorRecovered'] = True
            report['recoveredServicePid'] = int(show('MainPID'))
            report['stage'] = 'uninstall'
            subprocess.run(['bash', str(helper), 'uninstall'], env=env, check=True)
            assert show('ActiveState') in ('inactive', 'failed')
            assert not unit.exists() and (node/'config/pharos/node/device.json').is_file()
            report['uninstallPreservedIdentity'] = True
            report['stage'] = 'complete'
            print('PASS: real Linux user service enrolled, survived setup exit, recovered and uninstalled')
        finally:
            if setup and setup.poll() is None:
                os.killpg(setup.pid, signal.SIGTERM)
                setup.wait(timeout=10)
            if unit.is_file() and ('# Pharos Node home: '+str(node)) in unit.read_text():
                subprocess.run(['bash', str(helper), 'uninstall'], env=env, check=False, timeout=40)
            if process and process.poll() is None:
                process.terminate()
                process.wait(timeout=10)
            if master is not None:
                with contextlib.suppress(OSError): os.close(master)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--report', required=True, type=Path)
    args = parser.parse_args()
    if not args.report.is_absolute():
        parser.error('--report must be an absolute path')
    report = {'sourceCommit': None, 'serverSha256': None, 'cliSha256': None,
              'setupExit': None, 'deviceApproved': False, 'enrollmentConfirmed': False,
              'servicePid': None, 'authenticatedHeartbeat': False, 'survivedSetupExit': False,
              'connectorRecovered': False, 'recoveredServicePid': None,
              'uninstallPreservedIdentity': False, 'logout': 'not tested',
              'physicalReboot': 'not tested', 'stage': 'initialization',
              'errorType': None, 'success': False}
    exit_code = 1
    try:
        report['sourceCommit'] = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()
        for key, path in (('serverSha256', server_binary), ('cliSha256', binary)):
            report[key] = hashlib.sha256(path.read_bytes()).hexdigest()
        run(report)
        report['success'] = True
        exit_code = 0
    except Exception as error:
        report['errorType'] = type(error).__name__
        print('Linux service acceptance failed at '+report['stage']+' ('+report['errorType']+')', file=sys.stderr)
    finally:
        args.report.parent.mkdir(parents=True, exist_ok=True)
        args.report.write_text(json.dumps(report, indent=2)+'\n')
    sys.exit(exit_code)
