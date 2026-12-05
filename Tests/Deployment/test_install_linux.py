"""Native signature/extraction/activation tests; fixture CLI is not service acceptance."""
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tarfile
import tempfile
import unittest

INSTALLER = Path(__file__).resolve().parents[2] / "Scripts/install.sh"


@unittest.skipUnless(platform.system() == "Linux", "Linux installer native commands")
class LinuxInstallerTests(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory()
        self.addCleanup(self.scratch.cleanup)
        self.root = Path(self.scratch.name)
        self.keys = self.root / "keys"
        self.keys.mkdir(mode=0o700)
        for tool in ("gpg", "gpgv", "sha256sum", "systemctl", "getconf"):
            self.assertIsNotNone(shutil.which(tool), f"required native test prerequisite: {tool}")
        self.gpg("--pinentry-mode", "loopback", "--passphrase", "", "--quick-generate-key",
                 "Pharos Installer Fixture", "ed25519", "sign", "1d")
        self.assets = self.root / "assets"
        self.assets.mkdir()
        (self.assets / "release-signing-public-key.asc").write_bytes(self.gpg("--armor", "--export"))
        self.home = self.root / "home with spaces"
        self.home.mkdir()
        tools = self.root / "tools"
        tools.mkdir()
        # Only transport/host selection are redirected; gpgv, tar, sha256sum,
        # JSON parsing, receipts and activation run their native implementations.
        (tools / "uname").write_text("#!/bin/sh\ncase $1 in -s) echo Linux;; -m) echo x86_64;; esac\n")
        (tools / "curl").write_text("""#!/usr/bin/env python3
import os,shutil,sys
from pathlib import Path
shutil.copyfile(Path(os.environ['FIXTURE_ASSETS'])/sys.argv[-3].rsplit('/',1)[1],sys.argv[-1])
""")
        for p in tools.iterdir():
            p.chmod(0o700)
        self.env = os.environ.copy()
        self.env.update(HOME=str(self.home), PATH=str(tools) + ":" + self.env.get("PATH", ""),
                        PHAROS_INSTALL_ONLY="1", FIXTURE_ASSETS=str(self.assets))
        self.env.pop("PHAROS_INSTALL_VERSION", None)

    def gpg(self, *args):
        p = subprocess.run(["gpg", "--no-options", "--homedir", str(self.keys), "--batch", *args],
                           capture_output=True, check=True)
        return p.stdout

    def package(self, *, printed_version="2.0.3", package_platform="linux-amd64"):
        stage = self.root / "bundle" / "pharos-core-2.0.3-linux-amd64"
        (stage / "bin").mkdir(parents=True)
        (stage / "bin/pharos").write_text(f"#!/bin/sh\necho 'pharos {printed_version}'\n")
        (stage / "bin/pharos-node").write_text("#!/bin/sh\nexit 0\n")
        for p in (stage / "bin").iterdir():
            p.chmod(0o755)
        files = {str(p.relative_to(stage)): hashlib.sha256(p.read_bytes()).hexdigest()
                 for p in stage.rglob("*") if p.is_file()}
        manifest = stage / "MANIFEST.json"
        manifest.write_text(json.dumps({"release": "2.0.3", "platform": package_platform, "files": files}))
        files["MANIFEST.json"] = hashlib.sha256(manifest.read_bytes()).hexdigest()
        (stage / "SHA256SUMS").write_text("".join(f"{h}  {p}\n" for p, h in sorted(files.items())))
        archive = self.assets / "pharos-linux-amd64.tar.gz"
        with tarfile.open(archive, "w:gz") as tar:
            tar.add(stage, arcname=stage.name)
        (self.assets / (archive.name + ".sha256")).write_text(hashlib.sha256(archive.read_bytes()).hexdigest() + "  " + archive.name + "\n")
        self.gpg("--armor", "--detach-sign", "--output", str(archive) + ".asc", str(archive))
        return archive

    def install(self):
        return subprocess.run(["sh", str(INSTALLER)], env=self.env, capture_output=True, text=True, timeout=30)

    def test_signed_package_installs_and_records_the_shell_owner(self):
        self.package()
        p = self.install()
        self.assertEqual(p.returncode, 0, p.stderr)
        current = self.home / ".local/share/pharos/current"
        receipt = json.loads((current / "INSTALLATION.json").read_text())
        self.assertEqual(receipt, {"schemaVersion": 1, "manager": "shell", "entrypoint": str(current / "bin/pharos"), "installRoot": str(self.home / ".local/share/pharos"), "binDir": str(self.home / ".local/bin")})
        entry = self.home / ".local/bin/pharos"
        self.assertTrue(entry.is_symlink())
        self.assertEqual(subprocess.check_output([str(entry), "--version"], text=True).strip(), "pharos 2.0.3")
        self.assertFalse((self.home / ".local/state/pharos-node").exists())

    def test_tampered_archive_is_rejected_before_activation(self):
        archive = self.package()
        stage = self.root / "bundle/pharos-core-2.0.3-linux-amd64"
        helper = stage / "bin/pharos-node"
        helper.write_text("#!/bin/sh\necho tampered-helper\n")
        manifest = stage / "MANIFEST.json"
        value = json.loads(manifest.read_text())
        value["files"]["bin/pharos-node"] = hashlib.sha256(helper.read_bytes()).hexdigest()
        manifest.write_text(json.dumps(value))
        hashes = {str(p.relative_to(stage)): hashlib.sha256(p.read_bytes()).hexdigest()
                  for p in stage.rglob("*") if p.is_file() and p.name != "SHA256SUMS"}
        (stage / "SHA256SUMS").write_text("".join(f"{h}  {p}\n" for p, h in sorted(hashes.items())))
        with tarfile.open(archive, "w:gz") as tar:
            tar.add(stage, arcname=stage.name)
        # A self-consistent checksum cannot replace the publisher's signature.
        (self.assets / (archive.name + ".sha256")).write_text(hashlib.sha256(archive.read_bytes()).hexdigest() + "  " + archive.name + "\n")
        p = self.install()
        self.assertNotEqual(p.returncode, 0)
        self.assertIn("signature verification failed", p.stderr)
        self.assertFalse((self.home / ".local/share/pharos/current").exists())

    def test_signature_from_an_untrusted_key_is_rejected(self):
        self.package()
        self.gpg("--pinentry-mode", "loopback", "--passphrase", "", "--quick-generate-key",
                 "Untrusted Fixture", "ed25519", "sign", "1d")
        (self.assets / "release-signing-public-key.asc").write_bytes(self.gpg("--armor", "--export", "Untrusted Fixture"))
        p = self.install()
        self.assertNotEqual(p.returncode, 0)
        self.assertIn("signature verification failed", p.stderr)
        self.assertFalse((self.home / ".local/share/pharos/current").exists())

    def test_unrunnable_candidate_preserves_the_previous_installation(self):
        self.package(printed_version="0.1.0")
        base = self.home / ".local/share/pharos"
        old = base / "releases/2.0.2"
        old.mkdir(parents=True)
        (base / "current").symlink_to(old)
        p = self.install()
        self.assertNotEqual(p.returncode, 0)
        self.assertIn("Executable version differs", p.stderr)
        self.assertEqual((base / "current").resolve(), old)

    def test_wrong_platform_manifest_is_rejected_before_activation(self):
        self.package(package_platform="linux-arm64")
        p = self.install()
        self.assertNotEqual(p.returncode, 0)
        self.assertFalse((self.home / ".local/share/pharos/current").exists())


if __name__ == "__main__":
    unittest.main()
