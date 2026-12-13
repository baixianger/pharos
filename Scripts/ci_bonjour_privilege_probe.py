#!/usr/bin/env python3
"""Compare one unchanged native Bonjour test under runner and root identities.

The report contains only allowlisted counts and static classifications; child
output, arguments, interface names, addresses and identities are never saved.
"""
import hashlib
import json
import os
import platform
import re
import socket
import subprocess
import sys
from pathlib import Path

TEST = 'ordinary_bonjour_discovery_does_not_enroll_or_select_routes'
EVENTS = ('browse_started', 'service_found', 'service_resolved',
          'candidate_accepted', 'candidate_rejected', 'browse_finished')


def summarize(output, code, timed_out=False):
    text = output.decode('utf-8', errors='replace')
    counts = {event: len(re.findall(r'(?m)^.*\bpharos_lan_probe:\s+' + event + r'(?:\s|$)', text)) for event in EVENTS}
    passed = re.search(r'(?m)^test result: ok\. 1 passed; 0 failed; 0 ignored;', text) is not None
    failed = re.search(r'(?m)^test result: FAILED\. 0 passed; 1 failed;', text) is not None
    diagnostic = ('discovery_missing' if 'actual B advertisement not discovered:' in text else
                  'cli_failed' if 'fixture_cli_failure=' in text else 'none')
    return {'exit': code, 'timeout': timed_out, 'one_passed': passed,
            'one_failed': failed, 'failure_class': diagnostic, 'events': counts,
            'subscriber_initialized': 'fixture_lan_probe_subscriber_initialized=true' in text}


def interfaces():
    names = [name for _, name in socket.if_nameindex()]
    buckets = {'loopback': 0, 'en_prefix': 0, 'tunnel': 0, 'apple_peer': 0, 'bridge': 0, 'other': 0}
    for name in names:
        bucket = ('loopback' if name.startswith('lo') else 'en_prefix' if name.startswith('en') else
                  'tunnel' if name.startswith(('utun', 'ipsec', 'tun')) else
                  'apple_peer' if name.startswith(('awdl', 'llw')) else
                  'bridge' if name.startswith(('bridge', 'vmenet')) else 'other')
        buckets[bucket] += 1
    return buckets


def build_binary():
    command = ['cargo', 'test', '--locked', '--manifest-path', 'rust/Cargo.toml', '-p', 'pharos-cli',
               '--test', 'pairing_live', '--no-run', '--message-format=json']
    result = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=600)
    if result.returncode:
        raise RuntimeError('build_failed')
    executables = []
    for line in result.stdout.splitlines():
        try: item = json.loads(line)
        except (ValueError, UnicodeDecodeError): continue
        if (item.get('reason') == 'compiler-artifact' and item.get('target', {}).get('name') == 'pairing_live'
                and item.get('profile', {}).get('test') and item.get('executable')):
            executables.append(item['executable'])
    if len(executables) != 1 or not Path(executables[0]).is_file():
        raise RuntimeError('binary_not_unique')
    return executables[0]


def run_one(binary, root):
    args = ([ '/usr/bin/sudo', '-n', '--' ] if root else []) + [binary, TEST, '--exact', '--nocapture']
    try:
        result = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=120)
        return summarize(result.stdout, result.returncode)
    except subprocess.TimeoutExpired as e:
        return summarize(e.stdout or b'', None, timed_out=True)


def main():
    # Cargo.lock is committed and cargo is invoked with --locked.
    lock = Path('rust/Cargo.lock').read_text(encoding='utf-8')
    match = re.search(r'(?m)^name = "mdns-sd"\nversion = "([0-9.]+)"$', lock)
    if not match: raise RuntimeError('mdns_version_missing')
    binary = build_binary()
    build = subprocess.check_output(['/usr/bin/sw_vers', '-buildVersion'], timeout=5).decode().strip()
    if not re.fullmatch(r'[A-Za-z0-9]+', build): raise RuntimeError('os_build_invalid')
    digest = hashlib.sha256(Path(binary).read_bytes()).hexdigest()
    source = os.environ.get('GITHUB_SHA', '')
    if not re.fullmatch(r'[0-9a-f]{40}', source): raise RuntimeError('source_sha_missing')
    result = {'schema': 1, 'macos_version': platform.mac_ver()[0], 'macos_build': build,
              'mdns_sd_version': match.group(1), 'binary_sha256': digest, 'source_sha': source,
              'runner_is_root': os.geteuid() == 0, 'interface_counts': interfaces(),
              'ordinary': run_one(binary, False), 'sudo': run_one(binary, True)}
    if hashlib.sha256(Path(binary).read_bytes()).hexdigest() != digest:
        raise RuntimeError('binary_changed')
    Path(sys.argv[1]).write_text(json.dumps(result, sort_keys=True, indent=2) + '\n', encoding='utf-8')
    print('Bonjour privilege comparison: sanitized report written')


if __name__ == '__main__':
    try: main()
    except (OSError, RuntimeError, subprocess.SubprocessError):
        print('Bonjour privilege comparison: setup failed', file=sys.stderr)
        sys.exit(1)
