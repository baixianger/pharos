"""Homebrew must retain the caller's configuration namespace."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


class NodeServiceEnvironmentTests(unittest.TestCase):
    def simulate_macos(self, root):
        # These tests exercise shell paths and environment propagation, not launchd.
        # Keep them runnable in Linux CI; real service acceptance runs on macOS.
        uname = root / 'uname'
        uname.write_text('#!/bin/sh\nprintf "Darwin\\n"\n')
        uname.chmod(0o700)

    def test_default_node_home_is_separate_from_combined_home(self):
        helper = Path(__file__).resolve().parents[2] / 'Scripts/pharos-node'
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            self.simulate_macos(root)
            fake_brew = root / 'brew'
            fake_brew.write_text('#!/bin/sh\nprintf "%s" "$PHAROS_NODE_HOME" > "$PHAROS_TEST_CONFIG_REPORT"\n')
            fake_brew.chmod(0o700)
            env = os.environ.copy()
            env.pop('PHAROS_NODE_HOME', None)
            env.update(PATH=str(root) + ':' + env.get('PATH', ''),
                       PHAROS_BINARY=sys.executable,
                       PHAROS_SERVICE_MANAGER='homebrew',
                       PHAROS_TEST_CONFIG_REPORT=str(root / 'observed'))
            subprocess.run(['bash', str(helper), 'stop'], env=env,
                           capture_output=True, text=True, check=True)
            node = Path((root / 'observed').read_text())
            combined = Path.home() / 'Library/Application Support/Pharos'
            self.assertNotEqual(node, combined)
            self.assertNotIn(combined, node.parents)
            self.assertNotIn(node, combined.parents)

    def test_homebrew_keeps_callers_config_directory(self):
        helper = Path(__file__).resolve().parents[2] / 'Scripts/pharos-node'
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            self.simulate_macos(root)
            fake_brew = root / 'brew'
            fake_brew.write_text('#!/bin/sh\nprintf "%s" "${XDG_CONFIG_HOME-unset}" > "$PHAROS_TEST_CONFIG_REPORT"\n')
            fake_brew.chmod(0o700)
            for config in (None, str(root / 'user-config')):
                with self.subTest(config=config):
                    env = os.environ.copy()
                    env.update(PATH=str(root) + ':' + env.get('PATH', ''),
                               PHAROS_BINARY=sys.executable,
                               PHAROS_NODE_HOME=str(root / 'node'),
                               PHAROS_SERVICE_MANAGER='homebrew',
                               PHAROS_TEST_CONFIG_REPORT=str(root / 'observed'))
                    if config is None:
                        env.pop('XDG_CONFIG_HOME', None)
                    else:
                        env['XDG_CONFIG_HOME'] = config
                    subprocess.run(['bash', str(helper), 'stop'], env=env,
                                   capture_output=True, text=True, check=True)
                    self.assertEqual((root / 'observed').read_text(), config or 'unset')


if __name__ == '__main__':
    unittest.main()
