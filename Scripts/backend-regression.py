#!/usr/bin/env python3
"""Small backend test navigator: native unittest discovery and honest reports."""
import argparse
import datetime
import hashlib
import json
import os
import platform
from pathlib import Path
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
CATALOG = ROOT / 'Tests/Backend/requirements.json'
# Product promises stay required even if their last mapped test is deleted.
REQUIRED_REQUIREMENTS = {'AUTH', 'WSSESSION', 'NODE', 'PROVIDER', 'COLLAB', 'MACHINE', 'INTEGRATION', 'STORAGE', 'API', 'DELIVERY'}


def validate(catalog, root=ROOT):
    errors = []
    suites = catalog.get('suites', {})
    if not REQUIRED_REQUIREMENTS.issubset(catalog.get('requirements', {})):
        errors.append('required backend promises missing')
    if not suites or not catalog.get('profiles') or not catalog.get('requirements'):
        errors.append('empty suites, profiles or requirements')
    for name, spec in suites.items():
        kind = spec.get('kind')
        path = spec.get('directory') if kind == 'unittest' else spec.get('path')
        if kind not in ('unittest', 'external') or not isinstance(path, str) or not (root / path).exists():
            errors.append(f'{name}: invalid suite entry')
        if kind == 'unittest' and (not spec.get('pattern') or not spec.get('required') or not (root / path).is_dir()):
            errors.append(f'{name}: invalid discovery settings')
    for group in ('profiles', 'requirements'):
        for name, entry in catalog.get(group, {}).items():
            refs = entry if group == 'profiles' else entry.get('suites', [])
            if not isinstance(refs, list) or not refs or any(ref not in suites for ref in refs):
                errors.append(f'{group}/{name}: missing or invalid suite reference')
            if group == 'requirements' and (entry.get('state') not in ('implemented', 'partial', 'planned', 'blocked', 'unsupported') or not entry.get('live')):
                errors.append(f'{group}/{name}: missing state or live boundary')
    return errors


def flatten(suite):
    for test in suite:
        if isinstance(test, unittest.TestSuite):
            yield from flatten(test)
        else:
            yield test


def report_errors(report, expected_ids, required_ids=()):
    if not isinstance(report, dict): return ['missing report']
    fields = ('collected', 'executed', 'failures', 'errors', 'skipped', 'expectedFailures', 'unexpectedSuccesses')
    if any(not isinstance(report.get(k), list) or any(not isinstance(v, str) or not v for v in report[k]) for k in fields):
        return ['incomplete or invalid native report']
    collected = report.get('collected', [])
    executed = report.get('executed', [])
    errors = []
    if not expected_ids or not collected or not executed: errors.append('empty collection or execution')
    if len(set(collected)) != len(collected) or len(set(executed)) != len(executed): errors.append('duplicate IDs')
    if set(expected_ids) != set(collected) or set(collected) != set(executed): errors.append('collected/executed IDs differ')
    if not set(required_ids).issubset(collected): errors.append('required IDs missing')
    if report.get('failures') or report.get('errors') or report.get('skipped') or report.get('expectedFailures') or report.get('unexpectedSuccesses'):
        errors.append('non-passing result')
    return errors


def source_identity():
    try:
        commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
        diff = subprocess.check_output(['git', 'diff', '--binary', 'HEAD'], cwd=ROOT)
        names = subprocess.check_output(['git', 'ls-files', '--others', '--exclude-standard', '-z'], cwd=ROOT).decode().split('\0')
        untracked = {}
        for name in names:
            path = ROOT / name
            if name and path.is_symlink():
                untracked[name] = {'symlinkTargetSha256': hashlib.sha256(os.fsencode(os.readlink(path))).hexdigest()}
            elif name and path.is_file():
                untracked[name] = hashlib.sha256(path.read_bytes()).hexdigest()
        return {'commit': commit, 'trackedDiffSha256': hashlib.sha256(diff).hexdigest(), 'untrackedFiles': untracked}
    except (OSError, subprocess.SubprocessError, UnicodeError) as exc:
        return {'error': type(exc).__name__}


LINUX_INSTALLER_CLASS = "test_install_linux.LinuxInstallerTests"
MAC_INSTALLER_CLASS = "test_install_mac.MacInstallerTests"

def select_tests(suite, suite_name, system):
    tests = list(flatten(suite))
    if suite_name == "deployment" and system == "Darwin":
        return unittest.TestSuite(t for t in tests if t.id().rsplit(".", 1)[0] != LINUX_INSTALLER_CLASS)
    if suite_name == "deployment" and system == "Linux":
        return unittest.TestSuite(t for t in tests if t.id().rsplit(".", 1)[0] != MAC_INSTALLER_CLASS)
    return unittest.TestSuite(tests)


def worker(spec, suite_name):
    loader = unittest.TestLoader()
    sys.path.insert(0, str(ROOT))
    suite = loader.discover(str(ROOT / spec['directory']), pattern=spec['pattern'])
    discovered = [t.id() for t in flatten(suite)]
    suite = select_tests(suite, suite_name, platform.system())
    ids = [t.id() for t in flatten(suite)]
    required = list(spec['required'])
    if suite_name == 'deployment' and platform.system() == 'Linux':
        required.append(LINUX_INSTALLER_CLASS + '.test_signed_package_installs_and_records_the_shell_owner')
    class Result(unittest.TextTestResult):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, **kwargs); self.ids = []
        def startTest(self, test):
            self.ids.append(test.id()); super().startTest(test)
    result = unittest.TextTestRunner(stream=sys.stderr, verbosity=1, resultclass=Result).run(suite)
    report = {'collected': ids, 'executed': result.ids,
              'notApplicable': [i for i in discovered if i not in ids],
              'failures': [t.id() for t, _ in result.failures], 'errors': [t.id() for t, _ in result.errors],
              'skipped': [t.id() for t, _ in result.skipped],
              'expectedFailures': [t.id() for t, _ in result.expectedFailures],
              'unexpectedSuccesses': [t.id() for t in result.unexpectedSuccesses]}
    print(json.dumps(report))
    return 0 if not report_errors(report, ids, required) else 1


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('action', choices=['list', 'validate', 'run', '_worker'])
    p.add_argument('--profile', default='contracts')
    p.add_argument('--suite')
    p.add_argument('--output', help='New report path; required for run')
    a = p.parse_args()
    catalog = json.loads(CATALOG.read_text())
    errors = validate(catalog)
    if errors: print('\n'.join(errors), file=sys.stderr); return 2
    if a.action == 'validate': print('Catalog references valid; no tests executed.'); return 0
    if a.action == '_worker':
        if a.suite not in catalog['suites'] or catalog['suites'][a.suite]['kind'] != 'unittest': return 2
        return worker(catalog['suites'][a.suite], a.suite)
    if a.action == 'list': print(json.dumps(catalog, indent=2)); return 0
    if a.profile not in catalog['profiles'] or not a.output: print('Known --profile and new --output required', file=sys.stderr); return 2
    output = Path(a.output)
    try: fd = os.open(output, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
    except FileExistsError: print('Refusing to overwrite report', file=sys.stderr); return 2
    before = source_identity()
    results = []
    for name in catalog['profiles'][a.profile]:
        spec = catalog['suites'][name]
        if spec['kind'] != 'unittest':
            results.append({'suite': name, 'status': 'BLOCKED', 'reason': 'Run documented native CI gate in its provisioned environment; this entry does not execute it.'}); continue
        proc = subprocess.run([sys.executable, '-B', str(Path(__file__).resolve()), '_worker', '--suite', name], cwd=ROOT, capture_output=True, text=True)
        try: report = json.loads(proc.stdout)
        except (json.JSONDecodeError, TypeError): report = None
        problems = report_errors(report, report.get('collected', []) if isinstance(report, dict) else [], spec['required'])
        if proc.returncode != 0: problems.append('native runner failed')
        results.append({'suite': name, 'status': 'FAIL' if problems else 'PASS', 'errors': problems, 'native': report, 'log': proc.stderr})
    after = source_identity()
    stable = before == after and 'error' not in before
    data = {'profile': a.profile, 'timeUtc': datetime.datetime.now(datetime.timezone.utc).isoformat(),
            'sourceBefore': before, 'sourceAfter': after, 'sourceStable': stable,
            'pythonVersion': sys.version, 'catalogSha256': hashlib.sha256(CATALOG.read_bytes()).hexdigest(),
            'results': results, 'status': 'PASS' if stable and results and all(r['status']=='PASS' for r in results) else 'BLOCKED' if stable and all(r['status'] in ('PASS', 'BLOCKED') for r in results) else 'FAIL'}
    with os.fdopen(fd, 'w') as f: json.dump(data, f, indent=2); f.flush(); os.fsync(f.fileno())
    print(json.dumps({'status': data['status'], 'report': str(output), 'suites': len(results)}))
    return 0 if data['status'] == 'PASS' else 1

if __name__ == '__main__': sys.exit(main())
