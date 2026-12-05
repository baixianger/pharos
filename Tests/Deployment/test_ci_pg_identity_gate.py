#!/usr/bin/env python3
"""Offline mocked controls: never run Docker, SQL, Cargo, or a service."""
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import tempfile
import types
import unittest
from unittest import mock

HERE = Path(__file__).resolve().parent
script = HERE/'pg_identity_gate.py'
if not script.exists():
    script = HERE.parents[1]/'Scripts'/'ci_pg_identity_gate.py'
spec = importlib.util.spec_from_file_location('gate', script)
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


class GateTests(unittest.TestCase):
    def test_env_removes_pg_inputs(self):
        with mock.patch.dict(os.environ, {'PGHOST':'synthetic', 'PGPASSFILE':'synthetic', 'PHAROS_TEST_PG_ENV_NAME':'synthetic'}):
            clean = gate.env_clean()
            self.assertNotIn('PGHOST', clean)
            self.assertNotIn('PGPASSFILE', clean)
            self.assertNotIn('PHAROS_TEST_PG_ENV_NAME', clean)

    def test_psql_secret_only_in_stdin_and_admin_only_log_options(self):
        seen = []
        def fake(args, **kw):
            seen.append((args,kw))
            return types.SimpleNamespace(returncode=0,stdout='1',stderr='')
        with mock.patch.object(gate, 'run', side_effect=fake):
            gate.psql("ALTER ROLE x PASSWORD 'synthetic';\n")
            gate.psql('SELECT 1;', user='pharos_identity_app')
            gate.psql('SELECT 1;', log_override=False)
        self.assertNotIn('synthetic',repr(seen[0][0]))
        self.assertIn('synthetic',seen[0][1]['input_text'])
        self.assertIn('log_statement=none',seen[0][1]['env']['PGOPTIONS'])
        self.assertNotIn('PGOPTIONS',seen[1][1]['env'])
        self.assertNotIn('PGOPTIONS',seen[2][1]['env'])

    def test_delayed_reload_waits_for_active_policy(self):
        ready = {'load_epoch':101, 'statement':'none', 'error_statement':'panic',
                 'parameter':'0', 'parameter_error':'0', 'hba_ok':True}
        results = iter([types.SimpleNamespace(returncode=0,stdout=json.dumps(dict(ready,load_epoch=100))),
                        types.SimpleNamespace(returncode=0,stdout='1'),
                        types.SimpleNamespace(returncode=0,stdout=json.dumps(ready)),
                        types.SimpleNamespace(returncode=1,stdout='')])
        with mock.patch.object(gate,'psql',side_effect=lambda *a,**k:next(results)), mock.patch.object(gate.time,'sleep'):
            gate.await_hardening(Path('/a'),Path('/b'),100,timeout=30)

    def test_never_hardened_rejected(self):
        ready = {'load_epoch':101, 'statement':'none', 'error_statement':'panic',
                 'parameter':'0', 'parameter_error':'0', 'hba_ok':True}
        def always_accept(sql, **kwargs):
            return types.SimpleNamespace(returncode=0,stdout=json.dumps(ready) if 'json_build_object' in sql else '1')
        with mock.patch.object(gate,'psql',side_effect=always_accept), mock.patch.object(gate.time,'sleep'):
            with self.assertRaisesRegex(RuntimeError,'activation timeout'):
                gate.await_hardening(Path('/a'),Path('/b'),100,timeout=0)

    def test_exact_discovery_fails_closed(self):
        bad = types.SimpleNamespace(returncode=0,stdout='0 tests\n',stderr='')
        with mock.patch.object(gate, 'run', return_value=bad):
            with self.assertRaisesRegex(RuntimeError,'test discovery failed'):
                gate.exact(Path('/synthetic/test'),gate.FIXTURE,{},'fixture')

    def test_source_hash_includes_catalog_and_cargo_config(self):
        with tempfile.TemporaryDirectory() as root:
            root = Path(root)
            paths = ['rust/crates/pharos-server/src/identity/postgres_identity_v1.json',
                     'rust/Cargo.toml','rust/Cargo.lock','.github/workflows/ci.yml',
                     'Scripts/ci_pg_identity_gate.py','Tests/Deployment/test_ci_pg_identity_gate.py',
                     'rust/.cargo/config.toml']
            for name in paths:
                path = root/name; path.parent.mkdir(parents=True,exist_ok=True); path.write_text('initial')
            with mock.patch.dict(os.environ, {'GITHUB_WORKSPACE':str(root)}):
                initial=gate.source_digest()
                (root/paths[0]).write_text('changed catalog')
                catalog_changed=gate.source_digest()
                (root/paths[-1]).write_text('changed config')
                config_changed=gate.source_digest()
            self.assertNotEqual(initial,catalog_changed)
            self.assertNotEqual(catalog_changed,config_changed)

    def test_result_file_contains_only_allowlisted_status(self):
        with tempfile.TemporaryDirectory() as root, mock.patch.dict(os.environ, {'RUNNER_TEMP':root}):
            old=gate.REPORT.copy()
            try:
                gate.REPORT.clear(); gate.REPORT.update({'ok':False,'stage':'policy_activation','tests':[],'cleanup':'passed'})
                with contextlib.redirect_stdout(io.StringIO()): gate.emit_report()
                path=Path(root)/'pharos-pg-identity-result.json'
                self.assertEqual(path.stat().st_mode & 0o777, 0o600)
                self.assertEqual(json.loads(path.read_text())['stage'],'policy_activation')
            finally:
                gate.REPORT.clear(); gate.REPORT.update(old)

    def exercise(self, wrong_accepted, cleanup_failure=False, preexisting=False, reset_failure=False, extra_failure=False, fail_case=None):
        with tempfile.TemporaryDirectory() as root:
            exe=Path(root)/'test-binary'; exe.write_bytes(b'not-executed')
            fake=types.SimpleNamespace(returncode=0,stdout='',stderr='')
            calls=[]; execution=[]; resets=[]
            def run(args, **kw):
                self.assertEqual(args[0], 'pg_isready')
                return fake
            def sql_ok(sql, **kw):
                if 'EXISTS(SELECT FROM pg_database' in sql: return '1' if preexisting else '0'
                if "current_setting('server_version_num')" in sql: return '180007'
                if 'extract(epoch FROM pg_conf_load_time())' in sql: return '100.0'
                if 'SHOW hba_file' in sql: return '/var/lib/postgresql/18/docker/pg_hba.conf'
                if sql.startswith('DROP DATABASE pharos_identity_test;'):
                    resets.append(sql)
                    if reset_failure: raise RuntimeError('fresh database verification failed')
                    return '1'
                if sql.startswith('CREATE ROLE pharos_control_test_role') and extra_failure:
                    raise RuntimeError('database stage failed')
                if 'pg_hba_file_rules' in sql: return '1'
                if "current_setting('log_statement')" in sql: return 'none|panic|0|0'
                if 'concat_ws' in sql: return gate.MIGRATOR+'|2|0|t|f|f|f'
                if sql == 'SELECT 1;\n': return '1'
                return ''
            def psql(sql, **kw):
                calls.append(sql)
                if sql.startswith('DO $$'): return types.SimpleNamespace(returncode=1 if cleanup_failure else 0,stdout='',stderr='')
                return types.SimpleNamespace(returncode=0 if wrong_accepted else 1,stdout='',stderr='')
            def exact(_binary,name,extra,label):
                execution.append((name,extra))
                if name == fail_case:
                    raise RuntimeError('test execution failed')
            def hardening(_admin, _wrong, _previous):
                if wrong_accepted:
                    raise RuntimeError('postgres hardening activation timeout')
            random_values=iter([c*40 for c in 'abcdefghi'])
            patches = [mock.patch.dict(os.environ, {'RUNNER_TEMP':root}),
                       mock.patch.object(gate,'run',side_effect=run),mock.patch.object(gate,'sql_ok',side_effect=sql_ok),
                       mock.patch.object(gate,'psql',side_effect=psql),mock.patch.object(gate,'artifact',return_value=exe),
                       mock.patch.object(gate,'source_digest',return_value='synthetic-digest'),
                       mock.patch.object(gate,'exact',side_effect=exact),mock.patch.object(gate,'await_hardening',side_effect=hardening),mock.patch.object(gate.secrets,'token_urlsafe',side_effect=lambda _:next(random_values))]
            with contextlib.ExitStack() as stack:
                for patch in patches: stack.enter_context(patch)
                with contextlib.redirect_stdout(io.StringIO()) as output:
                    if preexisting:
                        with self.assertRaisesRegex(RuntimeError,'fixture names already exist'): gate.main()
                    elif wrong_accepted:
                        with self.assertRaisesRegex(RuntimeError,'postgres hardening activation timeout'): gate.main()
                    elif reset_failure:
                        with self.assertRaisesRegex(RuntimeError,'fresh database verification failed'): gate.main()
                    elif extra_failure:
                        with self.assertRaisesRegex(RuntimeError,'database stage failed'): gate.main()
                    elif fail_case:
                        with self.assertRaisesRegex(RuntimeError,'test execution failed'): gate.main()
                    elif cleanup_failure:
                        with self.assertRaisesRegex(RuntimeError,'fixture cleanup failed'): gate.main()
                    else:
                        gate.main()
                self.assertNotIn('a'*40,output.getvalue())
            self.assertEqual(any(sql.startswith('DO $$') for sql in calls), not preexisting)
            self.assertEqual(sorted(p.name for p in Path(root).iterdir()),['test-binary'])
            if not wrong_accepted and not preexisting and not reset_failure and not extra_failure and not fail_case:
                self.assertEqual([name for name,_ in execution].count(gate.FIXTURE),1)
                self.assertEqual([name for name,_ in execution].count(gate.CONTROL),1)
                self.assertEqual([name for name,_ in execution].count(gate.EXTRA_ROLE),1)
                self.assertEqual([name for name,_ in execution].count(gate.BUSINESS_SEED),1)
                self.assertEqual([name for name,_ in execution].count(gate.NODE_PEER),1)
                self.assertEqual(len(resets),3)
                self.assertTrue(all('FORCE' not in sql for sql in resets))
                self.assertEqual([name for name,_ in execution].count(gate.ENV_TEST),3)
                for name, value in gate.ENV_CASES.items():
                    self.assertTrue(any(extra.get('PHAROS_TEST_PG_ENV_NAME') == name and extra.get(name) == value for _,extra in execution))
            elif wrong_accepted or preexisting:
                self.assertEqual(execution,[])
            elif reset_failure:
                self.assertNotIn(gate.CONTROL, [name for name,_ in execution])
            elif extra_failure:
                self.assertNotIn(gate.EXTRA_ROLE, [name for name,_ in execution])
            elif fail_case == gate.CONTROL:
                self.assertNotIn(gate.EXTRA_ROLE, [name for name,_ in execution])
            elif fail_case == gate.BUSINESS_SEED:
                self.assertNotIn(gate.NODE_PEER, [name for name,_ in execution])

    def test_synthetic_success_cleanup_and_exact_counts(self):
        self.exercise(False)

    def test_wrong_password_acceptance_fails_closed_and_cleans(self):
        self.exercise(True)

    def test_cleanup_failure_never_passes(self):
        self.exercise(False,cleanup_failure=True)

    def test_preexisting_names_are_never_removed(self):
        self.exercise(False,preexisting=True)

    def test_fresh_database_failure_stops_later_fixtures(self):
        self.exercise(False,reset_failure=True)

    def test_extra_role_failure_still_cleans_and_stops_extra_fixture(self):
        self.exercise(False,extra_failure=True)

    def test_control_fixture_failure_still_cleans(self):
        self.exercise(False,fail_case=gate.CONTROL)

    def test_extra_role_fixture_failure_still_cleans(self):
        self.exercise(False,fail_case=gate.EXTRA_ROLE)

    def test_node_seed_failure_still_cleans_and_stops_peer(self):
        self.exercise(False,fail_case=gate.BUSINESS_SEED)

    def test_nonzero_exact_execution_fails(self):
        results = iter([types.SimpleNamespace(returncode=0,stdout=gate.CONTROL+': test\n',stderr=''),
                        types.SimpleNamespace(returncode=101,stdout='test result: FAILED',stderr='')])
        with mock.patch.object(gate,'run',side_effect=lambda *a,**k:next(results)):
            with self.assertRaisesRegex(RuntimeError,'test execution failed'):
                gate.exact(Path('/synthetic/test'),gate.CONTROL,{},'control_fixture')


if __name__ == '__main__':
    unittest.main()
