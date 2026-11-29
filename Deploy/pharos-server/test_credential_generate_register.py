#!/usr/bin/env python3
import contextlib
import importlib.util
import io
import json
import stat
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

spec = importlib.util.spec_from_file_location('generate_register', Path(__file__).with_name('credential_generate_register.py'))
generator = importlib.util.module_from_spec(spec)
spec.loader.exec_module(generator)


def row(entry):
    return {'credential_id': entry['id'], 'provider': 'pharos', 'alias': entry['alias'], 'owner_type': 'personal', 'company': '', 'binding_type': 'project', 'project': 'pharos', 'purpose': entry['purpose'], 'provider_scope': 'pharos.constpi.com', 'environment': 'production', 'access_level': 'read-write', 'kind': 'env', 'variables': entry['var'], 'status': 'active', 'secret_file': 'secrets/' + entry['id'] + '.env'}

class FakeRegistry:
    def __init__(self): self.commands = []; self.rows = {}; self.import_values = []; self.scratch_modes = []; self.fail_second = False
    def __call__(self, args):
        self.commands.append(args[:])
        if args[0] == 'check': return b'ok'
        if args[0] == 'list': return (''.join(key + '\tmetadata\n' for key in self.rows) or 'No matching credentials\n').encode()
        if args[0] == 'show': return json.dumps(self.rows[args[1]]).encode()
        if args[0] == 'import-env':
            entry = next(e for e in generator.RECORDS if e['id'] == args[args.index('--id') + 1])
            source = Path(args[args.index('--source') + 1])
            self.scratch_modes.append((stat.S_IMODE(source.parent.stat().st_mode), stat.S_IMODE(source.stat().st_mode), source.is_symlink()))
            self.import_values.append(source.read_text())
            if self.fail_second and len(self.import_values) == 2: raise RuntimeError('synthetic failure')
            self.rows[entry['id']] = row(entry)
            return b'withheld'
        raise AssertionError('unexpected command')

class GeneratorTests(unittest.TestCase):
    def test_check_accepts_only_exact_two_diagnostics(self):
        import subprocess
        exact = ('\n'.join(sorted(generator.EXPECTED_CHECK_ERRORS)) + '\n').encode()
        examples = [(1, b'', exact, True), (1, b'', exact + b'extra\n', False), (1, b'', exact.splitlines()[0] + b'\n', False), (0, b'', exact, False), (1, b'noise', exact, False), (2, b'', exact, False)]
        for status, out, err, accepted in examples:
            with self.subTest(status=status, out=out, err=err), mock.patch.object(generator.subprocess, 'run', return_value=subprocess.CompletedProcess([], status, out, err)) as run:
                if accepted: self.assertEqual(generator.registry_call(['check']), b'known-baseline')
                else:
                    with self.assertRaises(RuntimeError): generator.registry_call(['check'])
                self.assertEqual(run.call_args.args[0][2:5], ['--root', str(generator.REGISTRY_ROOT), 'check'])

    def test_indexed_file_must_be_regular_owned_0600_and_not_symlink(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve() / 'registry'
            (root / 'secrets').mkdir(parents=True)
            entry = generator.RECORDS[0]
            item = root / 'secrets' / (entry['id'] + '.env')
            item.write_text('synthetic')
            item.chmod(0o600)
            with mock.patch.object(generator, 'REGISTRY_ROOT', root):
                generator.validate_central_file(entry, row(entry))
                item.chmod(0o644)
                with self.assertRaises(RuntimeError): generator.validate_central_file(entry, row(entry))
                item.unlink()
                item.symlink_to(root / 'registry.csv')
                with self.assertRaises(OSError): generator.validate_central_file(entry, row(entry))
                with self.assertRaises(RuntimeError): generator.validate_central_file(entry, {**row(entry), 'secret_file': 'secrets/wrong.env'})

    def test_default_dry_run_does_not_generate_or_register(self):
        with mock.patch.object(sys, 'argv', ['generator']), mock.patch.object(generator, 'perform') as perform, contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(generator.main(), 0)
            perform.assert_not_called()

    def test_two_values_registered_before_cleanup_without_values_in_args(self):
        fake = FakeRegistry(); values = iter(['a' * 64, 'b' * 64])
        with tempfile.TemporaryDirectory() as scratch:
            receipt = generator.perform(fake, scratch, lambda _: next(values), lambda *_: None)
            self.assertEqual(receipt['status'], 'registered')
            self.assertEqual(receipt['scratch_cleanup'], 'complete')
            self.assertEqual(list(Path(scratch).iterdir()), [])
            self.assertEqual(len(fake.import_values), 2)
            self.assertEqual(fake.scratch_modes, [(0o700, 0o600, False)] * 2)
            self.assertTrue(fake.import_values[0].endswith('a' * 64 + '\n'))
            self.assertTrue(fake.import_values[1].endswith('b' * 64 + '\n'))
            self.assertNotIn('a' * 64, str(fake.commands) + json.dumps(receipt))
            self.assertNotIn('b' * 64, str(fake.commands) + json.dumps(receipt))
            self.assertEqual([cmd[0] for cmd in fake.commands], ['check', 'list', 'import-env', 'check', 'show', 'list', 'import-env', 'check', 'show', 'list'])

    def test_failed_registry_check_refuses_before_generation(self):
        with tempfile.TemporaryDirectory() as scratch:
            rand = mock.Mock()
            receipt = generator.perform(mock.Mock(side_effect=RuntimeError('synthetic')), scratch, rand)
            self.assertEqual(receipt['status'], 'failed-or-unknown')
            self.assertEqual(receipt['phase'], 'preflight')
            rand.assert_not_called()
            self.assertEqual(list(Path(scratch).iterdir()), [])

    def test_existing_id_refuses_before_generation(self):
        calls = []
        def existing(args):
            calls.append(args)
            return (generator.RECORDS[0]['id'] + '\tmetadata\n').encode() if args[0] == 'list' else b'ok'
        with tempfile.TemporaryDirectory() as scratch:
            rand = mock.Mock()
            receipt = generator.perform(existing, scratch, rand)
            self.assertEqual(receipt['status'], 'failed-or-unknown')
            self.assertEqual(list(Path(scratch).iterdir()), [])
            rand.assert_not_called()
            self.assertEqual([cmd[0] for cmd in calls], ['check', 'list'])

    def test_partial_registration_stops_and_cleans_scratch(self):
        fake = FakeRegistry(); fake.fail_second = True
        with tempfile.TemporaryDirectory() as scratch:
            values = iter(['c' * 64, 'e' * 64])
            receipt = generator.perform(fake, scratch, lambda _: next(values), lambda *_: None)
            self.assertEqual(receipt['status'], 'failed-or-unknown')
            self.assertEqual(receipt['records'][generator.RECORDS[0]['id']], 'registered-and-checked')
            self.assertEqual(receipt['records'][generator.RECORDS[1]['id']], 'unknown')
            self.assertEqual(receipt['scratch_cleanup'], 'complete')
            self.assertEqual(list(Path(scratch).iterdir()), [])
            self.assertEqual(sum(cmd[0] == 'import-env' for cmd in fake.commands), 2)

    def test_identical_generated_values_stop_before_second_import(self):
        fake = FakeRegistry()
        with tempfile.TemporaryDirectory() as scratch:
            receipt = generator.perform(fake, scratch, lambda _: 'z' * 64, lambda *_: None)
            self.assertEqual(receipt['status'], 'failed-or-unknown')
            self.assertEqual(receipt['records'][generator.RECORDS[0]['id']], 'registered-and-checked')
            self.assertEqual(receipt['records'][generator.RECORDS[1]['id']], 'not-started')
            self.assertEqual(receipt['scratch_cleanup'], 'complete')
            self.assertEqual(sum(cmd[0] == 'import-env' for cmd in fake.commands), 1)

    def test_changed_check_after_import_stops_before_second(self):
        fake = FakeRegistry()
        checks = 0
        def changed(args):
            nonlocal checks
            if args == ['check']:
                checks += 1
                if checks == 2: raise RuntimeError('changed diagnostics')
            return fake(args)
        with tempfile.TemporaryDirectory() as scratch:
            receipt = generator.perform(changed, scratch, lambda _: 'u' * 64, lambda *_: None)
            self.assertEqual(receipt['status'], 'failed-or-unknown')
            self.assertEqual(receipt['records'][generator.RECORDS[0]['id']], 'unknown')
            self.assertEqual(receipt['records'][generator.RECORDS[1]['id']], 'not-started')
            self.assertEqual(receipt['scratch_cleanup'], 'complete')
            self.assertEqual(sum(cmd[0] == 'import-env' for cmd in fake.commands), 1)

    def test_missing_filtered_entry_stops_before_second_import(self):
        fake = FakeRegistry()
        def missing(args):
            if args == generator.FILTERED_LIST: return b'No matching credentials\n'
            return fake(args)
        with tempfile.TemporaryDirectory() as scratch:
            receipt = generator.perform(missing, scratch, lambda _: 'v' * 64, lambda *_: None)
            self.assertEqual(receipt['status'], 'failed-or-unknown')
            self.assertEqual(receipt['records'][generator.RECORDS[0]['id']], 'unknown')
            self.assertEqual(sum(cmd[0] == 'import-env' for cmd in fake.commands), 1)

    def test_metadata_mismatch_stops_before_second_import(self):
        fake = FakeRegistry()
        def mismatch(args):
            if args[0] == 'show': return b'{}'
            return fake(args)
        with tempfile.TemporaryDirectory() as scratch:
            receipt = generator.perform(mismatch, scratch, lambda _: 'd' * 64, lambda *_: None)
            self.assertEqual(receipt['status'], 'failed-or-unknown')
            self.assertEqual(receipt['records'][generator.RECORDS[0]['id']], 'unknown')
            self.assertEqual(receipt['scratch_cleanup'], 'complete')
            self.assertEqual(sum(cmd[0] == 'import-env' for cmd in fake.commands), 1)

if __name__ == '__main__': unittest.main()
