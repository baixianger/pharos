#!/usr/bin/env python3
"""Sign and notarize the two macOS Core executables without importing private keys into Keychain."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary-dir', type=Path, required=True)
    p.add_argument('--output-dir', type=Path, required=True)
    p.add_argument('--rcodesign', type=Path, required=True)
    p.add_argument('--key-id', required=True)
    p.add_argument('--issuer', required=True)
    args = p.parse_args()
    os.umask(0o077)
    key = os.environ['PHAROS_SIGNING_KEY_FILE']
    cert = os.environ['PHAROS_SIGNING_CERT_FILE']
    notary = os.environ['PHAROS_NOTARY_KEY_FILE']
    output = args.output_dir.resolve()
    output.mkdir(parents=True, exist_ok=False)
    stage = output / 'bin'
    stage.mkdir()
    binaries = {}
    for name in ('pharos', 'pharos-magpie-reader'):
        target = stage / name
        shutil.copyfile(args.binary_dir / name, target)
        target.chmod(0o755)
        subprocess.run([str(args.rcodesign.resolve()), 'sign', '--pem-file', key,
                        '--certificate-der-file', cert, '--for-notarization',
                        '--binary-identifier', 'me.pai.pharos.' + ('node' if name == 'pharos' else 'magpie-reader'), str(target)], check=True)
        subprocess.run(['codesign', '--verify', '--strict', '-R',
                        '=anchor apple generic and certificate leaf[subject.OU] = "TN7ZDD72P2" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists', str(target)], check=True)
        details = subprocess.run(['codesign', '-dvvv', str(target)], capture_output=True, text=True, check=True).stderr
        if 'Timestamp=' not in details or 'runtime' not in details:
            raise RuntimeError('Missing secure timestamp or hardened runtime')
        (output / (name + '.signature.txt')).write_text(details)
        binaries[name] = sha(target)
    reader = json.loads((args.binary_dir / 'pharos-magpie-reader.json').read_text())
    reader['unsignedBinarySha256'] = reader['binarySha256']
    reader['binarySha256'] = binaries['pharos-magpie-reader']
    reader['signing'] = 'Developer ID Application; secure timestamp; hardened runtime'
    (stage / 'pharos-magpie-reader.json').write_text(json.dumps(reader, indent=2) + '\n')
    shutil.copyfile(args.binary_dir / 'pharos-magpie-reader.LICENSE', stage / 'pharos-magpie-reader.LICENSE')
    archive = output / 'notarization.zip'
    subprocess.run(['ditto', '--norsrc', '-c', '-k', '--keepParent', str(stage), str(archive)], check=True)
    print('Submitting signed Core executables to Apple…', flush=True)
    result = subprocess.run(['xcrun', 'notarytool', 'submit', str(archive), '--key', notary,
                             '--key-id', args.key_id, '--issuer', args.issuer, '--wait',
                             '--timeout', '20m', '--output-format', 'json'], check=True, capture_output=True, text=True)
    receipt = json.loads(result.stdout)
    (output / 'notary-response.json').write_text(json.dumps(receipt, indent=2) + '\n')
    if receipt.get('status') != 'Accepted':
        raise RuntimeError('Apple did not accept the notarization; inspect notary-response.json')
    receipt.update(binaries=binaries, submittedSha256=sha(archive))
    (output / 'notarization.json').write_text(json.dumps(receipt, indent=2) + '\n')
    print('Apple notarization Accepted: ' + receipt['id'])
    # Standalone Mach-O files cannot carry stapled tickets. Online Gatekeeper
    # lookup uses their signed code hashes; keep the Apple receipt with the release.


if __name__ == '__main__':
    main()
