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

spec = importlib.util.spec_from_file_location('overlay', Path(__file__).with_name('package_web_overlay.py'))
overlay = importlib.util.module_from_spec(spec)
spec.loader.exec_module(overlay)


def put(root, name, value='synthetic'):
    path = root / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(value)


class OverlayTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for name in ('rust/Cargo.toml', 'rust/Cargo.lock', 'rust/crates/unit/Cargo.toml', 'rust/crates/unit/src/lib.rs', 'apps/web/package.json', 'apps/web/package-lock.json', 'apps/web/index.html', 'apps/web/vite.config.ts', 'apps/web/tsconfig.json', 'apps/web/tsconfig.app.json', 'apps/web/tsconfig.node.json', 'apps/web/src/main.tsx', 'apps/web/public/icon.svg', 'Deploy/pharos-server/Dockerfile', 'Deploy/pharos-server/compose.yaml', 'Deploy/pharos-server/Caddyfile', 'Deploy/pharos-server/Dockerfile.dockerignore', *overlay.OVERLAY):
            put(self.root, name)
        put(self.root, 'rust/Cargo.toml', '[workspace]\nmembers = ["crates/unit"]\n')
        for name in ('apps/web/dsh-session-build/package.json', 'apps/web/dsh-session-build/package-lock.json', 'apps/web/dsh-session-build/vite.config.ts', 'apps/web/dsh-session-build/vite.isolated.config.ts', 'apps/web/dsh-session-build/isolated-session.html', 'apps/web/dsh-session-build/scripts/templates/boot-facade.js', 'apps/web/vendor/dsh/boot-facade.js', 'apps/web/vendor/dsh/boot-graph.js', 'Scripts/verify_dsh_vendor.mjs', 'THIRD_PARTY_NOTICES.md', 'Deploy/pharos-server/compose.worker.yaml', 'Deploy/pharos-server/README.md'):
            put(self.root, name)
        put(self.root, 'apps/web/vendor/dsh/MANIFEST.json', json.dumps({'packages': []}))
        self.patches = [mock.patch.object(overlay, 'ROOT', self.root), mock.patch.object(overlay.base, 'ROOT', self.root), mock.patch.object(overlay.base, 'EXPLICIT_OUTSIDE_SRC', set())]
        for patch in self.patches: patch.start(); self.addCleanup(patch.stop)

    def test_bundle_only_web_and_overlay_with_base_identity(self):
        put(self.root, 'apps/web/src/main.test.ts', 'synthetic test')
        put(self.root, 'apps/web/node_modules/demo.js', 'synthetic dependency')
        put(self.root, 'apps/web/dist/old.js', 'synthetic output')
        output = self.root / 'bundle.tar.gz'
        with mock.patch.object(sys, 'argv', ['overlay', str(output)]), contextlib.redirect_stdout(io.StringIO()): overlay.main()
        with tarfile.open(output, 'r:gz') as archive:
            names = archive.getnames()
            manifest = json.load(archive.extractfile('SOURCE-MANIFEST.json'))
            self.assertEqual(manifest['base_image_tag'], overlay.BASE_TAG)
            self.assertEqual(manifest['base_image_id'], overlay.BASE_ID)
            self.assertEqual(manifest['backend'], 'inherited; not rebuilt')
            self.assertEqual(manifest['web_profile'], 'production')
            self.assertEqual(set(names), set(manifest['files']) | {'SOURCE-MANIFEST.json'})
            self.assertTrue(all(n.startswith('apps/web/') or n in overlay.OVERLAY or n == 'SOURCE-MANIFEST.json' for n in names))
            self.assertFalse(any('node_modules' in n or '/dist/' in n or n.endswith('.test.ts') for n in names))
        with mock.patch.object(sys, 'argv', ['overlay', str(output)]), contextlib.redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit): overlay.main()

    def test_web_symlink_and_secret_name_refused(self):
        link = self.root / 'apps/web/src/link.ts'
        link.symlink_to(self.root / 'apps/web/src/main.tsx')
        with self.assertRaises(ValueError): overlay.snapshot()
        link.unlink()
        put(self.root, 'apps/web/src/token.ts')
        with self.assertRaises(ValueError): overlay.snapshot()

    def test_change_during_packaging_is_rejected(self):
        snapshot = overlay.snapshot
        count = 0
        def changed():
            nonlocal count
            count += 1
            if count == 2: put(self.root, 'apps/web/src/main.tsx', 'changed')
            return snapshot()
        output = self.root / 'changed.tar.gz'
        with mock.patch.object(overlay, 'snapshot', side_effect=changed), mock.patch.object(sys, 'argv', ['overlay', str(output)]):
            with self.assertRaisesRegex(RuntimeError, 'source changed'): overlay.main()
        self.assertFalse(output.exists())

    def test_change_while_archive_is_written_marks_it_invalid(self):
        snapshot = overlay.snapshot
        count = 0
        def changed():
            nonlocal count
            count += 1
            if count == 3: put(self.root, 'apps/web/src/main.tsx', 'changed')
            return snapshot()
        output = self.root / 'invalid.tar.gz'
        with mock.patch.object(overlay, 'snapshot', side_effect=changed), mock.patch.object(sys, 'argv', ['overlay', str(output)]):
            with self.assertRaisesRegex(RuntimeError, 'output is invalid'): overlay.main()
        self.assertTrue(output.exists())

if __name__ == '__main__': unittest.main()
