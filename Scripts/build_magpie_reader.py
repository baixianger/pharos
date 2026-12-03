#!/usr/bin/env python3
"""Build Pharos native Session/quota adapters against an immutable Magpie checkout."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile

REVISION = "88b65d7584a542222dd6314298a467375c6823af"
ROOT = Path(__file__).resolve().parents[1]


def run(command, **kwargs):
    return subprocess.run(command, check=True, **kwargs)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-dir", type=Path, help="Existing Git repository containing the pinned upstream commit; dirty files are never copied")
    parser.add_argument("--go", default="go", help="Go 1.26.8+ executable (toolchain download is disabled)")
    parser.add_argument("--output", type=Path, default=ROOT / "rust/target/debug/pharos-magpie-reader")
    args = parser.parse_args()
    os.umask(0o077)
    build_parent = ROOT / "internal/build/magpie-reader"
    build_parent.mkdir(parents=True, exist_ok=True)
    build = Path(tempfile.mkdtemp(prefix="pinned-", dir=build_parent))
    source = args.source_dir.resolve() if args.source_dir else build / "upstream"
    if args.source_dir is None:
        run(["git", "init", "--quiet", str(source)])
        run(["git", "-C", str(source), "fetch", "--quiet", "--depth=1", "https://github.com/yetone/magpie.git", REVISION])
    actual = subprocess.check_output(["git", "-C", str(source), "rev-parse", REVISION + "^{commit}"], text=True).strip()
    if actual != REVISION:
        raise RuntimeError("Upstream revision mismatch")
    archive = build / "upstream.tar"
    with archive.open("xb") as output:
        run(["git", "-C", str(source), "archive", "--format=tar", REVISION], stdout=output)
    snapshot = build / "source"
    snapshot.mkdir()
    with tarfile.open(archive) as upstream:
        for entry in upstream:
            path = Path(entry.name)
            if path.is_absolute() or ".." in path.parts or not (entry.isdir() or entry.isfile()):
                raise RuntimeError("Unexpected upstream archive entry")
            target = snapshot / path
            if entry.isdir():
                target.mkdir(parents=True, exist_ok=True)
            else:
                target.parent.mkdir(parents=True, exist_ok=True)
                with target.open("xb") as output:
                    shutil.copyfileobj(upstream.extractfile(entry), output)
                target.chmod(entry.mode & 0o700)
    overlay = snapshot / "cmd/pharos-magpie-reader"
    overlay.mkdir(parents=True)
    hashes = {}
    for name in ("main.go", "main_test.go", "quota.go", "quota_test.go"):
        origin = ROOT / "Tools/MagpieReader" / name
        shutil.copyfile(origin, overlay / name)
        hashes[name] = hashlib.sha256(origin.read_bytes()).hexdigest()
    for name in ("sessions_readonly.go", "sessions_readonly_test.go"):
        origin = ROOT / "Tools/MagpieReader" / name
        shutil.copyfile(origin, snapshot / "internal/sessions" / ("pharos_" + name))
        hashes[name] = hashlib.sha256(origin.read_bytes()).hexdigest()
    for name in ("provider_quota.go", "provider_quota_test.go"):
        origin = ROOT / "Tools/MagpieReader" / name
        shutil.copyfile(origin, snapshot / "internal/provider" / ("pharos_" + name))
        hashes[name] = hashlib.sha256(origin.read_bytes()).hexdigest()
    # Reuse OpenUntouched's existing snapshot implementation for AGY/app
    # stores too. Refuse a moved seam instead of silently patching new code.
    cursor = snapshot / "internal/sessions/cursor.go"
    original = cursor.read_text()
    seam = "func openAppStore(path string) (db *sql.DB, done func(), err error) {\n"
    if original.count(seam) != 1:
        raise RuntimeError("Pinned storage access seam differs")
    insertion = "\tif pharosSnapshotOnly { return OpenUntouched(path) }\n"
    cursor.write_text(original.replace(seam, seam + insertion))
    hashes["cursor.go.storage-seam"] = hashlib.sha256(cursor.read_bytes()).hexdigest()
    opencode = snapshot / "internal/sessions/opencode.go"
    original = opencode.read_text()
    seam = "\tdb, err := provider.OpenReadOnly(path)\n"
    if original.count(seam) != 1:
        raise RuntimeError("Pinned OpenCode storage access seam differs")
    insertion = "\tif pharosSnapshotOnly {\n\t\tdb, done, err := OpenUntouched(path); if err != nil { return nil }; db.SetMaxOpenConns(4); dbs[path], dbCleanup[path] = db, done; return db\n\t}\n"
    opencode.write_text(original.replace(seam, insertion + seam))
    hashes["opencode.go.storage-seam"] = hashlib.sha256(opencode.read_bytes()).hexdigest()
    for name, count in (("codex_catalog.go", 3), ("codex_resume.go", 1), ("codex_provider.go", 10)):
        path = snapshot / "internal/sessions" / name
        original = path.read_text()
        seam = 'sql.Open("sqlite",'
        if original.count(seam) != count:
            raise RuntimeError("Pinned Codex storage access seam differs: " + name)
        path.write_text(original.replace(seam, 'pharosOpenSQLite("sqlite",'))
        hashes[name + ".storage-seam"] = hashlib.sha256(path.read_bytes()).hexdigest()
    env = os.environ.copy()
    env.update(GOTOOLCHAIN="local", GOCACHE=str(ROOT / "internal/cache/go/build"), GOMODCACHE=str(ROOT / "internal/cache/go/mod"), MAGPIE_NO_ACCOUNTS="1")
    if env.get("GOOS", sys.platform) == "darwin":
        # cgo otherwise inherits the build Mac's SDK deployment target (27.2
        # on the release host), preventing older supported Macs from loading it.
        env["MACOSX_DEPLOYMENT_TARGET"] = "13.0"
        for flag in ("CGO_CFLAGS", "CGO_LDFLAGS"):
            env[flag] = env.get(flag, "") + " -mmacosx-version-min=13.0"
    go = str(Path(args.go).resolve()) if "/" in args.go else args.go
    run([go, "test", "-mod=readonly", "-tags", "nogui", "-count=1", "-v", "-run", "TestPharos|TestRequest|TestReadOnlyHistory|TestNativeResume|TestPrivatePortable|TestRejectShared", "./internal/sessions", "./internal/provider", "./cmd/pharos-magpie-reader"], cwd=snapshot, env=env)
    destination = args.output.resolve()
    destination.parent.mkdir(parents=True, exist_ok=True)
    # Build a fresh file, then atomically replace only this named build artifact.
    temporary = build / "pharos-magpie-reader"
    run([go, "build", "-mod=readonly", "-trimpath", "-buildvcs=false", "-tags", "nogui", "-o", str(temporary), "./cmd/pharos-magpie-reader"], cwd=snapshot, env=env)
    shutil.copyfile(snapshot / "LICENSE", destination.with_name(destination.name + ".LICENSE"))
    os.replace(temporary, destination)
    destination.chmod(0o700)
    manifest = {"upstreamRepository": "https://github.com/yetone/magpie", "upstreamRevision": REVISION, "license": "MIT", "overlaySha256": hashes, "builderSha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(), "upstreamArchiveSha256": hashlib.sha256(archive.read_bytes()).hexdigest(), "binarySha256": hashlib.sha256(destination.read_bytes()).hexdigest(), "goVersion": subprocess.check_output([go, "version"], text=True).strip(), "sourceSnapshot": str(snapshot), "tests": "actual adapter tests passed before build; upstream suite is separate"}
    destination.with_name(destination.name + ".json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(json.dumps({"output": str(destination), "upstreamRevision": REVISION, "binarySha256": manifest["binarySha256"]}))


if __name__ == "__main__":
    main()
