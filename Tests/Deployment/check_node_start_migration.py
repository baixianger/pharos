import os,sqlite3,subprocess,tempfile,pathlib,glob
repo=pathlib.Path(__file__).resolve().parents[2]
real=os.environ['PHAROS_TEST_BINARY']
with tempfile.TemporaryDirectory() as d:
 p=pathlib.Path(d); root=p/'home'; runtime=root/'runtime'; runtime.mkdir(parents=True,mode=0o700); (root/'config/pharos/node').mkdir(parents=True); (root/'config/pharos/node/device.json').write_text('{}'); (root/'owner-token').write_text('x'*32); (root/'owner-token').chmod(0o600)
 db=runtime/'lifecycle.sqlite3'; c=sqlite3.connect(db); c.executescript((repo/'rust/crates/pharos-store-schema/src/node_lifecycle_v4.sql').read_text()); c.execute('pragma application_id=1346915377'); c.execute('pragma user_version=4'); c.execute("insert into claude_unsubmitted_sessions values ('fixture')"); c.commit(); c.close(); db.chmod(0o600)
 bindir=p/'bin'; bindir.mkdir(); (bindir/'uname').write_text('#!/bin/sh\necho Linux\n'); (bindir/'systemctl').write_text('#!/bin/sh\nexit 0\n'); wrapper=bindir/'pharos'; wrapper.write_text('#!/bin/sh\nif [ "$1" = node-store ]; then exec "'+real+'" "$@"; fi\necho invoked >> "'+str(p/'started')+'"\nexit 1\n'); [x.chmod(0o700) for x in bindir.iterdir()]
 env=dict(os.environ,PATH=str(bindir)+':'+os.environ['PATH'],PHAROS_NODE_HOME=str(root),PHAROS_BINARY=str(wrapper)); cmd=['bash',str(repo/'Scripts/pharos-node'),'run']
 def run(): return subprocess.run(cmd,env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=20)
 a=run(); backups=list(runtime.glob('lifecycle-v4-backup-*.sqlite3')); assert len(backups)==1,(a.stdout,a.stderr,backups)
 def data(f):
  c=sqlite3.connect(f); r=(c.execute('pragma user_version').fetchone()[0],c.execute('select count(*) from claude_unsubmitted_sessions').fetchone()[0]); c.close(); return r
 assert data(db)==(5,1) and data(backups[0])==(4,1); assert (p/'started').exists(); (p/'started').unlink()
 b=run(); assert len(list(runtime.glob('lifecycle-v4-backup-*.sqlite3')))==1 and (p/'started').exists(); (p/'started').unlink()
 c=sqlite3.connect(db); c.execute('pragma user_version=99'); c.close(); c=run(); assert c.returncode and not (p/'started').exists() and data(db)==(99,1)
 print('PASS: isolated v4 data, retained v4 backup, v5, repeat start, invalid schema blocks daemon')
