"""Exercise native macOS installer receipt/activation, not signing or service acceptance."""
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import tarfile
import tempfile
import unittest

INSTALLER = Path(__file__).resolve().parents[2] / "Scripts/install.sh"


@unittest.skipUnless(platform.system() == "Darwin" and platform.machine() == "arm64",
                     "native Apple Silicon installer commands")
class MacInstallerTests(unittest.TestCase):
    def test_receipt_and_activation_in_special_character_home(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            home = root / "home with 'quote' and \\ backslash"
            home.mkdir()
            assets = root / "assets"
            assets.mkdir()
            stage = root / "bundle" / "pharos-core-2.0.3-darwin-arm64"
            (stage / "bin").mkdir(parents=True)
            for name in ("pharos", "pharos-node", "pharos-magpie-reader"):
                path = stage / "bin" / name
                path.write_text("#!/bin/sh\nexit 99\n")
                path.chmod(0o755)
            manifest = stage / "MANIFEST.json"
            manifest.write_text(json.dumps({"release": "2.0.3", "platform": "darwin-arm64"}))
            files = {str(p.relative_to(stage)): hashlib.sha256(p.read_bytes()).hexdigest()
                     for p in stage.rglob("*") if p.is_file()}
            (stage / "SHA256SUMS").write_text("".join(f"{h}  {p}\n" for p, h in sorted(files.items())))
            archive = assets / "pharos-darwin-arm64.tar.gz"
            with tarfile.open(archive, "w:gz") as tar:
                tar.add(stage, arcname=stage.name)
            (assets / (archive.name + ".sha256")).write_text(
                hashlib.sha256(archive.read_bytes()).hexdigest() + "  " + archive.name + "\n")
            tools = root / "tools"
            tools.mkdir()
            # Transport and signature are stubbed; tar, shasum and plutil are native.
            (tools / "curl").write_text("""#!/usr/bin/env python3
import os, shutil, sys
from pathlib import Path
shutil.copyfile(Path(os.environ['FIXTURE_ASSETS']) / sys.argv[-3].rsplit('/', 1)[1], sys.argv[-1])
""")
            (tools / "codesign").write_text("#!/bin/sh\nexit 0\n")
            for path in tools.iterdir():
                path.chmod(0o700)
            env = os.environ.copy()
            env.update(HOME=str(home), PATH=str(tools) + ":" + env.get("PATH", ""),
                       PHAROS_INSTALL_ONLY="1", FIXTURE_ASSETS=str(assets))
            env.pop("PHAROS_INSTALL_VERSION", None)
            result = subprocess.run(["sh", str(INSTALLER)], env=env, capture_output=True,
                                    text=True, timeout=30)
            self.assertEqual(result.returncode, 0, result.stderr)
            current = home / ".local/share/pharos/current"
            receipt = json.loads((current / "INSTALLATION.json").read_text())
            entrypoint = current / "bin/pharos"
            self.assertEqual(receipt, {"schemaVersion": 1, "manager": "shell",
                                       "entrypoint": str(entrypoint),
                                       "installRoot": str(home / ".local/share/pharos"),
                                       "binDir": str(home / ".local/bin")})
            self.assertEqual(Path(receipt["entrypoint"]).resolve(strict=True),
                             (home / ".local/bin/pharos").resolve(strict=True))
            self.assertFalse((home / "Library/Application Support/PharosNode").exists())
            prepared_dir = root / "prepared"
            prepared_dir.mkdir(mode=0o700)
            before = os.readlink(current)
            env["PHAROS_INSTALL_PREPARE_DIR"] = str(prepared_dir)
            result = subprocess.run(["sh", str(INSTALLER)], env=env, capture_output=True, text=True, timeout=30)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(os.readlink(current), before)
            package = prepared_dir / "package"
            self.assertTrue(package.is_dir())
            env.pop("PHAROS_INSTALL_PREPARE_DIR")
            env["PHAROS_INSTALL_PREPARED_PACKAGE"] = str(package)
            (tools / "curl").write_text("#!/bin/sh\nexit 88\n")
            helper = package / "bin/pharos-node"
            original = helper.read_bytes()
            helper.write_bytes(b"corrupt")
            result = subprocess.run(["sh", str(INSTALLER)], env=env, capture_output=True, text=True, timeout=30)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(os.readlink(current), before)
            helper.write_bytes(original)
            result = subprocess.run(["sh", str(INSTALLER)], env=env, capture_output=True, text=True, timeout=30)
            self.assertEqual(result.returncode, 0, result.stderr)
            env.pop("PHAROS_INSTALL_PREPARED_PACKAGE")
            (tools / "curl").write_text("#!/usr/bin/env python3\nimport os, shutil, sys\nfrom pathlib import Path\nshutil.copyfile(Path(os.environ['FIXTURE_ASSETS']) / sys.argv[-3].rsplit('/', 1)[1], sys.argv[-1])\n")
            env["PHAROS_INSTALL_PREPARE_DIR"] = str(home / "link root")
            (home / "link root").symlink_to(prepared_dir)
            self.assertNotEqual(subprocess.run(["sh", str(INSTALLER)], env=env, capture_output=True, timeout=30).returncode, 0)
            env.pop("PHAROS_INSTALL_PREPARE_DIR")
            (home / "link root").unlink()
            custom_base = home / "custom root"
            custom_bin = home / "custom bin"
            env.update(PHAROS_INSTALL_ROOT=str(custom_base), PHAROS_INSTALL_BIN_DIR=str(custom_bin))
            result = subprocess.run(["sh", str(INSTALLER)], env=env, capture_output=True, text=True, timeout=30)
            self.assertEqual(result.returncode, 0, result.stderr)
            custom_receipt = json.loads((custom_base / "current/INSTALLATION.json").read_text())
            self.assertEqual(custom_receipt["installRoot"], str(custom_base))
            self.assertEqual(custom_receipt["binDir"], str(custom_bin))
            self.assertEqual(os.readlink(custom_bin / "pharos"), str(custom_base / "current/bin/pharos"))
            result = subprocess.run(["sh", str(INSTALLER)], env=env, capture_output=True, text=True, timeout=30)
            self.assertEqual(result.returncode, 0, result.stderr)
            (custom_bin / "pharos").unlink()
            (custom_bin / "pharos").write_text("preserve")
            result = subprocess.run(["sh", str(INSTALLER)], env=env, capture_output=True, text=True, timeout=30)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual((custom_bin / "pharos").read_text(), "preserve")
            env["PHAROS_INSTALL_ROOT"] = "relative"
            self.assertNotEqual(subprocess.run(["sh", str(INSTALLER)], env=env, capture_output=True, timeout=30).returncode, 0)
            symlink = home / "link root"
            symlink.symlink_to(custom_base)
            env["PHAROS_INSTALL_ROOT"] = str(symlink)
            self.assertNotEqual(subprocess.run(["sh", str(INSTALLER)], env=env, capture_output=True, timeout=30).returncode, 0)


if __name__ == "__main__":
    unittest.main()
