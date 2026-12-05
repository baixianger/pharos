"""Homebrew must retain the caller's configuration namespace."""
import os
import json
import plistlib
import pty
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


class NodeServiceEnvironmentTests(unittest.TestCase):
    def test_update_inspect_homebrew_requires_matching_formula_service(self):
        source = Path(__file__).resolve().parents[2] / 'Scripts/pharos-node'
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            self.simulate_macos(root)
            bindir = root / 'opt/pharos/bin'
            bindir.mkdir(parents=True)
            helper = bindir / 'pharos-node'
            helper.write_bytes(source.read_bytes())
            helper.chmod(0o700)
            libexec = bindir.parent / 'libexec/bin'
            libexec.mkdir(parents=True)
            (libexec / 'pharos').symlink_to(sys.executable)
            node = root / 'Library/Application Support/PharosNode'
            node.mkdir(parents=True)
            agents = root / 'Library/LaunchAgents'
            agents.mkdir(parents=True)
            plist = agents / 'homebrew.mxcl.pharos.plist'
            plist.write_bytes(plistlib.dumps({'Label': 'homebrew.mxcl.pharos',
                                             'ProgramArguments': [str(helper), 'run']}))
            (root / 'brew').write_text('#!/bin/sh\nprintf "%s\\n" "$PHAROS_TEST_PREFIX"\n')
            (root / 'brew').chmod(0o700)
            (root / 'launchctl').write_text('#!/bin/sh\ncase "$2" in gui/*/homebrew.mxcl.pharos) printf "program = %s\\nstate = running\\n" "$PHAROS_TEST_PROGRAM";; gui/*/*) exit 1;; gui/*) exit 0;; *) exit 1;; esac\n')
            (root / 'launchctl').chmod(0o700)
            env = os.environ.copy()
            env.pop('PHAROS_SERVICE_MANAGER', None)
            env.update(HOME=str(root), PATH=str(root) + ':' + env.get('PATH', ''),
                       PHAROS_BINARY=str(libexec / 'pharos'), PHAROS_NODE_HOME=str(node),
                       PHAROS_SERVICE_HELPER_EXPECTED_PATH=str(helper), PHAROS_TEST_PROGRAM=str(helper),
                       PHAROS_TEST_PREFIX=str(bindir.parent))
            result = subprocess.run(['bash', str(helper), 'update-inspect'], env=env,
                                    capture_output=True, text=True, timeout=10)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)['manager'], 'homebrew')
            env['PHAROS_TEST_PREFIX'] = str(root / 'other')
            result = subprocess.run(['bash', str(helper), 'update-inspect'], env=env,
                                    capture_output=True, text=True, timeout=10)
            self.assertNotEqual(result.returncode, 0)

    def test_update_inspect_accepts_only_matching_launchd_service(self):
        source = Path(__file__).resolve().parents[2] / 'Scripts/pharos-node'
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            self.simulate_macos(root)
            release_bin = root / 'releases/2.0.4/bin'
            release_bin.mkdir(parents=True)
            (release_bin / 'pharos-node').write_bytes(source.read_bytes())
            (release_bin / 'pharos-node').chmod(0o700)
            (release_bin / 'pharos').symlink_to(sys.executable)
            (root / 'current').symlink_to(release_bin.parent, target_is_directory=True)
            helper = root / 'current/bin/pharos-node'
            binary = root / 'current/bin/pharos'
            node = root / 'node'
            node.mkdir()
            agents = root / 'Library/LaunchAgents'
            agents.mkdir(parents=True)
            service = agents / 'me.pai.pharos.node.plist'
            launchctl = root / 'launchctl'
            launchctl.write_text('#!/bin/sh\ncase "$2" in gui/*/me.pai.pharos.node) printf "program = %s\\nstate = running\\nPHAROS_NODE_HOME => %s\\nPHAROS_BINARY => %s\\n" "$PHAROS_TEST_PROGRAM" "$PHAROS_NODE_HOME" "$PHAROS_TEST_BINARY";; gui/*/*) exit 1;; gui/*) exit 0;; *) exit 1;; esac\n')
            launchctl.chmod(0o700)
            env = os.environ.copy()
            env.update(HOME=str(root), PATH=str(root) + ':' + env.get('PATH', ''),
                       PHAROS_BINARY=str(binary), PHAROS_NODE_HOME=str(node),
                       PHAROS_SERVICE_HELPER_EXPECTED_PATH=str(helper), PHAROS_TEST_PROGRAM=str(helper),
                       PHAROS_TEST_BINARY=str(binary))
            data = {'Label': 'me.pai.pharos.node', 'ProgramArguments': [str(helper), 'run'],
                    'EnvironmentVariables': {'PHAROS_NODE_HOME': str(node), 'PHAROS_BINARY': str(binary)}}
            service.write_bytes(plistlib.dumps(data))
            def inspect():
                return subprocess.run(['bash', str(helper), 'update-inspect'], env=env,
                                      capture_output=True, text=True, timeout=10)
            result = inspect()
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout), {'configured': True, 'running': True,
                             'manager': 'launchd', 'nodeHome': str(node), 'serviceId': 'me.pai.pharos.node'})
            linked_helper = root / 'path-helper'
            linked_binary = root / 'path-binary'
            linked_helper.symlink_to(helper)
            linked_binary.symlink_to(binary)
            data['ProgramArguments'][0] = str(linked_helper)
            data['EnvironmentVariables']['PHAROS_BINARY'] = str(linked_binary)
            service.write_bytes(plistlib.dumps(data))
            env['PHAROS_TEST_PROGRAM'] = str(linked_helper)
            env['PHAROS_TEST_BINARY'] = str(linked_binary)
            result = inspect()
            self.assertEqual(result.returncode, 0, result.stderr)
            data['ProgramArguments'][0] = str(release_bin / 'pharos-node')
            env['PHAROS_TEST_PROGRAM'] = str(release_bin / 'pharos-node')
            service.write_bytes(plistlib.dumps(data))
            self.assertNotEqual(inspect().returncode, 0)
            data['ProgramArguments'][0] = str(helper)
            env['PHAROS_TEST_PROGRAM'] = str(helper)
            data['EnvironmentVariables']['PHAROS_BINARY'] = str(release_bin / 'pharos')
            env['PHAROS_TEST_BINARY'] = str(release_bin / 'pharos')
            service.write_bytes(plistlib.dumps(data))
            self.assertNotEqual(inspect().returncode, 0)
            data['ProgramArguments'][0] = '/unrelated/helper'
            service.write_bytes(plistlib.dumps(data))
            self.assertNotEqual(inspect().returncode, 0)
            data['ProgramArguments'][0] = str(helper)
            data['EnvironmentVariables']['PHAROS_BINARY'] = str(binary)
            service.write_bytes(plistlib.dumps(data))
            env['PHAROS_TEST_PROGRAM'] = str(helper) + '-other'
            self.assertNotEqual(inspect().returncode, 0)

    def test_update_inspect_systemd_checks_service_identity(self):
        source = Path(__file__).resolve().parents[2] / 'Scripts/pharos-node'
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            (root / 'uname').write_text('#!/bin/sh\necho Linux\n')
            (root / 'uname').chmod(0o700)
            helper = root / 'pharos-node'
            helper.write_bytes(source.read_bytes())
            helper.chmod(0o700)
            node = root / 'node'
            node.mkdir()
            unit = root / '.config/systemd/user/pharos-node.service'
            unit.parent.mkdir(parents=True)
            unit.write_text(f'# Pharos Node home: {node}\n[Service]\nExecStart="{helper}" run\nEnvironment="PHAROS_NODE_HOME={node}"\nEnvironment="PHAROS_BINARY={sys.executable}"\n')
            systemctl = root / 'systemctl'
            systemctl.write_text('#!/bin/sh\nprintf "LoadState=loaded\\nActiveState=active\\nFragmentPath=%s\\nExecStart={ path=%s ; argv[]=%s run ; }\\nEnvironment=PHAROS_NODE_HOME=%s PHAROS_BINARY=%s\\n" "$PHAROS_TEST_UNIT" "$PHAROS_TEST_HELPER" "$PHAROS_TEST_HELPER" "$PHAROS_NODE_HOME" "$PHAROS_BINARY"\n')
            systemctl.chmod(0o700)
            env = os.environ.copy()
            env.pop('PHAROS_SERVICE_MANAGER', None)
            env.update(HOME=str(root), XDG_CONFIG_HOME=str(root / '.config'),
                       PATH=str(root) + ':' + env.get('PATH', ''), PHAROS_BINARY=sys.executable,
                       PHAROS_NODE_HOME=str(node), PHAROS_SERVICE_HELPER_EXPECTED_PATH=str(helper),
                       PHAROS_TEST_UNIT=str(unit), PHAROS_TEST_HELPER=str(helper))
            def inspect():
                return subprocess.run(['bash', str(helper), 'update-inspect'], env=env,
                                      capture_output=True, text=True, timeout=10)
            result = inspect()
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)['manager'], 'systemd')
            env['PHAROS_TEST_HELPER'] = '/unrelated'
            self.assertNotEqual(inspect().returncode, 0)

    def test_setup_refuses_both_homebrew_service_labels(self):
        helper = Path(__file__).resolve().parents[2] / 'Scripts/pharos-node'
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            self.simulate_macos(root)
            launchctl = root / 'launchctl'
            launchctl.write_text('#!/bin/sh\n[ "$1" = print ] && [ "$2" = "gui/$(id -u)/$PHAROS_TEST_SERVICE_LABEL" ]\n')
            launchctl.chmod(0o700)
            openssl = root / 'openssl'
            openssl.write_text('#!/bin/sh\necho "Unexpected token creation" >&2\nexit 99\n')
            openssl.chmod(0o700)
            for label in ('homebrew.mxcl.pharos', 'sh.brew.pharos'):
                with self.subTest(label=label):
                    env = os.environ.copy()
                    env.pop('PHAROS_SERVICE_MANAGER', None)
                    env.update(HOME=str(root), PATH=str(root) + ':' + env.get('PATH', ''),
                               PHAROS_BINARY=sys.executable,
                               PHAROS_NODE_HOME=str(root / label),
                               PHAROS_TEST_SERVICE_LABEL=label)
                    master, terminal = pty.openpty()
                    try:
                        result = subprocess.run(['bash', str(helper), 'setup'], env=env,
                                                stdin=terminal, capture_output=True, text=True, timeout=10)
                    finally:
                        os.close(terminal)
                        os.close(master)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn('Stop the Homebrew service', result.stderr)
                    self.assertFalse((root / label / 'owner-token').exists())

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
