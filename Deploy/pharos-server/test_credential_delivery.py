#!/usr/bin/env python3
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import sys
import unittest
from unittest import mock

spec = importlib.util.spec_from_file_location('delivery', Path(__file__).with_name('credential_delivery.py'))
delivery = importlib.util.module_from_spec(spec)
spec.loader.exec_module(delivery)

class RelayTests(unittest.TestCase):
    def invoke(self, arguments, env, outcome=None):
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(sys, 'argv', ['delivery', *arguments]), mock.patch.dict(delivery.os.environ, env, clear=True), mock.patch.object(delivery.subprocess, 'run', side_effect=outcome) as run, contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            status = delivery.main()
        return status, run, out.getvalue(), err.getvalue()

    def test_default_is_noop(self):
        status, run, _, _ = self.invoke([], {})
        self.assertEqual(status, 0)
        run.assert_not_called()

    def test_missing_registry_inputs_do_not_connect(self):
        status, run, _, _ = self.invoke(['--execute'], {})
        self.assertEqual(status, 2)
        run.assert_not_called()

    def test_secret_stays_in_stdin_and_exact_receipt_required(self):
        auth = 'synthetic-auth-' + 'x' * 40
        password = 'synthetic-password-' + 'y' * 20
        env = {'PHAROS_SERVER_AUTH_SECRET': auth, 'PHAROS_BOOTSTRAP_OPERATOR_PASSWORD': password}
        receipt = {'status': 'created', 'files': ['auth-secret', 'bootstrap-password'], 'uid': 10001, 'gid': 10001, 'mode': '0600'}
        result = subprocess.CompletedProcess([], 0, json.dumps(receipt).encode(), b'')
        status, run, out, err = self.invoke(['--execute'], env, [result])
        self.assertEqual(status, 0)
        self.assertEqual(json.loads(run.call_args.kwargs['input']), {'auth': auth, 'password': password})
        rendered = str(run.call_args.args) + out + err
        self.assertNotIn(auth, rendered)
        self.assertNotIn(password, rendered)
        self.assertIn('nearto-staging', rendered)
        self.assertIn('mac-mini', rendered)
        self.assertIn('StrictHostKeyChecking=yes', rendered)

    def test_timeout_or_bad_receipt_is_unknown_without_output_leak(self):
        env = {'PHAROS_SERVER_AUTH_SECRET': 'a' * 40, 'PHAROS_BOOTSTRAP_OPERATOR_PASSWORD': 'b' * 20}
        for result in (subprocess.TimeoutExpired('ssh', 45), subprocess.CompletedProcess([], 1, b'not-json', b'synthetic remote sensitive output')):
            status, run, out, err = self.invoke(['--execute'], env, result if isinstance(result, Exception) else [result])
            self.assertEqual(status, 1)
            self.assertIn('unknown', err.lower())
            self.assertNotIn('synthetic remote sensitive output', out + err)
            self.assertEqual(run.call_count, 1)

if __name__ == '__main__':
    unittest.main()

# Execute the actual fixed receiver source with filesystem calls confined to a
# synthetic project-local tree. No operation is forwarded to real /srv.
class ReceiverExecutionTests(unittest.TestCase):
    def setUp(self):
        import os
        import tempfile
        self.os = os
        evidence = Path(__file__).resolve().parents[2] / 'internal/evidence/2026-11-22-beiou-deployment/packaging'
        evidence.mkdir(parents=True, exist_ok=True)
        self.temp = tempfile.TemporaryDirectory(prefix='receiver-synthetic-', dir=evidence)
        self.addCleanup(self.temp.cleanup)
        self.srv = Path(self.temp.name) / 'srv'
        for path in (self.srv, self.srv / 'pharos', self.srv / 'pharos/secrets', self.srv / 'pharos/data'):
            path.mkdir(mode=0o700, parents=True, exist_ok=True)
            path.chmod(0o700)
        self.opened = {}
        self.wrong_uid = None
        self.wrong_gid = None
        self.hostname = 'nearto-staging'
        self.fail_second = False
        self.real_open = os.open
        self.real_fstat = os.fstat
        self.real_fchown = os.fchown
        self.calls = []

    def execute_receiver(self, payload=None):
        import socket
        from types import SimpleNamespace
        fake = self
        class Input:
            buffer = io.BytesIO(payload if payload is not None else json.dumps({'auth': 'a' * 40, 'password': 'b' * 20}).encode())
        def isolated_open(path, flags, mode=0o777, *, dir_fd=None):
            fake.calls.append(str(path))
            if path == '/srv' and dir_fd is None:
                fd = fake.real_open(str(fake.srv), flags, mode)
                fake.opened[fd] = fake.srv
                return fd
            if dir_fd not in fake.opened or Path(path).is_absolute() or '..' in Path(path).parts:
                raise AssertionError('unconfined open')
            target = fake.opened[dir_fd] / str(path)
            if fake.fail_second and str(path) == 'bootstrap-password' and flags & fake.os.O_CREAT:
                raise OSError('synthetic second write failure')
            fd = fake.real_open(path, flags, mode, dir_fd=dir_fd)
            fake.opened[fd] = target
            return fd
        def fake_fstat(fd):
            st = fake.real_fstat(fd)
            path = fake.opened.get(fd)
            if path is None: raise AssertionError('untracked fstat')
            uid = 0 if path == fake.srv else 10001
            if path == fake.wrong_uid: uid = 10002
            gid = 0 if path == fake.srv else 10001
            if path == fake.wrong_gid: gid = 10002
            return SimpleNamespace(st_mode=st.st_mode, st_uid=uid, st_gid=gid)
        def fake_fchown(fd, uid, gid):
            if fd not in fake.opened or (uid, gid) != (10001, 10001): raise AssertionError('unconfined chown')
        stdout = io.StringIO()
        with mock.patch.object(sys, 'stdin', Input()), contextlib.redirect_stdout(stdout), mock.patch.object(self.os, 'open', side_effect=isolated_open), mock.patch.object(self.os, 'fstat', side_effect=fake_fstat), mock.patch.object(self.os, 'fchown', side_effect=fake_fchown), mock.patch.object(self.os, 'geteuid', return_value=0), mock.patch.object(socket, 'gethostname', return_value=self.hostname):
            try: exec(compile(delivery.RECEIVER, '<synthetic-receiver>', 'exec'), {})
            except SystemExit as error: exit_code = error.code
            else: exit_code = 0
        for fd in self.opened:
            try: self.os.close(fd)
            except OSError: pass
        self.opened.clear()
        return exit_code, json.loads(stdout.getvalue())

    def test_valid_receiver_writes_only_synthetic_tree(self):
        code, result = self.execute_receiver()
        self.assertEqual(code, 0)
        self.assertEqual(result['status'], 'created')
        self.assertEqual((self.srv / 'pharos/secrets/auth-secret').stat().st_mode & 0o777, 0o600)
        self.assertTrue((self.srv / 'pharos/secrets/bootstrap-password').is_file())
        self.assertEqual(self.calls.count('/srv'), 1)  # intercepted, never opened at real /srv

    def test_existing_file_refuses_both_writes(self):
        (self.srv / 'pharos/secrets/auth-secret').write_text('synthetic-existing')
        code, result = self.execute_receiver()
        self.assertEqual((code, result['stage']), (1, 'already-exists'))
        self.assertEqual((self.srv / 'pharos/secrets/auth-secret').read_text(), 'synthetic-existing')
        self.assertFalse((self.srv / 'pharos/secrets/bootstrap-password').exists())

    def test_symlink_directory_refused(self):
        (self.srv / 'pharos/secrets').rmdir()
        (self.srv / 'pharos/secrets').symlink_to(self.srv / 'pharos/data', target_is_directory=True)
        code, result = self.execute_receiver()
        self.assertEqual((code, result['stage']), (1, 'preflight'))
        self.assertFalse((self.srv / 'pharos/data/auth-secret').exists())

    def test_existing_file_symlink_is_refused(self):
        victim = self.srv / 'pharos/data/victim'
        victim.write_text('synthetic-unmodified')
        (self.srv / 'pharos/secrets/auth-secret').symlink_to(victim)
        code, result = self.execute_receiver()
        self.assertEqual((code, result['stage']), (1, 'already-exists'))
        self.assertEqual(victim.read_text(), 'synthetic-unmodified')

    def test_wrong_uid_and_mode_refused(self):
        self.wrong_uid = self.srv / 'pharos/secrets'
        self.assertEqual(self.execute_receiver()[1]['stage'], 'preflight')
        self.wrong_uid = None
        self.wrong_gid = self.srv / 'pharos/secrets'
        self.assertEqual(self.execute_receiver()[1]['stage'], 'preflight')
        self.wrong_gid = None
        (self.srv / 'pharos/secrets').chmod(0o750)
        self.assertEqual(self.execute_receiver()[1]['stage'], 'preflight')
        self.assertFalse((self.srv / 'pharos/secrets/auth-secret').exists())

    def test_root_owned_755_srv_is_accepted(self):
        self.srv.chmod(0o755)
        self.assertEqual(self.execute_receiver()[1]['status'], 'created')

    def test_untrusted_parent_modes_and_gid_are_refused(self):
        for mode in (0o775, 0o777):
            self.srv.chmod(mode)
            self.assertEqual(self.execute_receiver()[1]['stage'], 'parent')
            self.assertFalse((self.srv / 'pharos/secrets/auth-secret').exists())
        self.srv.chmod(0o755)
        self.wrong_gid = self.srv
        self.assertEqual(self.execute_receiver()[1]['stage'], 'parent')
        self.assertFalse((self.srv / 'pharos/secrets/auth-secret').exists())

    def test_malformed_input_and_wrong_hostname_touch_no_paths(self):
        self.assertEqual(self.execute_receiver(b'{invalid')[1]['stage'], 'preflight')
        self.assertEqual(self.calls, [])
        self.hostname = 'other-host'
        self.assertEqual(self.execute_receiver()[1]['stage'], 'target')
        self.assertEqual(self.calls, [])

    def test_second_write_failure_reports_partial(self):
        self.fail_second = True
        code, result = self.execute_receiver()
        self.assertEqual((code, result['stage']), (1, 'partial-or-unknown'))
        self.assertTrue((self.srv / 'pharos/secrets/auth-secret').is_file())
        self.assertFalse((self.srv / 'pharos/secrets/bootstrap-password').exists())
