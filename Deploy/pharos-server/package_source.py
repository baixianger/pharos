#!/usr/bin/env python3
"""Create a reviewable source-only bundle from the current working tree.

No repository reset, remote operations, dependency resolution, or build is performed.
The output must be a new file and must not be inside an included source directory.
"""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import tarfile
import tomllib

ROOT = Path(__file__).resolve().parents[2]
DENIED_COMPONENTS = {'.git', 'target', 'internal', 'node_modules', 'dist', '__pycache__', '.ssh'}
DENIED_NAME = re.compile(r'(^\.env($|\.)|(^|[._-])(secret|secrets|credential|credentials|password|token|private)([._-]|$)|\.(pem|key|p12|pfx|sqlite|db)$)', re.I)
WEB_ROOT_FILES = {'package.json', 'package-lock.json', 'index.html', 'vite.config.ts', 'tsconfig.json', 'tsconfig.app.json', 'tsconfig.node.json'}
WEB_SUFFIXES = {'.ts', '.tsx', '.css', '.svg', '.png', '.jpg', '.jpeg', '.webp', '.woff', '.woff2'}
WEB_EXACT_RESOURCES = {
    'apps/web/src/components/ui/README.md',
    'apps/web/public/provider-icons/LICENSE',
    'apps/web/public/third-party-licenses/shadcn-code-block-MIT.txt',
}
RUST_SUFFIXES = {'.rs', '.sql', '.json'}
RUST_EXACT_RESOURCES = {
    'rust/crates/pharos-server/src/identity/backup_restore.py',
}
BETTER_AUTH_EXACT_RESOURCES = {
    'rust/third_party/better-auth/crates/api/src/plugins/oauth/popup/complete.js',
    'rust/third_party/better-auth/crates/api/src/plugins/open_api/reference.html',
    'rust/third_party/better-auth/crates/api/src/plugins/open_api/LICENSE.BETTER-AUTH',
    'rust/third_party/better-auth/crates/core/src/openapi/UPSTREAM-LICENSE.md',
    'rust/third_party/better-auth/crates/core/src/store/schema/UPSTREAM-LICENSE.md',
    'rust/third_party/better-auth/crates/seaorm/src/store/schema_preflight/UPSTREAM-LICENSE.md',
}

def reviewed_web_resource(path):
    return path.suffix.lower() in WEB_SUFFIXES or path.as_posix() in WEB_EXACT_RESOURCES

# Only these explicit Cargo targets outside src are permitted into a release bundle.
# New or changed target declarations require review; tests/examples are not built.
EXPLICIT_OUTSIDE_SRC = {
    'rust/crates/pharos-daemon/examples/chat_api_acceptance.rs',
    'rust/crates/pharos-daemon/examples/node_directory_bridge_fixture.rs',
    'rust/crates/pharos-daemon/examples/node_hitl_bridge_fixture.rs',
    'rust/crates/pharos-daemon/examples/owner_session_counted_fixture.rs',
    'rust/crates/pharos-server/examples/pg_measured_init.rs',
    'rust/crates/pharos-server/examples/pg_node_init.rs',
    'rust/crates/pharos-server/examples/superagent_go_smoke.rs',
    'rust/crates/pharos-http/examples/server_identity_loopback.rs',
    'rust/crates/pharos-cli/examples/chat_cli_acceptance.rs',
    'rust/crates/pharos-cli/tests/headless_daemon.rs',
    'rust/crates/pharos-cli/tests/node_client.rs',
    'rust/crates/pharos-cli/tests/pairing_live.rs',
    'rust/crates/pharos-cli/tests/chat_commands.rs',
}
BETTER_AUTH_EXPLICIT_OUTSIDE_SRC = {
    'rust/third_party/better-auth/examples/admin_permissions.rs',
    'rust/third_party/better-auth/examples/axum_server.rs',
    'rust/third_party/better-auth/examples/postgres_usage.rs',
    'rust/third_party/better-auth/scripts/generate_docs_openapi.rs',
    'rust/third_party/better-auth/scripts/openapi_alignment_report.rs',
    'rust/third_party/better-auth/scripts/sync_better_auth_openapi.rs',
}
# Verified non-secret upstream Rust source files/directories in vendored better-auth/crates/.
BETTER_AUTH_ALLOWED_DIR_COMPONENTS = {
    ('rust', 'third_party', 'better-auth', 'crates', 'api', 'src', 'plugins', 'email_password'),
    ('rust', 'third_party', 'better-auth', 'crates', 'api', 'src', 'plugins', 'one_time_token'),
    ('rust', 'third_party', 'better-auth', 'crates', 'api', 'src', 'plugins', 'password_management'),
    ('rust', 'third_party', 'better-auth', 'crates', 'core', 'src', 'config', 'secrets'),
    ('rust', 'third_party', 'better-auth', 'crates', 'core', 'src', 'utils', 'password'),
    ('rust', 'third_party', 'better-auth', 'crates', 'seaorm', 'src', 'store', 'plugin_rows', 'legacy_private_tests'),
}
BETTER_AUTH_ALLOWED_FILES = {
    'rust/third_party/better-auth/crates/api/src/plugins/email_password.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/email_verification/token.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/oauth/apple_client_secret_tests.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/oauth/id_token.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/oauth/native_token_tests.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/oauth/providers/apple/client_secret.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/oauth/providers/token_http.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/oauth/social_token_wire_tests.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/oauth/token.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/oauth/token_duration_tests.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/oauth/token_record.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/oauth/token_record_tests.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/oauth/token_tests.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/one_time_token.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/passkey/credential.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/passkey/credential_id_authentication_tests.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/passkey/credential_reopen_tests.rs',
    'rust/third_party/better-auth/crates/api/src/plugins/passkey/credential_tests.rs',
    'rust/third_party/better-auth/crates/core/src/config/secrets.rs',
    'rust/third_party/better-auth/crates/core/src/store/ephemeral/id_slot_tests/plugin_credentials.rs',
    'rust/third_party/better-auth/crates/core/src/store/ephemeral/serial_primary_tests/plugin_credentials.rs',
    'rust/third_party/better-auth/crates/core/src/utils/password.rs',
    'rust/third_party/better-auth/crates/seaorm/src/store/plugin_rows/legacy_private_tests.rs',
    'rust/third_party/better-auth/crates/seaorm/src/store/session_token_delete_tests.rs',
}

def explicit_target_paths(crate):
    """Fail closed on unrecognized Cargo target syntax; use paths, never edit TOML."""
    raw = (crate / 'Cargo.toml').read_text(encoding='utf-8')
    sections = re.split(r'(?m)^(?=\s*\[)', raw)
    result = []
    for section in sections:
        first = section.splitlines()[0].strip() if section.splitlines() else ''
        match = re.fullmatch(r'\[\[(bin|example|test|bench)\]\]', first)
        if not match:
            if re.match(r'\[\[\s*(bin|example|test|bench)\s*\]\]', first):
                raise ValueError('unrecognized Cargo target header')
            continue
        kind = match.group(1)
        props = {}
        for line in section.splitlines()[1:]:
            m = re.match(r'^\s*(name|path)\s*=\s*(.+?)\s*$', line)
            if m:
                if m.group(1) in props:
                    raise ValueError('duplicate Cargo target field')
                try: props[m.group(1)] = json.loads(m.group(2))
                except (ValueError, TypeError): raise ValueError('unrecognized Cargo target field')
        name = props.get('name')
        if not isinstance(name, str) or not re.fullmatch(r'[A-Za-z0-9_-]+', name):
            raise ValueError('unrecognized Cargo target name')
        path = props.get('path')
        if path is None:
            if kind == 'bin': raise ValueError('explicit bin requires reviewed path')
            path = {'example': 'examples', 'test': 'tests', 'bench': 'benches'}[kind] + '/' + name + '.rs'
        if not isinstance(path, str): raise ValueError('unrecognized Cargo target path')
        relative = Path(path)
        if relative.is_absolute() or '..' in relative.parts or relative.suffix != '.rs':
            raise ValueError('unsafe Cargo target path')
        result.append((crate / relative).relative_to(ROOT).as_posix())
    return result


def _better_auth_exception(parts, index, posix, suffix):
    if suffix != '.rs':
        return False
    if posix in BETTER_AUTH_ALLOWED_FILES and index == len(parts) - 1:
        return True
    prefix = parts[:index + 1]
    if prefix in BETTER_AUTH_ALLOWED_DIR_COMPONENTS:
        return posix.startswith('/'.join(prefix) + '/')
    return False


def forbidden(path):
    # This pinned upstream plugin masks secrets in UI; its name is not a secret.
    # Only these two reviewed package directories have that exception.
    parts = path.parts
    posix = path.as_posix()
    suffix = path.suffix.lower()
    exception = (len(parts) >= 6 and parts[:4] == ('apps', 'web', 'vendor', 'dsh')
                 and parts[4] in ('plugins', 'LICENSES')
                 and parts[5] == 'dsh-client-ui-secret-mask')
    return any(part in DENIED_COMPONENTS or
               (DENIED_NAME.search(part) and not (exception and i == 5)
                and not _better_auth_exception(parts, i, posix, suffix))
               for i, part in enumerate(parts))


def _collect_rust_src(src, files, exact_resources):
    if src.is_symlink() or not src.is_dir():
        raise ValueError('missing or linked source tree: ' + str(src.relative_to(ROOT)))
    for p in sorted(src.rglob('*')):
        if p.is_symlink():
            raise ValueError('symlink in source tree: ' + str(p.relative_to(ROOT)))
        if p.is_file():
            rel_posix = p.relative_to(ROOT).as_posix()
            if p.suffix not in RUST_SUFFIXES and rel_posix not in exact_resources:
                raise ValueError('unreviewed Rust source resource: ' + rel_posix)
            files.append(p)


def _collect_better_auth(files):
    ba = ROOT / 'rust/third_party/better-auth'
    if not ba.exists():
        return set()
    if ba.is_symlink() or not ba.is_dir():
        raise ValueError('unexpected better-auth entry: ' + str(ba.relative_to(ROOT)))
    files.append(ba / 'Cargo.toml')
    explicit = explicit_target_paths(ba)
    _collect_rust_src(ba / 'src', files, BETTER_AUTH_EXACT_RESOURCES)
    crates = ba / 'crates'
    if crates.is_symlink() or not crates.is_dir():
        raise ValueError('missing or linked better-auth crates tree: ' + str(crates.relative_to(ROOT)))
    for crate in sorted(crates.iterdir()):
        if crate.is_symlink() or not crate.is_dir():
            raise ValueError('unexpected crate entry: ' + str(crate.relative_to(ROOT)))
        files.append(crate / 'Cargo.toml')
        explicit.extend(explicit_target_paths(crate))
        _collect_rust_src(crate / 'src', files, BETTER_AUTH_EXACT_RESOURCES)
    outside = {name for name in explicit if '/src/' not in name}
    if outside != BETTER_AUTH_EXPLICIT_OUTSIDE_SRC:
        raise ValueError('better-auth Cargo explicit target set changed; review required')
    for name in sorted(outside):
        files.append(ROOT / name)
    for name in explicit:
        if '/src/' in name and ROOT / name not in files:
            raise ValueError('Cargo target missing from source allowlist: ' + name)
    return outside


def candidate_files():
    files = [ROOT / 'rust/Cargo.toml', ROOT / 'rust/Cargo.lock']
    crates = ROOT / 'rust/crates'
    explicit = []
    workspace = tomllib.loads((ROOT / 'rust/Cargo.toml').read_text(encoding='utf-8'))
    members = workspace.get('workspace', {}).get('members', [])
    if not members or len(members) != len(set(members)):
        raise ValueError('invalid workspace members')
    for member in sorted(members):
        parts = Path(member).parts
        if len(parts) != 2 or parts[0] != 'crates' or parts[1] in ('.', '..'):
            raise ValueError('unsupported workspace member: ' + str(member))
        crate = crates / parts[1]
        if crate.is_symlink() or not crate.is_dir():
            raise ValueError('missing or linked workspace crate: ' + member)
        files.append(crate / 'Cargo.toml')
        explicit.extend(explicit_target_paths(crate))
        build = crate / 'build.rs'
        if build.exists() or build.is_symlink():
            files.append(build)
        _collect_rust_src(crate / 'src', files, RUST_EXACT_RESOURCES)
    outside = {name for name in explicit if '/src/' not in name}
    if outside != EXPLICIT_OUTSIDE_SRC:
        raise ValueError('Cargo explicit target set changed; review required')
    for name in sorted(outside):
        files.append(ROOT / name)
    for name in explicit:
        if '/src/' in name and ROOT / name not in files:
            raise ValueError('Cargo target missing from source allowlist: ' + name)
    _collect_better_auth(files)
    web = ROOT / 'apps/web'
    files.extend(web / name for name in sorted(WEB_ROOT_FILES))
    for dirname in ('src', 'public', 'registry-blocks'):
        directory = web / dirname
        if dirname == 'registry-blocks' and not directory.exists() and not directory.is_symlink():
            continue  # optional, absent after component migration
        if directory.is_symlink() or not directory.is_dir():
            raise ValueError('missing or linked web tree: ' + str(directory.relative_to(ROOT)))
        for p in sorted(directory.rglob('*')):
            if dirname == 'public' and 'dsh-session' in p.relative_to(directory).parts:
                continue  # generated during the image build, never source input
            if dirname == 'registry-blocks' and ('original' in p.relative_to(directory).parts
                                                 or p.suffix.lower() not in WEB_SUFFIXES):
                continue  # retain only adapted runtime source in the image context
            if p.is_symlink():
                raise ValueError('symlink in web tree: ' + str(p.relative_to(ROOT)))
            if p.is_file() and not re.search(r'\.(test|spec)\.[^.]+$', p.name):
                if not reviewed_web_resource(p.relative_to(ROOT)):
                    raise ValueError('unreviewed Web source resource: ' + str(p.relative_to(ROOT)))
                files.append(p)
    # Rebuild the isolated Session UI from locked dependencies and the committed,
    # manifest-verified vendor snapshot, never a locally generated public tree.
    build = ROOT / 'apps/web/dsh-session-build'
    for name in ('package.json', 'package-lock.json', 'vite.config.ts',
                 'vite.isolated.config.ts', 'isolated-session.html', 'scripts/templates/boot-facade.js'):
        files.append(build / name)
    for p in sorted((build / 'src').rglob('*')):
        if p.is_symlink():
            raise ValueError('symlink in dsh-session build source: ' + str(p.relative_to(ROOT)))
        if p.is_file() and 'fixtures' not in p.relative_to(build / 'src').parts:
            if p.suffix not in {'.ts', '.js', '.css', '.json'}:
                raise ValueError('unreviewed dsh-session build source: ' + str(p.relative_to(ROOT)))
            files.append(p)
    vendor = ROOT / 'apps/web/vendor/dsh'
    manifest = json.loads((vendor / 'MANIFEST.json').read_text(encoding='utf-8'))
    names = {'MANIFEST.json', 'boot-facade.js', 'boot-graph.js'}
    for package in manifest['packages']:
        names.add(package['licenseFile'])
        names.update(entry['path'] for entry in package['files'])
    for name in sorted(names):
        relative = Path(name)
        if relative.is_absolute() or '..' in relative.parts:
            raise ValueError('unsafe vendor manifest path: ' + name)
        files.append(vendor / relative)
    files.extend([ROOT / 'Scripts/verify_dsh_vendor.mjs', ROOT / 'THIRD_PARTY_NOTICES.md'])
    for name in ('Dockerfile', 'Dockerfile.dockerignore', 'Dockerfile.web-overlay',
                 'Dockerfile.web-overlay.dockerignore', 'compose.yaml', 'compose.worker.yaml', 'Caddyfile', 'README.md'):
        files.append(ROOT / 'Deploy/pharos-server' / name)
    for p in files:
        relative = p.relative_to(ROOT)
        if forbidden(relative) or p.is_symlink() or not p.is_file():
            raise ValueError('prohibited or missing file: ' + str(relative))
        if any(parent.is_symlink() for parent in p.parents if parent != ROOT and ROOT in parent.parents):
            raise ValueError('linked parent: ' + str(relative))
    return sorted(files, key=lambda p: p.relative_to(ROOT).as_posix())


def snapshot():
    result = {}
    for path in candidate_files():
        before = path.stat()
        data = path.read_bytes()
        after = path.stat()
        if (before.st_ino, before.st_size, before.st_mtime_ns) != (after.st_ino, after.st_size, after.st_mtime_ns):
            raise RuntimeError('source changed while reading: ' + str(path.relative_to(ROOT)))
        result[path.relative_to(ROOT).as_posix()] = data
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path, help='New .tar.gz path; no existing file is overwritten')
    args = parser.parse_args()
    output = args.output.absolute()
    if not output.name.endswith('.tar.gz'):
        parser.error('output must end with .tar.gz')
    if output.exists() or output.is_symlink():
        parser.error('output already exists')
    files = snapshot()
    ba_outside = BETTER_AUTH_EXPLICIT_OUTSIDE_SRC if (ROOT / 'rust/third_party/better-auth').exists() else set()
    manifest = {'format': 1, 'source': 'working-tree', 'source_only_cargo_targets': sorted(EXPLICIT_OUTSIDE_SRC | ba_outside), 'files': {name: hashlib.sha256(data).hexdigest() for name, data in files.items()}}
    manifest_bytes = (json.dumps(manifest, indent=2, sort_keys=True) + '\n').encode()
    files['SOURCE-MANIFEST.json'] = manifest_bytes
    # A second snapshot catches modifications/additions/deletions during collection.
    current = snapshot()
    if set(current) != set(manifest['files']) or any(hashlib.sha256(data).hexdigest() != manifest['files'][name] for name, data in current.items()):
        raise RuntimeError('source changed during packaging; freeze and retry')
    output.parent.mkdir(parents=True, exist_ok=True)
    with open(output, 'xb') as raw:
        with tarfile.open(fileobj=raw, mode='w:gz') as archive:
            for name, data in sorted(files.items()):
                info = tarfile.TarInfo(name)
                info.size = len(data)
                info.mode = 0o644
                info.mtime = 0
                archive.addfile(info, io.BytesIO(data))
    with tarfile.open(output, 'r:gz') as archive:
        names = archive.getnames()
        if set(names) != set(files) or len(names) != len(set(names)):
            raise RuntimeError('archive member mismatch')
        for member in archive.getmembers():
            if not member.isfile() or forbidden(Path(member.name)) or member.name.startswith('/') or '..' in Path(member.name).parts:
                raise RuntimeError('forbidden archive member')
            extracted = archive.extractfile(member)
            if extracted is None or hashlib.sha256(extracted.read()).digest() != hashlib.sha256(files[member.name]).digest():
                raise RuntimeError('archive digest mismatch: ' + member.name)
    # A final re-read also detects changes while the archive was being written.
    current = snapshot()
    if set(current) != set(manifest['files']) or any(hashlib.sha256(data).hexdigest() != manifest['files'][name] for name, data in current.items()):
        raise RuntimeError('source changed during archive creation; output is invalid, freeze and choose a new output')
    print(json.dumps({'archive': str(output), 'sha256': hashlib.sha256(output.read_bytes()).hexdigest(), 'files': len(manifest['files']), 'manifest_sha256': hashlib.sha256(manifest_bytes).hexdigest()}))


if __name__ == '__main__':
    main()
