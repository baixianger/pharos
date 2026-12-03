"""Homebrew must retain the caller's configuration namespace."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


@unittest.skipUnless(sys.platform == 'darwin', 'macOS Node service helper')
class NodeServiceEnvironmentTests(unittest.TestCase):
    def test_homebrew_keeps_callers_config_directory(self):
        helper = Path(__file__).resolve().parents[2] / 'Scripts/pharos-node'
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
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
