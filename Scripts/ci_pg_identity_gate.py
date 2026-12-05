#!/usr/bin/env python3
"""CI-only isolated GitHub PostgreSQL service gate. Never print credentials."""
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import signal
import subprocess
import sys
import tempfile
import time

PG_ENV = ('PGPORT','PGHOST','PGHOSTADDR','PGUSER','PGDATABASE','PGPASSWORD',
          'PGSSLROOTCERT','PGSSLCERT','PGSSLKEY','PGSSLMODE','PGAPPNAME','PGOPTIONS')
HOST = 'postgres'
ADMIN = 'pharos_fixture'
DB = 'pharos_identity_test'
MIGRATOR = 'pharos_identity_migrator'
APP = 'pharos_identity_app'
FIXTURE = 'identity::postgres_store_tests::pg_identity_real_fixture'
ENV_TEST = 'identity::postgres_trace_tests::pg_identity_rejects_ambient_pg_env'
CONTROL = 'control::tests::pg_control_real_membership_and_idempotency'
EXTRA_ROLE = 'control::tests::pg_control_rejects_explicit_migration_membership'
BUSINESS_SEED = 'business::fixture_seed::fresh_v3_business_fixture'
NODE_PEER = 'nodes::pg_node::tests::peer_ci::pg_node_peer_ci'
ENV_CASES = {'PGHOSTADDR':'127.0.0.1', 'PGOPTIONS':'-c application_name=synthetic_env_probe', 'PGSSLMODE':'disable'}
REPORT = {'ok': False, 'stage': 'start', 'tests': [], 'cleanup': 'not_started'}


def stage(name):
    REPORT['stage'] = name


def check(condition, message):
    if not condition:
        raise RuntimeError(message)


def env_clean():
    return {k:v for k,v in os.environ.items() if not k.startswith('PG') and not k.startswith('PHAROS_TEST_PG_') and k != 'PHAROS_PG_IDENTITY_CONFIG'}


def private_write(path, data):
    fd = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, 'w', encoding='utf-8') as out:
        out.write(data)
        out.flush()
        os.fsync(out.fileno())
    check(path.stat().st_mode & 0o777 == 0o600, 'private file mode')


def run(args, *, env, input_text=None, timeout=90):
    return subprocess.run(args, input=input_text, text=True, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, env=env, timeout=timeout)


def psql(sql, *, passfile=None, database='pharos_fixture', user=ADMIN, timeout=60, log_override=True):
    env = env_clean()
    if user == ADMIN and log_override:
        env['PGOPTIONS'] = '-c log_statement=none -c log_min_error_statement=panic'
    env['PGPASSFILE'] = str(passfile) if passfile is not None else '/dev/null'
    return run(['psql','-X','-qAt','-w','-v','ON_ERROR_STOP=1','-h',HOST,'-U',user,'-d',database],
               env=env, input_text=sql, timeout=timeout)


def sql_ok(sql, **kwargs):
    result = psql(sql, **kwargs)
    check(result.returncode == 0, 'database stage failed')
    return result.stdout.strip()



def source_digest():
    root = Path(os.environ['GITHUB_WORKSPACE'])
    rust = root / 'rust'
    check(rust.is_dir() and not rust.is_symlink(), 'rust source missing')
    files = []
    for directory, dirs, names in os.walk(rust, followlinks=False):
        current = Path(directory)
        dirs[:] = [name for name in dirs if name not in ('target', 'internal', '.git')]
        for name in dirs:
            check(not (current/name).is_symlink(), 'source symlink rejected')
        for name in names:
            path = current/name
            check(not path.is_symlink() and path.is_file(), 'source file invalid')
            files.append(path)
    for rel in ('rust/Cargo.toml', 'rust/Cargo.lock', '.github/workflows/ci.yml',
                'Scripts/ci_pg_identity_gate.py', 'Tests/Deployment/test_ci_pg_identity_gate.py'):
        path = root / rel
        check(path.is_file() and not path.is_symlink(), 'required input missing')
        files.append(path)
    for directory in (root/'.cargo',):
        if directory.exists():
            check(directory.is_dir() and not directory.is_symlink(), 'cargo config path invalid')
            for path in directory.rglob('*'):
                check(not path.is_symlink(), 'cargo config symlink rejected')
                if path.is_file():
                    files.append(path)
    for name in ('rust-toolchain', 'rust-toolchain.toml'):
        path = root/name
        if path.exists():
            check(path.is_file() and not path.is_symlink(), 'toolchain file invalid')
            files.append(path)
    files = sorted(set(files), key=lambda p: str(p.relative_to(root)))
    check(len(files) > 5, 'source inventory empty')
    digest = hashlib.sha256()
    for path in files:
        digest.update(str(path.relative_to(root)).encode()+b'\0')
        digest.update(hashlib.sha256(path.read_bytes()).digest())
    REPORT['source_file_count'] = len(files)
    return digest.hexdigest()


def artifact():
    args = ['cargo','test','--locked','-p','pharos-server','--features','identity','--lib',
            '--no-run','--message-format=json','-j','1']
    started = time.monotonic()
    result = run(args, env=env_clean(), timeout=900)
    REPORT['build'] = {'exit': result.returncode, 'seconds': round(time.monotonic()-started, 3)}
    check(result.returncode == 0, 'test artifact build failed')
    candidates = []
    for line in result.stdout.splitlines():
        try:
            item = json.loads(line)
        except json.JSONDecodeError:
            continue
        target = item.get('target', {})
        if item.get('reason') == 'compiler-artifact' and target.get('name') == 'pharos_server' and item.get('profile', {}).get('test') and item.get('executable'):
            candidates.append(Path(item['executable']))
    check(len(candidates) == 1 and candidates[0].is_file(), 'test artifact ambiguous')
    return candidates[0]


def exact(binary, name, extra, label):
    env = env_clean()
    env.update(extra)
    # This large debug-only integration fixture overflows libtest's default
    # stack on Linux arm64. Scope the larger stack to this one test process.
    if name == CONTROL:
        env['RUST_MIN_STACK'] = '8388608'
    listing = run([str(binary),'--ignored','--list'], env=env, timeout=30)
    count = listing.stdout.splitlines().count(name + ': test')
    observation = {'case': label, 'discovery_exit': listing.returncode, 'discovery_count': count}
    REPORT['tests'].append(observation)
    check(listing.returncode == 0 and count == 1, 'test discovery failed')
    started = time.monotonic()
    timeout = 360 if name == CONTROL else 180
    result = run([str(binary),'--ignored','--exact',name,'--test-threads=1'],env=env,timeout=timeout)
    observation.update(exit=result.returncode, seconds=round(time.monotonic()-started, 3))
    passed = re.search(r'test result: ok\. 1 passed; 0 failed; 0 ignored;', result.stdout) is not None
    observation['one_passed'] = passed
    check(result.returncode == 0 and passed, 'test execution failed')


def await_hardening(admin_pass, wrong_pass, previous_load, timeout=30):
    deadline = time.monotonic() + timeout
    query = ("SELECT json_build_object('load_epoch',extract(epoch FROM pg_conf_load_time()),"
             "'statement',current_setting('log_statement'),'error_statement',current_setting('log_min_error_statement'),"
             "'parameter',current_setting('log_parameter_max_length'),"
             "'parameter_error',current_setting('log_parameter_max_length_on_error'),"
             "'hba_ok',EXISTS(SELECT FROM pg_hba_file_rules WHERE type LIKE 'host%') AND NOT EXISTS(SELECT FROM pg_hba_file_rules WHERE error IS NOT NULL OR (type LIKE 'host%' AND auth_method <> 'scram-sha-256')))::text;\n")
    while True:
        try:
            correct = psql(query, passfile=admin_pass, log_override=False, timeout=3)
            wrong = psql('SELECT 1;\n', passfile=wrong_pass, log_override=False, timeout=3)
            data = json.loads(correct.stdout) if correct.returncode == 0 else {}
            valid = (isinstance(data.get('load_epoch'), (int,float)) and data['load_epoch'] > previous_load
                     and data.get('statement') == 'none' and data.get('error_statement') == 'panic'
                     and data.get('parameter') == '0' and data.get('parameter_error') == '0'
                     and data.get('hba_ok') is True)
            wrong_rejected = wrong.returncode != 0
        except (ValueError, TypeError, OSError, subprocess.TimeoutExpired):
            valid = False
            wrong_rejected = False
        if valid and wrong_rejected:
            return
        check(time.monotonic() < deadline, 'postgres hardening activation timeout')
        time.sleep(0.25)


def main():
    check(os.environ.get('RUNNER_TEMP') and Path(os.environ['RUNNER_TEMP']).is_absolute(), 'runner temp required')
    old_handler = signal.getsignal(signal.SIGTERM)
    def terminate(_signum, _frame):
        raise InterruptedError('terminated')
    owner = tempfile.TemporaryDirectory(prefix='pharos-pg-identity-', dir=os.environ['RUNNER_TEMP'])
    directory = Path(owner.name)
    os.chmod(directory, 0o700)
    check(directory.stat().st_mode & 0o777 == 0o700, 'private directory mode')
    admin, migration, app = [secrets.token_urlsafe(36) for _ in range(3)]
    check(len({admin,migration,app}) == 3 and all(re.fullmatch(r'[A-Za-z0-9_-]{32,128}', v) for v in (admin,migration,app)), 'random credentials')
    admin_pass = directory/'admin.pgpass'
    wrong_pass = directory/'wrong.pgpass'
    config = directory/'identity.json'
    initialized = False
    completed = False
    try:
        signal.signal(signal.SIGTERM, terminate)
        private_write(admin_pass, f'{HOST}:5432:*:{ADMIN}:{admin}\n')
        private_write(wrong_pass, f'{HOST}:5432:*:{ADMIN}:{secrets.token_urlsafe(36)}\n')
        stage('service_readiness')
        deadline = time.monotonic() + 90
        while True:
            ready_env = env_clean()
            ready_env['PGPASSFILE'] = '/dev/null'
            ready = run(['pg_isready','-h',HOST,'-U',ADMIN,'-d','pharos_fixture'],env=ready_env,timeout=5)
            if ready.returncode == 0:
                break
            check(time.monotonic() < deadline, 'postgres readiness timeout')
            time.sleep(1)
        stage('preflight')
        version = sql_ok("SELECT current_setting('server_version_num');\n")
        check(version.isdigit() and 180000 <= int(version) < 190000, 'PostgreSQL 18 required')
        REPORT['postgres_version_num'] = int(version)
        absent = sql_ok("SELECT (EXISTS(SELECT FROM pg_database WHERE datname='pharos_identity_test') OR EXISTS(SELECT FROM pg_roles WHERE rolname IN ('pharos_identity_migrator','pharos_identity_app','pharos_control_test_role')))::int;\n")
        check(absent == '0', 'fixture names already exist')
        hba = sql_ok('SHOW hba_file;\n')
        check(re.fullmatch(r'/var/lib/postgresql/18/docker/pg_hba\.conf', hba) is not None, 'unexpected hba path')
        previous_load = float(sql_ok("SELECT extract(epoch FROM pg_conf_load_time());\n"))
        # PostgreSQL utility passwords cannot be bound; token_urlsafe alphabet is
        # strictly checked, and SQL travels only over stdin with statement logs off.
        initialized = True
        stage('role_setup_and_reload')
        setup = ("ALTER ROLE pharos_fixture PASSWORD '" + admin + "';\n" +
                 "CREATE ROLE pharos_identity_migrator LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD '" + migration + "';\n" +
                 "CREATE ROLE pharos_identity_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD '" + app + "';\n" +
                 "CREATE DATABASE pharos_identity_test OWNER pharos_identity_migrator;\n"
                 "REVOKE ALL ON DATABASE pharos_identity_test FROM PUBLIC;\n"
                 "GRANT CONNECT ON DATABASE pharos_identity_test TO pharos_identity_app;\n"
                 "ALTER SYSTEM SET log_statement = 'none';\n"
                 "ALTER SYSTEM SET log_min_error_statement = 'panic';\n"
                 "ALTER SYSTEM SET log_parameter_max_length = '0';\n"
                 "ALTER SYSTEM SET log_parameter_max_length_on_error = '0';\n"
                 "\\connect pharos_identity_test\nREVOKE ALL ON SCHEMA public FROM PUBLIC;\n"
                 "COPY (SELECT line FROM (VALUES ('local all all trust'),('host all all all scram-sha-256')) AS rules(line)) TO '" + hba + "';\n"
                 "SELECT pg_reload_conf();\n")
        sql_ok(setup)
        stage('policy_activation')
        await_hardening(admin_pass, wrong_pass, previous_load)
        stage('role_authentication')
        for role, password in ((MIGRATOR,migration),(APP,app)):
            role_pass = directory/(role+'.pgpass')
            private_write(role_pass, f'{HOST}:5432:{DB}:{role}:{password}\n')
            check(sql_ok('SELECT 1;\n',passfile=role_pass,database=DB,user=role) == '1', 'role authentication failed')
            wrong_role_pass = directory/(role+'.wrong.pgpass')
            private_write(wrong_role_pass, f'{HOST}:5432:{DB}:{role}:{secrets.token_urlsafe(36)}\n')
            check(psql('SELECT 1;\n',passfile=wrong_role_pass,database=DB,user=role).returncode != 0, 'wrong role password accepted')
        stage('role_metadata')
        metadata = sql_ok("SELECT concat_ws('|',pg_get_userbyid(d.datdba),(SELECT count(*) FROM pg_roles WHERE rolname IN ('pharos_identity_migrator','pharos_identity_app') AND rolcanlogin AND NOT rolsuper AND NOT rolcreatedb AND NOT rolcreaterole AND NOT rolreplication AND NOT rolbypassrls),(SELECT count(*) FROM pg_auth_members m JOIN pg_roles r ON r.oid=m.roleid JOIN pg_roles u ON u.oid=m.member WHERE r.rolname IN ('pharos_identity_migrator','pharos_identity_app') OR u.rolname IN ('pharos_identity_migrator','pharos_identity_app')),has_database_privilege('pharos_identity_app',d.oid,'CONNECT'),has_database_privilege('pharos_identity_app',d.oid,'CREATE'),has_database_privilege('pharos_identity_app',d.oid,'TEMPORARY'),EXISTS(SELECT FROM aclexplode(coalesce(d.datacl,acldefault('d',d.datdba))) a WHERE a.grantee=0 AND a.privilege_type='CONNECT')) FROM pg_database d WHERE datname='pharos_identity_test';\n",passfile=admin_pass)
        check(metadata == MIGRATOR+'|2|0|t|f|f|f', 'role metadata mismatch')
        config_data = {'migration_url':f'postgresql://{MIGRATOR}:{migration}@{HOST}:5432/{DB}?sslmode=disable',
                       'app_url':f'postgresql://{APP}:{app}@{HOST}:5432/{DB}?sslmode=disable'}
        private_write(config,json.dumps(config_data))
        stage('source_and_build')
        source_hash = source_digest()
        REPORT['source_sha256'] = source_hash
        binary = artifact()
        check(source_digest() == source_hash, 'source changed during build')
        digest = hashlib.sha256(binary.read_bytes()).hexdigest()
        REPORT['test_executable_sha256'] = digest
        stage('environment_tests')
        for name, value in ENV_CASES.items():
            exact(binary, ENV_TEST, {'PHAROS_TEST_PG_ENV_NAME':name, name:value}, name)
        stage('identity_fixture')
        exact(binary, FIXTURE, {'PHAROS_PG_IDENTITY_CONFIG':str(config)}, 'identity_fixture')
        # Each ignored integration initializes identity itself: reset only our
        # owned disposable DB between independent fixtures; never FORCE.
        def fresh_database():
            reset = ("DROP DATABASE pharos_identity_test;\n"
                     "CREATE DATABASE pharos_identity_test OWNER pharos_identity_migrator;\n"
                     "REVOKE ALL ON DATABASE pharos_identity_test FROM PUBLIC;\n"
                     "GRANT CONNECT ON DATABASE pharos_identity_test TO pharos_identity_app;\n"
                     "\\connect pharos_identity_test\nREVOKE ALL ON SCHEMA public FROM PUBLIC;\n"
                     "SELECT (NOT EXISTS(SELECT 1 FROM pg_namespace WHERE nspname IN ('pharos_identity','pharos_control')))::int;\n")
            check(sql_ok(reset, passfile=admin_pass).splitlines()[-1:] == ['1'], 'fresh database verification failed')
        stage('control_fresh_database')
        fresh_database()
        stage('control_fixture')
        exact(binary, CONTROL, {'PHAROS_PG_IDENTITY_CONFIG':str(config)}, 'control_fixture')
        stage('extra_role_fresh_database')
        fresh_database()
        stage('extra_role_setup')
        sql_ok("CREATE ROLE pharos_control_test_role NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;\nGRANT pharos_control_test_role TO pharos_identity_migrator;\n", passfile=admin_pass)
        stage('extra_role_fixture')
        exact(binary, EXTRA_ROLE, {'PHAROS_PG_IDENTITY_CONFIG':str(config)}, 'extra_role_fixture')
        stage('node_peer_fresh_database')
        sql_ok('REVOKE pharos_control_test_role FROM pharos_identity_migrator;\nDROP ROLE pharos_control_test_role;\n', passfile=admin_pass)
        fresh_database()
        peer_config = directory/'node-peer.json'
        private_write(peer_config, json.dumps(config_data))
        stage('node_peer_business_seed')
        exact(binary, BUSINESS_SEED, {'PHAROS_PG_BUSINESS_CONFIG':str(peer_config)}, 'node_peer_business_seed')
        stage('node_peer_fixture')
        exact(binary, NODE_PEER, {'PHAROS_PG_BUSINESS_CONFIG':str(peer_config)}, 'node_peer_fixture')
        check(hashlib.sha256(binary.read_bytes()).hexdigest() == digest, 'test artifact changed')
        check(source_digest() == source_hash, 'source changed during test')
        completed = True
    finally:
        cleanup_ok = True
        if initialized:
            # Fresh service and preflight bind ownership to these fixed names.
            # No FORCE: live sessions fail the gate; never prune other resources.
            cleanup = ("DO $$ BEGIN IF EXISTS(SELECT FROM pg_database WHERE datname='pharos_identity_test' AND pg_get_userbyid(datdba)<>'pharos_identity_migrator') THEN RAISE EXCEPTION 'owner mismatch'; END IF; IF EXISTS(SELECT FROM pg_roles WHERE rolname='pharos_control_test_role') AND EXISTS(SELECT FROM pg_roles WHERE rolname='pharos_identity_migrator') THEN REVOKE pharos_control_test_role FROM pharos_identity_migrator; END IF; END $$;\n"
                       "DROP DATABASE IF EXISTS pharos_identity_test;\n"
                       "DROP ROLE IF EXISTS pharos_control_test_role;\n"
                       "DROP ROLE IF EXISTS pharos_identity_app;\n"
                       "DROP ROLE IF EXISTS pharos_identity_migrator;\n")
            try:
                cleanup_ok = psql(cleanup,passfile=admin_pass).returncode == 0
                if cleanup_ok:
                    cleanup_ok = sql_ok("SELECT (EXISTS(SELECT FROM pg_database WHERE datname='pharos_identity_test') OR EXISTS(SELECT FROM pg_roles WHERE rolname IN ('pharos_identity_migrator','pharos_identity_app','pharos_control_test_role')))::int;\n", passfile=admin_pass) == '0'
            except Exception:
                cleanup_ok = False
        REPORT['cleanup'] = 'passed' if cleanup_ok else 'failed'
        owner.cleanup()
        signal.signal(signal.SIGTERM, old_handler)
        check(cleanup_ok, 'fixture cleanup failed')
    check(completed, 'fixture did not complete')
    stage('complete')
    REPORT['ok'] = True


def emit_report():
    # Only fixed keys, phase names, numeric exits/durations, counts and hashes.
    result_path = Path(os.environ['RUNNER_TEMP'])/'pharos-pg-identity-result.json'
    private_write(result_path, json.dumps(REPORT, sort_keys=True)+'\n')
    print(json.dumps(REPORT, sort_keys=True))


if __name__ == '__main__':
    try:
        main()
    except Exception:
        REPORT['ok'] = False
    try:
        emit_report()
    except Exception:
        print(json.dumps({'ok':False,'stage':'result_write_failed'}))
        sys.exit(1)
    sys.exit(0 if REPORT['ok'] else 1)
