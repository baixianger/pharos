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
                                       "entrypoint": str(entrypoint)})
            self.assertEqual(Path(receipt["entrypoint"]).resolve(strict=True),
                             (home / ".local/bin/pharos").resolve(strict=True))
            self.assertFalse((home / "Library/Application Support/PharosNode").exists())


if __name__ == "__main__":
    unittest.main()
