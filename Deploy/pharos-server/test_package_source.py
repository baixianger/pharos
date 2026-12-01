#!/usr/bin/env python3
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest
from unittest import mock

spec = importlib.util.spec_from_file_location('package_source', Path(__file__).with_name('package_source.py'))
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


def put(root, name, value='sample'):
    path = root / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(value)


class PackageTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for name in (
            'rust/Cargo.toml',
            'rust/Cargo.lock',
            'rust/crates/unit/Cargo.toml',
            'rust/crates/unit/src/lib.rs',
            'rust/crates/unit/src/schema.sql',
            'rust/crates/unit/src/catalog.json',
            'apps/web/package.json',
            'apps/web/package-lock.json',
            'apps/web/index.html',
            'apps/web/vite.config.ts',
            'apps/web/tsconfig.json',
            'apps/web/tsconfig.app.json',
            'apps/web/tsconfig.node.json',
            'apps/web/src/main.tsx',
            'apps/web/public/icon.svg',
            'apps/web/registry-blocks/block.tsx',
            'apps/web/dsh-session-build/package.json',
            'apps/web/dsh-session-build/package-lock.json',
            'apps/web/dsh-session-build/vite.config.ts',
            'apps/web/dsh-session-build/vite.isolated.config.ts',
            'apps/web/dsh-session-build/isolated-session.html',
            'apps/web/dsh-session-build/scripts/templates/boot-facade.js',
            'apps/web/dsh-session-build/src/index.ts',
            'apps/web/vendor/dsh/boot-facade.js',
            'apps/web/vendor/dsh/boot-graph.js',
            'Scripts/verify_dsh_vendor.mjs',
            'THIRD_PARTY_NOTICES.md',
            'Deploy/pharos-server/Dockerfile',
            'Deploy/pharos-server/Dockerfile.dockerignore',
            'Deploy/pharos-server/Dockerfile.web-overlay',
            'Deploy/pharos-server/Dockerfile.web-overlay.dockerignore',
            'Deploy/pharos-server/compose.yaml',
            'Deploy/pharos-server/compose.worker.yaml',
            'Deploy/pharos-server/Caddyfile',
            'Deploy/pharos-server/README.md',
        ):
            put(self.root, name)
        put(self.root, 'rust/Cargo.toml', '[workspace]\nmembers = ["crates/unit"]\n')
        put(self.root, 'apps/web/vendor/dsh/MANIFEST.json', json.dumps({'packages': []}))
        self.patch = mock.patch.object(package, 'ROOT', self.root)
        self.patch.start()
        self.addCleanup(self.patch.stop)
        self.targets_patch = mock.patch.object(package, 'EXPLICIT_OUTSIDE_SRC', set())
        self.targets_patch.start()
        self.addCleanup(self.targets_patch.stop)

    def test_manifest_and_excluded_paths(self):
        for name in ('rust/target/private', 'rust/crates/unit/tests/fixture.rs', 'apps/web/node_modules/a.ts', 'apps/web/src/main.test.ts', 'internal/secrets', '.git/config'):
            put(self.root, name)
        output = self.root / 'artifact.tar.gz'
        stream = io.StringIO()
        with mock.patch.object(sys, 'argv', ['package_source', str(output)]), contextlib.redirect_stdout(stream):
            package.main()
        result = json.loads(stream.getvalue())
        self.assertEqual(len(result['sha256']), 64)
        with tarfile.open(output, 'r:gz') as archive:
            names = archive.getnames()
            self.assertIn('rust/crates/unit/src/schema.sql', names)
            self.assertIn('SOURCE-MANIFEST.json', names)
            self.assertNotIn('apps/web/src/main.test.ts', names)
            self.assertFalse(any('node_modules' in name or '/tests/' in name or name.startswith('internal/') for name in names))
            manifest = json.load(archive.extractfile('SOURCE-MANIFEST.json'))
            self.assertEqual(set(manifest['files']), set(names) - {'SOURCE-MANIFEST.json'})
        with mock.patch.object(sys, 'argv', ['package_source', str(output)]), contextlib.redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit):
                package.main()

    def test_workspace_members_exclude_legacy_and_missing_members_fail(self):
        put(self.root, 'rust/crates/legacy/examples/old.rs', 'legacy')
        names = {p.relative_to(self.root).as_posix() for p in package.candidate_files()}
        self.assertNotIn('rust/crates/legacy/examples/old.rs', names)
        put(self.root, 'rust/Cargo.toml', '[workspace]\nmembers = ["crates/unit", "crates/missing"]\n')
        with self.assertRaisesRegex(ValueError, 'missing or linked workspace crate'):
            package.candidate_files()

    def test_forbidden_name_and_symlink_rejected(self):
        put(self.root, 'rust/crates/unit/src/private.key.rs')
        with self.assertRaises(ValueError):
            package.candidate_files()
        (self.root / 'rust/crates/unit/src/private.key.rs').unlink()
        (self.root / 'apps/web/src/linked.ts').symlink_to(self.root / 'apps/web/src/main.tsx')
        with self.assertRaises(ValueError):
            package.candidate_files()

    def test_source_change_rejected_before_output(self):
        snapshot = package.snapshot
        calls = 0
        def changing():
            nonlocal calls
            calls += 1
            if calls == 2:
                put(self.root, 'apps/web/src/main.tsx', 'changed')
            return snapshot()
        output = self.root / 'race.tar.gz'
        with mock.patch.object(package, 'snapshot', side_effect=changing), mock.patch.object(sys, 'argv', ['package_source', str(output)]):
            with self.assertRaisesRegex(RuntimeError, 'source changed'):
                package.main()
        self.assertFalse(output.exists())


    def test_explicit_target_requires_exact_reviewed_file(self):
        manifest = '[[example]]\nname = "smoke"\n'
        put(self.root, 'rust/crates/unit/Cargo.toml', manifest)
        with self.assertRaisesRegex(ValueError, 'target set changed'):
            package.candidate_files()
        package.EXPLICIT_OUTSIDE_SRC.add('rust/crates/unit/examples/smoke.rs')
        with self.assertRaisesRegex(ValueError, 'missing file'):
            package.candidate_files()
        put(self.root, 'rust/crates/unit/examples/smoke.rs')
        names = {p.relative_to(self.root).as_posix() for p in package.candidate_files()}
        self.assertIn('rust/crates/unit/examples/smoke.rs', names)
        put(self.root, 'rust/crates/unit/examples/unreviewed.rs')
        self.assertNotIn('rust/crates/unit/examples/unreviewed.rs', {p.relative_to(self.root).as_posix() for p in package.candidate_files()})
        output = self.root / 'targets.tar.gz'
        with mock.patch.object(sys, 'argv', ['package_source', str(output)]), contextlib.redirect_stdout(io.StringIO()):
            package.main()
        with tarfile.open(output, 'r:gz') as archive:
            manifest = json.load(archive.extractfile('SOURCE-MANIFEST.json'))
            self.assertEqual(manifest['source_only_cargo_targets'], ['rust/crates/unit/examples/smoke.rs'])

    def test_source_change_during_archive_marks_output_invalid(self):
        snapshot = package.snapshot
        calls = 0
        def changing():
            nonlocal calls
            calls += 1
            if calls == 3:
                put(self.root, 'apps/web/src/main.tsx', 'changed after capture')
            return snapshot()
        output = self.root / 'invalid.tar.gz'
        with mock.patch.object(package, 'snapshot', side_effect=changing), mock.patch.object(sys, 'argv', ['package_source', str(output)]):
            with self.assertRaisesRegex(RuntimeError, 'output is invalid'):
                package.main()
        self.assertTrue(output.exists())


    def test_better_auth_collection_and_forbidden_boundaries(self):
        ba_cargo = '\n'.join([
            '[[example]]\nname = "admin_permissions"',
            '[[example]]\nname = "axum_server"',
            '[[example]]\nname = "postgres_usage"',
            '[[bin]]\nname = "generate_docs_openapi"\npath = "scripts/generate_docs_openapi.rs"',
            '[[bin]]\nname = "openapi_alignment_report"\npath = "scripts/openapi_alignment_report.rs"',
            '[[bin]]\nname = "sync_better_auth_openapi"\npath = "scripts/sync_better_auth_openapi.rs"',
        ]) + '\n'
        put(self.root, 'rust/third_party/better-auth/Cargo.toml', ba_cargo)
        put(self.root, 'rust/third_party/better-auth/src/lib.rs')
        put(self.root, 'rust/third_party/better-auth/crates/core/Cargo.toml')
        put(self.root, 'rust/third_party/better-auth/crates/core/src/lib.rs')
        put(self.root, 'rust/third_party/better-auth/crates/core/src/config/secrets.rs')
        put(self.root, 'rust/third_party/better-auth/crates/core/src/config/secrets/environment.rs')
        put(self.root, 'rust/third_party/better-auth/crates/api/Cargo.toml')
        put(self.root, 'rust/third_party/better-auth/crates/api/src/lib.rs')
        put(self.root, 'rust/third_party/better-auth/crates/api/src/plugins/oauth/apple_client_secret_tests.rs')
        put(self.root, 'rust/third_party/better-auth/crates/api/src/plugins/oauth/popup/complete.js')
        put(self.root, 'rust/third_party/better-auth/crates/api/src/plugins/open_api/reference.html')
        for name in package.BETTER_AUTH_EXPLICIT_OUTSIDE_SRC:
            put(self.root, name)
        names = {p.relative_to(self.root).as_posix() for p in package.candidate_files()}
        self.assertIn('rust/third_party/better-auth/crates/core/src/config/secrets/environment.rs', names)
        self.assertIn('rust/third_party/better-auth/crates/api/src/plugins/oauth/apple_client_secret_tests.rs', names)
        self.assertIn('rust/third_party/better-auth/crates/api/src/plugins/oauth/popup/complete.js', names)

        # Unreviewed secret-like .rs or non-.rs inside better-auth/crates/ must still fail closed.
        put(self.root, 'rust/third_party/better-auth/crates/core/src/config/secrets/extra_secret.rs')
        with self.assertRaises(ValueError):
            package.candidate_files()
        (self.root / 'rust/third_party/better-auth/crates/core/src/config/secrets/extra_secret.rs').unlink()

        put(self.root, 'rust/third_party/better-auth/crates/core/src/config/secrets/leaked_secret.json')
        with self.assertRaises(ValueError):
            package.candidate_files()


if __name__ == '__main__':
    unittest.main()
