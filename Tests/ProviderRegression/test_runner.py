"""Regression checks for the evidence runner; no real providers are invoked."""

import contextlib
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("provider_regression", ROOT / "Scripts/provider-regression.py")
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)


class LiveAcceptanceTests(unittest.TestCase):
    def probe(self, history, exit_code=0, initial_native='native'):
        marker = None
        class Process:
            returncode = None
            def poll(self):
                return self.returncode
            def terminate(self):
                self.returncode = exit_code
            def wait(self, timeout=None):
                return self.returncode

        def http(method, url, body=None, timeout=90):
            nonlocal marker
            if url.endswith('/health'):
                return 200, {'ok': True}
            if url.endswith('/messages'):
                marker = body['text'].split()[5]
                return 200, {'status': 'completed', 'assistantText': [marker]}
            if url.endswith('/history'):
                if history == 'valid':
                    return 200, [{'sessionId': 'public', 'status': 'completed',
                                  'assistantText': [marker]}]
                return history
            return 200, {'sessionId': 'public', 'nativeId':
                         initial_native if url.endswith('/api/v1/sessions') else 'native'}

        with tempfile.TemporaryDirectory() as tmp:
            with patch.object(runner.subprocess, 'Popen', return_value=Process()), \
                 patch.object(runner, 'http_json', side_effect=http), \
                 patch.object(runner, 'pick_free_port', return_value=40001):
                return runner.run_live_session_probe(
                    {'id': 'live-test', 'provider': 'cursor-acp', 'transport': 'acp-stdio',
                     'capability': 'session', 'tier': 'live_probe'},
                    {'sessionAdapterChoice': 'cursor-acp'},
                    {'installed': True, 'driftStatus': 'match'},
                    Path(tmp), True, False, Path('/bin/echo'), 1)

    def test_missing_history_is_not_a_pass(self):
        self.assertNotEqual(self.probe((500, {}))['status'], 'passed')

    def test_empty_history_is_not_a_pass(self):
        self.assertNotEqual(self.probe((200, []))['status'], 'passed')

    def test_unclean_server_exit_is_not_a_pass(self):
        self.assertNotEqual(self.probe('valid', 9)['status'], 'passed')

    def test_unrelated_history_is_not_a_pass(self):
        self.assertNotEqual(self.probe((200, [{'sessionId': 'foreign', 'status': 'completed',
                                            'assistantText': ['unrelated']}]))['status'], 'passed')

    def test_complete_matching_history_and_clean_exit_pass(self):
        self.assertEqual(self.probe('valid')['status'], 'passed')

    def test_deferred_native_identity_records_the_resolved_native_id(self):
        result = self.probe('valid', initial_native='public')
        self.assertEqual(result['status'], 'passed')
        self.assertEqual(result['details']['nativeId'], 'native')


class SelectionTests(unittest.TestCase):
    def test_empty_selection_fails_even_when_include_unselected(self):
        with tempfile.TemporaryDirectory() as tmp:
            args = runner.build_parser().parse_args([
                'run', '--version', 'no-such-version', '--include-unselected', '--output-dir', tmp])
            with patch.object(runner, 'detect_versions', return_value={}), contextlib.redirect_stdout(io.StringIO()):
                self.assertNotEqual(runner.cmd_run(args), 0)
            report = json.loads((Path(tmp) / 'report.json').read_text())
            self.assertIn('selectionError', report)

    def test_typo_provider_never_runs_shared_tests(self):
        with tempfile.TemporaryDirectory() as tmp:
            args = runner.build_parser().parse_args([
                'run', '--provider', 'typo-provider', '--output-dir', tmp])
            with patch.object(runner, 'detect_versions', return_value={}), \
                 patch.object(runner, 'run_offline_check') as execute, \
                 contextlib.redirect_stdout(io.StringIO()):
                self.assertNotEqual(runner.cmd_run(args), 0)
                execute.assert_not_called()

    def test_previous_report_is_not_overwritten(self):
        with tempfile.TemporaryDirectory() as tmp:
            report = Path(tmp) / 'report.json'
            report.write_text('previous evidence')
            args = runner.build_parser().parse_args(['run', '--output-dir', tmp])
            with patch.object(runner, 'detect_versions', return_value={}), \
                 patch.object(runner, 'run_offline_check') as execute, \
                 contextlib.redirect_stderr(io.StringIO()):
                self.assertNotEqual(runner.cmd_run(args), 0)
                execute.assert_not_called()
            self.assertEqual(report.read_text(), 'previous evidence')


class ComparisonTests(unittest.TestCase):
    def test_empty_reports_are_invalid_instead_of_no_regressions(self):
        with tempfile.TemporaryDirectory() as tmp:
            before = Path(tmp) / 'before.json'
            before.write_text(json.dumps({'schemaVersion': 1, 'checks': []}))
            args = runner.build_parser().parse_args(['compare', str(before), str(before)])
            with contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(runner.cmd_compare(args), 2)


class EvidenceTests(unittest.TestCase):
    def test_missing_local_artifact_is_reported_explicitly(self):
        with tempfile.TemporaryDirectory() as tmp:
            matrix = {'providers': [{'id': 'x', 'cells': {'session': {'evidence': [{
                'path': 'internal/evidence/missing.json', 'reachability': 'local_artifact',
                'kind': 'real_provider'}]}}}]}
            rows = runner.audit_evidence(matrix, Path(tmp))
            self.assertEqual(rows[0]['status'], 'missing')
            self.assertNotIn('sha256', rows[0])

    def test_available_local_artifact_has_content_identity(self):
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, 'record.json').write_text('{}')
            matrix = {'providers': [{'id': 'x', 'cells': {'session': {'evidence': [{
                'path': 'record.json', 'reachability': 'local_artifact',
                'kind': 'real_provider'}]}}}]}
            rows = runner.audit_evidence(matrix, Path(tmp))
            self.assertEqual(rows[0]['status'], 'available')
            self.assertEqual(rows[0]['sha256'],
                             '44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a')


if __name__ == '__main__':
    unittest.main()
