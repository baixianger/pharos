import importlib.util
import json
from pathlib import Path
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location('probe', ROOT / 'Scripts/ci_bonjour_privilege_probe.py')
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


class BonjourProbeTests(unittest.TestCase):
    def test_only_allowlisted_observations_are_serialized(self):
        raw = (b'private-token /private/path 192.0.2.77\n'
               b'fixture_lan_probe_subscriber_initialized=true\n'
               b'DEBUG pharos_lan_probe: browse_started\n'
               b'DEBUG pharos_lan_probe: service_found\n'
               b'DEBUG pharos_lan_probe: browse_finished candidate_count=0\n'
               b'actual B advertisement not discovered: private-token\n'
               b'test result: FAILED. 0 passed; 1 failed; 0 ignored; 4 filtered out;\n')
        result = probe.summarize(raw, 101)
        self.assertEqual(result['failure_class'], 'discovery_missing')
        self.assertEqual(result['events']['service_found'], 1)
        self.assertTrue(result['subscriber_initialized'])
        self.assertTrue(result['one_failed'])
        encoded = json.dumps(result)
        for secret in ('private-token', '/private/path', '192.0.2.77'):
            self.assertNotIn(secret, encoded)

    def test_missing_and_failed_runs_do_not_claim_success(self):
        self.assertFalse(probe.summarize(b'', 0)['one_passed'])
        self.assertFalse(probe.summarize(b'test result: ok. 1 passed; 0 failed; 0 ignored;\n', 1)['exit'] == 0)
        self.assertTrue(probe.summarize(b'', None, timed_out=True)['timeout'])

    def test_only_exact_test_runs_under_sudo(self):
        response = mock.Mock(returncode=0, stdout=b'test result: ok. 1 passed; 0 failed; 0 ignored;\n')
        with mock.patch.object(probe.subprocess, 'run', return_value=response) as run:
            probe.run_one('/fixture/pairing-binary', False)
            probe.run_one('/fixture/pairing-binary', True)
        expected = ['/fixture/pairing-binary', probe.TEST, '--exact', '--nocapture']
        self.assertEqual(run.call_args_list[0].args[0], expected)
        self.assertEqual(run.call_args_list[1].args[0], ['/usr/bin/sudo', '-n', '--'] + expected)


if __name__ == '__main__':
    unittest.main()
