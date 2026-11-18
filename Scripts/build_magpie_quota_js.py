#!/usr/bin/env python3
"""Bundle pinned Magpie native JavaScript quota sources; no Magpie installation."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
REVISION = '62645eceb78daf84e95e41acb1ddaf02b403daae'

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--source-dir', type=Path)
    parser.add_argument('--output', type=Path, default=ROOT/'rust/target/debug/pharos-magpie-quota-js')
    args = parser.parse_args()
    os.umask(0o077)
    parent = ROOT/'internal/build/magpie-quota-js'; parent.mkdir(parents=True, exist_ok=True)
    stage = Path(tempfile.mkdtemp(prefix='pinned-', dir=parent))
    source = args.source_dir.resolve() if args.source_dir else stage/'upstream'
    if not args.source_dir:
        subprocess.run(['git','init','--quiet',str(source)],check=True)
        subprocess.run(['git','-C',str(source),'fetch','--quiet','--depth=1','https://github.com/magpie-community/plugins.git',REVISION],check=True)
    bundle = stage/'bundle'; bundle.mkdir()
    hashes = {}
    for name in ('index.mjs','native-session.mjs'):
        data = subprocess.check_output(['git','-C',str(source),'show',f'{REVISION}:packages/cursor/{name}'])
        hashes[name] = hashlib.sha256(data).hexdigest()
        if name == 'index.mjs':
            # Deliberately narrow read-only seam; keep the current parser and
            # plugin usage implementation, without its sign-in/migration path.
            for seam in (b'async function cliToken(fresh = false)', b'async function whoIs(tok)', b'function expiry(tok)'):
                if data.count(seam) != 1: raise RuntimeError('Pinned native source seam differs')
            data += b'\nexport { cliToken as pharosNativeToken, whoIs as pharosNativeIdentity, expiry as pharosExpiry };\n'
        (bundle/name).write_bytes(data)
    (bundle/'LICENSE').write_bytes(subprocess.check_output(['git','-C',str(source),'show',REVISION+':LICENSE']))
    agy = bundle/'agy-cli'; agy.mkdir()
    for name in ('usage.mjs','signin.mjs','platform.mjs','account.mjs','model-ids.mjs','LICENSE','NOTICE.md'):
        data = subprocess.check_output(['git','-C',str(source),'show',f'{REVISION}:packages/agy-cli/{name}'])
        (agy/name).write_bytes(data); hashes['agy-cli/'+name]=hashlib.sha256(data).hexdigest()
    for name in ('reader.mjs','reader.test.mjs','agy.mjs','agy.test.mjs'):
        origin=ROOT/'Tools/MagpieQuotaJS'/name
        shutil.copyfile(origin,bundle/name); hashes[name]=hashlib.sha256(origin.read_bytes()).hexdigest()
    subprocess.run(['node','--test',str(bundle/'reader.test.mjs'),str(bundle/'agy.test.mjs')],check=True)
    manifest={'upstreamRepository':'https://github.com/magpie-community/plugins','upstreamRevision':REVISION,'packages':{'@magpie-community/opencode-cursor-auth':'0.2.48','@magpie-community/opencode-agy-cli-auth':'0.1.96'},'license':'MIT','sha256':hashes,'runtime':'Node.js; no npm dependencies; native Cursor quota and direct AGY quota only'}
    (bundle/'provenance.json').write_text(json.dumps(manifest,indent=2)+'\n')
    output=args.output.resolve(); output.mkdir(parents=True,exist_ok=True)
    for origin in bundle.rglob('*'):
        if not origin.is_file(): continue
        destination=output/origin.relative_to(bundle);destination.parent.mkdir(parents=True,exist_ok=True)
        temporary=destination.with_name('.'+destination.name+'.new');shutil.copyfile(origin,temporary);os.replace(temporary,destination)
    print(json.dumps({'output':str(output),'upstreamRevision':REVISION}))

if __name__ == '__main__': main()
