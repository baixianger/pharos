import importlib.util
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location('backend_regression', ROOT / 'Scripts/backend-regression.py')
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)


class GateTests(unittest.TestCase):
    def report(self, collected, executed):
        return {'collected': collected, 'executed': executed, 'failures': [], 'errors': [], 'skipped': [], 'expectedFailures': [], 'unexpectedSuccesses': []}

    def test_normal_pass(self):
        self.assertEqual([], runner.report_errors(self.report(['a', 'b'], ['a', 'b']), ['a', 'b'], ['a']))

    def test_equal_count_wrong_ids_fail(self):
        self.assertTrue(runner.report_errors(self.report(['a', 'b'], ['a', 'c']), ['a', 'b']))
        self.assertTrue(runner.report_errors(self.report(['a', 'c'], ['a', 'c']), ['a', 'b']))

    def test_empty_missing_report_and_missing_required_fail(self):
        self.assertTrue(runner.report_errors(self.report([], []), []))
        self.assertTrue(runner.report_errors(None, ['a']))
        self.assertTrue(runner.report_errors(self.report(['a'], ['a']), ['a'], ['b']))

    def test_missing_suite_reference_and_entry_fail(self):
        catalog = {'suites': {'x': {'kind': 'external', 'path': 'not-a-real-test-file'}}, 'profiles': {'p': ['x']}, 'requirements': {'R': {'suites': ['missing'], 'state': 'partial', 'live': 'blocked'}}}
        errors = runner.validate(catalog)
        self.assertTrue(any('invalid suite entry' in x for x in errors))
        self.assertTrue(any('invalid suite reference' in x for x in errors))

    def test_incomplete_report_is_not_pass(self):
        self.assertTrue(runner.report_errors({'collected': ['a'], 'executed': ['a']}, ['a']))

    def test_retained_requirement_cannot_disappear(self):
        import json
        catalog = json.loads(runner.CATALOG.read_text())
        del catalog['requirements']['AUTH']
        self.assertTrue(runner.validate(catalog))

    def test_linux_installer_selection_is_platform_specific(self):
        class Fake:
            def __init__(self, value): self.value = value
            def id(self): return self.value
            def __call__(self, result): pass
        linux = runner.LINUX_INSTALLER_CLASS + '.test_signed_package_installs_and_records_the_shell_owner'
        mac = runner.MAC_INSTALLER_CLASS + '.test_receipt_and_activation_in_special_character_home'
        other = 'test_other.Other.test_required'
        suite = unittest.TestSuite([Fake(linux), Fake(mac), Fake(other)])
        self.assertEqual([mac, other], [t.id() for t in runner.flatten(runner.select_tests(suite, 'deployment', 'Darwin'))])
        self.assertEqual([linux, other], [t.id() for t in runner.flatten(runner.select_tests(suite, 'deployment', 'Linux'))])
        self.assertEqual([linux, mac, other], [t.id() for t in runner.flatten(runner.select_tests(suite, 'other', 'Darwin'))])
        self.assertEqual([linux, mac, other], [t.id() for t in runner.flatten(runner.select_tests(suite, 'deployment', 'Other'))])

    def test_skip_is_not_pass(self):
        report = self.report(['a'], ['a']); report['skipped'] = ['a']
        self.assertTrue(runner.report_errors(report, ['a']))

if __name__ == '__main__': unittest.main()
