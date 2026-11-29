#!/usr/bin/env python3
"""RETIRED: SwiftPM + WebKit macOS .app release acceptance.

The Node-local web UI + SwiftUI/WKWebView mac shell and root Package.swift were
removed. Do not restore them. Current human clients are apps/web and apps/ios;
desktop packaging is designed under docs/desktop/ (Tauri). This script remains
only until the owner deletes it in a later cleanup pass.
"""
import argparse,hashlib,json,os,plistlib,shutil,signal,stat,subprocess,sys,time
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
INPUTS=('Sources','rust','Scripts','Tests/CLI','Tests/PharosClientKitTests','Tests/PharosTests','assets','skills','Icon.icon','Package.swift','Package.resolved','version.env','.cargo','.swiftpm','rust-toolchain','rust-toolchain.toml','Dockerfile.mesh-linux')
EXCLUDED={'target','.build','node_modules','.git','internal','dist','__pycache__'}
def digest(path):
 h=hashlib.sha256()
 with path.open('rb') as f:
  for chunk in iter(lambda:f.read(1024*1024),b''):h.update(chunk)
 return h.hexdigest()
def inventory(root):
 raw=subprocess.check_output(['git','ls-files','-z','--cached','--others','--exclude-standard','--',*INPUTS],cwd=root)
 result={}
 for item in raw.split(b'\0'):
  if not item:continue
  name=os.fsdecode(item);rel=Path(name)
  if rel.is_absolute() or '..' in rel.parts:raise ValueError('unsafe source path')
  if any(x in EXCLUDED for x in rel.parts):continue
  p=root/rel
  if p.is_symlink():raise ValueError('source symlink')
  if not p.exists():
   result[name]={'absent':True};continue
  if not p.is_file():raise ValueError('unexpected source entry')
  result[name]={'sha256':digest(p),'mode':stat.S_IMODE(p.stat().st_mode)}
 # Package/Swift/Cargo can consume ignored files in source directories. Refuse
 # them rather than silently produce a different snapshot or read private data.
 for name in INPUTS:
  base=root/name
  if base.is_dir() and not base.is_symlink():
   for parent,dirs,files in os.walk(base,followlinks=False):
    dirs[:]=[item for item in dirs if item not in EXCLUDED]
    for item in dirs:
     if (Path(parent)/item).is_symlink():raise ValueError('source directory symlink')
    for item in files:
     p=Path(parent)/item;relative=str(p.relative_to(root))
     if relative not in result:
      # Some source scripts are intentionally ignored; they are still inputs.
      if not (relative.startswith('Scripts/') and p.suffix in ('.sh','.mjs') and not any(word in p.name.lower() for word in ('secret','credential','token','private'))):raise ValueError('unlisted source input')
      if p.is_symlink() or not p.is_file():raise ValueError('unexpected source entry')
      result[relative]={'sha256':digest(p),'mode':stat.S_IMODE(p.stat().st_mode)}
  elif base.is_symlink():raise ValueError('source path symlink')
  elif base.is_file() and name not in result:
   if name!='Package.resolved':raise ValueError('unlisted source input')
   result[name]={'sha256':digest(base),'mode':stat.S_IMODE(base.stat().st_mode)}
 for required in ('Package.swift','Package.resolved','Scripts/package_app.sh','Scripts/make_icns.sh','rust/Cargo.toml','rust/Cargo.lock','Tests/CLI/run_installer_acceptance.sh','Tests/CLI/run_identity_acceptance.sh'):
  if required not in result or result[required].get('absent'):raise ValueError('required source missing')
 if not any(n.startswith('Sources/Pharos/Resources/WebCanvas/') for n in result):raise ValueError('web resources missing')
 return dict(sorted(result.items()))
def tree(root):
 entries={}
 for base,dirs,files in os.walk(root,followlinks=False):
  for name in dirs+files:
   p=Path(base)/name;relative=str(p.relative_to(root));st=p.lstat()
   if stat.S_ISLNK(st.st_mode):entries[relative]={'link':os.readlink(p)}
   elif stat.S_ISREG(st.st_mode):entries[relative]={'sha256':digest(p),'mode':stat.S_IMODE(st.st_mode)}
   elif not stat.S_ISDIR(st.st_mode):raise ValueError('unexpected bundle entry')
 return dict(sorted(entries.items()))
def write_json(path,data):
 fd=os.open(path,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o600)
 with os.fdopen(fd,'w') as f:json.dump(data,f,sort_keys=True,indent=2);f.write('\n');f.flush();os.fsync(f.fileno())
def run(argv,cwd,env,log):
 # Dedicated session/group: signal only these build-owned processes. Retain
 # the original Popen until its terminal status AND its process group is gone.
 child=None;pending=[];sent=0;previous={};installed=[];observed=None;interrupted=False
 def defer(sig,_frame):pending.append(sig)
 with log.open('xb') as f:
  try:
   for sig in (signal.SIGINT,signal.SIGTERM):previous[sig]=signal.getsignal(sig);signal.signal(sig,defer);installed.append(sig)
   child=subprocess.Popen(argv,cwd=cwd,env=env,stdin=subprocess.DEVNULL,stdout=f,stderr=subprocess.STDOUT,start_new_session=True)
   while True:
    while sent<len(pending):
     interrupted=True
     try:os.killpg(child.pid,pending[sent])
     except ProcessLookupError:pass
     sent+=1
    if observed is None:
     try:observed=child.wait(timeout=.2)
     except subprocess.TimeoutExpired:pass
     except BaseException:interrupted=True
    if observed is not None:
     try:os.killpg(child.pid,0)
     except ProcessLookupError:break
     except OSError:interrupted=True
     time.sleep(.1)
   if pending:interrupted=True
   return observed if not interrupted else 130
  finally:
   if child is not None:
    if observed is None:
     try:os.killpg(child.pid,signal.SIGTERM)
     except OSError:pass
     while observed is None:
      try:observed=child.wait(timeout=60)
      except BaseException:pass
    # If the leader exits early, descendants may still hold output or work.
    while True:
     try:os.killpg(child.pid,0)
     except ProcessLookupError:break
     except OSError:pass
     try:time.sleep(.1)
     except BaseException:pass
   for sig in installed:signal.signal(sig,previous[sig])

def main():
 parser=argparse.ArgumentParser();parser.add_argument('--output',required=True);args=parser.parse_args()
 requested=Path(args.output)
 if not requested.is_absolute() or requested.exists() or requested.is_symlink():raise ValueError('fresh absolute macOS output required')
 output=requested.parent.resolve(strict=True)/requested.name
 if sys.platform!='darwin' or output.exists() or output.is_symlink():raise ValueError('fresh absolute macOS output required')
 target_raw=os.environ.get('CARGO_TARGET_DIR','')
 target=Path(target_raw)
 if not target.is_absolute() or target.is_symlink() or not target.is_dir():raise ValueError('existing canonical Cargo target required')
 target=target.resolve(strict=True)
 # Guard both filesystems before making a Swift snapshot or writing Cargo output.
 if shutil.disk_usage(output.parent).free < 64*1024**3 or shutil.disk_usage(target).free < 64*1024**3:raise ValueError('insufficient disk headroom')
 os.umask(0o077);output.mkdir(mode=0o700);snapshot=output/'source';snapshot.mkdir(mode=0o700);home=output/'home';home.mkdir(mode=0o700)
 source_commit=subprocess.check_output(['git','rev-parse','HEAD'],cwd=ROOT,text=True).strip()
 before=inventory(ROOT);write_json(output/'source-pre.json',before)
 for name,expected in before.items():
  src=ROOT/name;dst=snapshot/name
  if expected.get('absent') is True:
   if dst.exists() or dst.is_symlink():raise ValueError('snapshot unexpected input')
   continue
  dst.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(src,dst);os.chmod(dst,stat.S_IMODE(src.stat().st_mode))
  if digest(dst)!=expected['sha256'] or stat.S_IMODE(dst.stat().st_mode)!=expected['mode']:raise ValueError('snapshot mismatch')
 if inventory(ROOT)!=before:raise ValueError('source changed during snapshot')
 # Supply resolved Swift dependencies from the already populated checkout;
 # never fall back to network or silently use unpinned build products.
 deps=ROOT/'.build'; snapshot_deps=snapshot/'.build';snapshot_deps.mkdir(mode=0o700)
 dep_before={}
 for name in ('checkouts','repositories','workspace-state.json'):
  src=deps/name;dst=snapshot_deps/name
  if src.is_symlink() or not src.exists():raise ValueError('resolved Swift cache unavailable')
  if src.is_dir():
   dep_before[name]=tree(src);shutil.copytree(src,dst,symlinks=True)
   if tree(dst)!=dep_before[name]:raise ValueError('Swift cache copy mismatch')
  elif src.is_file():
   dep_before[name]=digest(src);shutil.copyfile(src,dst)
   if digest(dst)!=dep_before[name]:raise ValueError('Swift cache copy mismatch')
  else:raise ValueError('unexpected Swift cache')
 # No dependency symlink or Git worktree pointer may escape the copied cache.
 for base,dirs,files in os.walk(snapshot_deps,followlinks=False):
  for name in dirs+files:
   p=Path(base)/name
   if p.is_symlink() and not p.resolve().is_relative_to(snapshot_deps.resolve()):raise ValueError('Swift cache symlink escapes')
   if name=='.git' and p.is_file() and not p.is_symlink():
    text=p.read_text().strip()
    if text.startswith('gitdir:'):
     target=Path(text[len('gitdir:'):].strip())
     target=target if target.is_absolute() else p.parent/target
     if not target.resolve().is_relative_to(snapshot_deps.resolve()):raise ValueError('Swift worktree pointer escapes')
 write_json(output/'swift-dependencies-pre.json',dep_before)
 # The snapshot is the only checkout touched by the destructive package script.
 # CARGO_NET_OFFLINE prevents dependency fetch. Swift resolution is required to
 # be pre-cached; wrapper forces the resolved versions and refuses auto-resolution.
 wrapper=output/'bin';wrapper.mkdir(mode=0o700);swift=wrapper/'swift'
 swift.write_text('#!/bin/sh\nif [ "$1" = build ]; then shift; exec /usr/bin/xcrun swift build --disable-automatic-resolution "$@"; fi\nexec /usr/bin/xcrun swift "$@"\n');swift.chmod(0o700)
 path=str(wrapper)+':'+str(Path.home()/'.cargo/bin')+':/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin'
 env={'HOME':str(home),'PATH':path,'CARGO_HOME':os.environ.get('CARGO_HOME',str(Path.home()/'.cargo')),'RUSTUP_HOME':os.environ.get('RUSTUP_HOME',str(Path.home()/'.rustup')),'CARGO_NET_OFFLINE':'true','CARGO_TARGET_DIR':str(target),'CARGO_BUILD_JOBS':'1','CARGO_INCREMENTAL':'0','GIT_CEILING_DIRECTORIES':str(output),'SKIP_BUILD':'0','SIGNING_MODE':'adhoc','APP_NAME':'Pharos','BUNDLE_ID':'me.pai.pharos'}
 for name in ('DEVELOPER_DIR','RUST_ICU_MAJOR_VERSION_NUMBER','RUST_ICU_LINK_SEARCH_DIR','PKG_CONFIG_PATH','DYLD_LIBRARY_PATH'):
  if name in os.environ:env[name]=os.environ[name]
 cargo_home=Path(env['CARGO_HOME'])
 if any((cargo_home/name).exists() or (cargo_home/name).is_symlink() for name in ('config','config.toml')):raise ValueError('untracked Cargo home configuration')
 # package_app prepends HOME/.cargo/bin and Homebrew before PATH; ensure its
 # resolved swift still selects our no-network-resolution wrapper.
 probe=run(['/bin/bash','-c','test "$(command -v swift)" = "$1"','--',str(swift)],snapshot,dict(env,PATH=str(home/'.cargo/bin')+':/opt/homebrew/bin:/usr/local/bin:'+path),output/'toolchain-check.log')
 if probe:raise ValueError('swift wrapper shadowed')
 if shutil.disk_usage(output).free < 64*1024**3 or shutil.disk_usage(target).free < 64*1024**3:raise ValueError('insufficient disk headroom before build')
 code=run(['/bin/bash','Scripts/package_app.sh','release'],snapshot,env,output/'package.log');write_json(output/'package-result.json',{'exit':code,'skipBuild':False,'signing':'adhoc','cargoOffline':True,'cargoTarget':str(target),'cargoJobs':1,'incremental':False,'freeFloorGiB':64,'swiftResolvedOnly':True})
 if code:raise ValueError('package failed')
 app=snapshot/'Pharos.app';helper=app/'Contents/Helpers/pharos';binary=app/'Contents/MacOS/Pharos'
 if not helper.is_file() or helper.is_symlink() or not os.access(helper,os.X_OK) or not binary.is_file():raise ValueError('package outputs')
 with (app/'Contents/Info.plist').open('rb') as f:app_info=plistlib.load(f)
 if app_info.get('GitCommit')!='unknown':raise ValueError('snapshot commit label')
 before_tree=tree(app);write_json(output/'app-pre.json',before_tree);helper_hash=digest(helper)
 code=run(['/bin/bash','Tests/CLI/run_installer_acceptance.sh',str(helper),helper_hash,str(output/'installer'),str(app)],snapshot,env,output/'installer.log')
 if code:raise ValueError('installer failed')
 link=output/'installer/fixture-home/.local/bin/pharos'
 if not link.is_symlink() or os.readlink(link)!=str(helper) or digest(link)!=helper_hash:raise ValueError('installer link')
 env['PHAROS_TEST_DEVICE_NEGATIVES']='1'
 code=run(['/bin/bash','Tests/CLI/run_identity_acceptance.sh',str(link),str(output/'identity')],snapshot,env,output/'identity.log')
 if code:raise ValueError('identity fixture failed')
 if tree(app)!=before_tree or digest(helper)!=helper_hash or digest(link)!=helper_hash:raise ValueError('app changed')
 for name,expected in dep_before.items():
  src=deps/name
  if src.is_symlink() or (tree(src) if src.is_dir() else digest(src))!=expected:raise ValueError('Swift cache changed')
 write_json(output/'swift-dependencies-post.json',dep_before)
 if subprocess.check_output(['git','rev-parse','HEAD'],cwd=ROOT,text=True).strip()!=source_commit:raise ValueError('source commit changed')
 after=inventory(ROOT);write_json(output/'source-post.json',after)
 if before!=after:raise ValueError('source drift')
 # Verify snapshot copies still equal the original frozen source set.
 for name,value in before.items():
  p=snapshot/name
  if value.get('absent') is True:
   if p.exists() or p.is_symlink():raise ValueError('snapshot drift')
  elif p.is_symlink() or not p.is_file() or digest(p)!=value['sha256'] or stat.S_IMODE(p.stat().st_mode)!=value['mode']:raise ValueError('snapshot drift')
 write_json(output/'result.json',{'sourceCommit':source_commit,'bundleGitCommit':'unknown','packageExit':0,'installerExit':0,'identityExit':0,'sourceCount':len(before),'helperSha256':helper_hash,'appTreeSha256':digest(output/'app-pre.json'),'sameInstalledLink':True,'sourceEqual':True,'snapshotEqual':True,'distributionSigningAccepted':False})
 return 0
if __name__=='__main__':
 print(
  'ci_release_artifact.py is retired: SwiftPM/WebKit mac packaging was removed. '
  'See docs/desktop/ and docs/cleanup/legacy-removal-2026-11-29.md.',
  file=sys.stderr,
 )
 sys.exit(2)
