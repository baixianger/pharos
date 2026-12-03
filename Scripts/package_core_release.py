#!/usr/bin/env python3
"""Package verified headless binaries/sidecars; never install or run services."""
import argparse,gzip,hashlib,json,os,re,shutil,subprocess,tarfile
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
def main():
 p=argparse.ArgumentParser(description=__doc__)
 p.add_argument('--platform',choices=['darwin-arm64','linux-arm64','linux-amd64'],required=True)
 p.add_argument('--notarization-receipt',type=Path,help='Apple Accepted receipt from sign_core_release.py, bound to these exact binaries')
 p.add_argument('--version',required=True);p.add_argument('--binary',type=Path,required=True);p.add_argument('--reader-dir',type=Path,required=True);p.add_argument('--quota-dir',type=Path,required=True);p.add_argument('--output-dir',type=Path,required=True);p.add_argument('--source-commit',required=True)
 a=p.parse_args();assert all(c.isalnum() or c in '.+-_' for c in a.version),'unsafe version'
 assert len(a.source_commit)==40 and all(c in '0123456789abcdef' for c in a.source_commit)
 name='pharos-core-'+a.version+'-'+a.platform;stage=a.output_dir/name;stage.mkdir(parents=True,exist_ok=False);bin=stage/'bin';bin.mkdir();licenses=stage/'licenses';licenses.mkdir()
 for source,target in [(a.binary,bin/'pharos'),(a.reader_dir/'pharos-magpie-reader',bin/'pharos-magpie-reader')]:
  assert source.is_file() and os.access(source,os.X_OK);shutil.copyfile(source,target);target.chmod(0o755)
  raw=target.read_bytes()
  if a.platform=='darwin-arm64':
   assert raw[:4]==b'\xcf\xfa\xed\xfe' and int.from_bytes(raw[4:8],'little')==0x100000c,'wrong Mach-O target'
   load_commands=subprocess.check_output(['otool','-l',str(target)],text=True)
   minimum=re.search(r'\bminos (\d+)\.(\d+)',load_commands);assert minimum and tuple(map(int,minimum.groups()))<=(13,0),'binary requires newer than macOS 13'
  else:assert raw[:4]==b'\x7fELF' and raw[4:6]==b'\x02\x01' and int.from_bytes(raw[18:20],'little')==(183 if a.platform=='linux-arm64' else 62),'wrong ELF target'
 reader=json.loads((a.reader_dir/'pharos-magpie-reader.json').read_text());assert reader['binarySha256']==sha(bin/'pharos-magpie-reader');reader.pop('sourceSnapshot',None)
 signing='local ad-hoc; not notarized' if a.platform.startswith('darwin') else None
 if a.platform.startswith('darwin'):
  shutil.copyfile(ROOT/'Scripts/pharos-node',bin/'pharos-node');(bin/'pharos-node').chmod(0o755)
  shutil.copyfile(ROOT/'Scripts/install.sh',bin/'pharos-install');(bin/'pharos-install').chmod(0o755)
 if a.notarization_receipt:
  assert a.platform.startswith('darwin'),'notarization applies to macOS only'
  receipt=json.loads(a.notarization_receipt.read_text());assert receipt['status']=='Accepted'
  for executable in ('pharos','pharos-magpie-reader'):
   assert receipt['binaries'][executable]==sha(bin/executable),'notarization receipt does not match executable'
   subprocess.run(['codesign','--verify','--strict','-R','=anchor apple generic and certificate leaf[subject.OU] = "TN7ZDD72P2" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists',str(bin/executable)],check=True)
  signing='Developer ID Application; Apple notarization Accepted'
  (stage/'NOTARIZATION.json').write_text(json.dumps({'id':receipt['id'],'status':receipt['status'],'binaries':receipt['binaries']},indent=2)+'\n')
 (bin/'pharos-magpie-reader.json').write_text(json.dumps(reader,indent=2)+'\n');shutil.copyfile(a.reader_dir/'pharos-magpie-reader.LICENSE',licenses/'magpie.LICENSE')
 shutil.copytree(a.quota_dir,bin/'pharos-magpie-quota-js',symlinks=False)
 for source,target in [('LICENSE','LICENSE'),('THIRD_PARTY_NOTICES.md','THIRD_PARTY_NOTICES.md'),('docs/HEADLESS-RELEASE.md','README.md')]:shutil.copyfile(ROOT/source,stage/target)
 files={str(f.relative_to(stage)):sha(f) for f in sorted(stage.rglob('*')) if f.is_file()}
 assert not any(f.is_symlink() for f in stage.rglob('*'))
 metadata={'product':'Pharos CLI/API/Core','release':a.version,'platform':a.platform,'sourceCommit':a.source_commit,'packageBuilderSha256':sha(Path(__file__)),'files':files,'containsUserData':False,'containsCredentials':False,'installsOrStartsService':False,'macSigning':signing,'linuxRuntime':'glibc; built on Debian bookworm' if a.platform.startswith('linux') else None}
 (stage/'MANIFEST.json').write_text(json.dumps(metadata,indent=2)+'\n')
 files['MANIFEST.json']=sha(stage/'MANIFEST.json');(stage/'SHA256SUMS').write_text(''.join(h+'  '+n+'\n' for n,h in sorted(files.items())))
 epoch=int(subprocess.check_output(['git','show','-s','--format=%ct',a.source_commit],cwd=ROOT,text=True));archive=a.output_dir/(name+'.tar.gz');assert not archive.exists()
 with archive.open('xb') as raw:
  with gzip.GzipFile(filename='',mode='wb',fileobj=raw,mtime=0) as compressed:
   with tarfile.open(mode='w',fileobj=compressed,format=tarfile.PAX_FORMAT) as tar:
    for f in [stage,*sorted(stage.rglob('*'))]:
     info=tar.gettarinfo(str(f),arcname=str(f.relative_to(stage.parent)));info.uid=info.gid=0;info.uname=info.gname='';info.mtime=epoch;info.pax_headers={}
     if f.is_file():
      with f.open('rb') as content:tar.addfile(info,content)
     else:tar.addfile(info)
 (archive.with_name(archive.name+'.sha256')).write_text(sha(archive)+'  '+archive.name+'\n');print(json.dumps({'archive':str(archive),'sha256':sha(archive),'files':len(files),'platform':a.platform}))
if __name__=='__main__':main()
