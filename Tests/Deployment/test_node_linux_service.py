"""Exercise Linux helper wiring; stubs do not prove native daemon/service acceptance."""
import json
import os
from pathlib import Path
import pty
import platform
import subprocess
import sys
import tempfile
import unittest

HELPER = Path(__file__).resolve().parents[2] / 'Scripts/pharos-node'

class LinuxNodeServiceTests(unittest.TestCase):
    def run_helper(self, root, *args, unavailable=False):
        tools = root / 'tools'
        tools.mkdir(exist_ok=True)
        for name, text in {
            'uname': '#!/bin/sh\nprintf "Linux\\n"\n',
            'curl': '#!/bin/sh\ncat >/dev/null\nexit 0\n',
            'systemctl': """#!PYTHON
import json,os,sys,time
from pathlib import Path
args=sys.argv[1:]
with open(os.environ['PROBE_COMMANDS'],'a') as f: f.write(json.dumps(args)+'\\n')
if args==['--user','show-environment'] and os.environ.get('PROBE_NO_BUS'): sys.exit(1)
if args==['--user','cat','pharos-node.service']:
 sys.exit(0 if Path(os.environ['PROBE_UNIT']).exists() else 1)
if args==['--user','enable','--now','pharos-node.service']:
 Path(os.environ['PHAROS_NODE_HOME'],'connection.json').write_text(json.dumps({'pid':int(os.environ['PROBE_PARENT']),'expiresAt':int(time.time())+120}))
""",
            'pharos': """#!PYTHON
import json,os,signal,sys
from pathlib import Path
if sys.argv[1]=='serve':
 signal.signal(signal.SIGTERM,lambda *_:sys.exit(0))
 while True: signal.pause()
if '--enroll-only' in sys.argv:
 p=Path(os.environ['XDG_CONFIG_HOME'],'pharos/node/device.json');p.parent.mkdir(parents=True,exist_ok=True)
 p.write_text(json.dumps({'base':'https://example.invalid','origin':'https://example.invalid','tenant':'synthetic'}))
""",
        }.items():
            p=tools/name
            p.write_text(text.replace('#!PYTHON', '#!'+sys.executable))
            p.chmod(0o700)
        home=root/'home'
        node=home/'node with spaces %'
        unit=home/'.config/systemd/user/pharos-node.service'
        env=os.environ.copy()
        for key in ('PHAROS_SERVICE_MANAGER','XDG_CONFIG_HOME','XDG_STATE_HOME'):
            env.pop(key,None)
        env.update(HOME=str(home),PHAROS_NODE_HOME=str(node),PHAROS_BINARY=str(tools/'pharos'),
                   PATH=str(tools)+':'+env.get('PATH',''),PROBE_COMMANDS=str(root/'commands'),
                   PROBE_UNIT=str(unit),PROBE_PARENT=str(os.getpid()))
        if unavailable:env['PROBE_NO_BUS']='1'
        (root/'commands').touch()
        master,terminal=pty.openpty()
        try:
            result=subprocess.run(['bash',str(HELPER),*args],env=env,stdin=terminal,
                                  capture_output=True,text=True,timeout=15)
        finally:
            os.close(terminal);os.close(master)
        commands=[json.loads(line) for line in (root/'commands').read_text().splitlines()]
        return result,node,unit,commands

    def test_setup_writes_user_unit_and_uninstall_preserves_data(self):
        with tempfile.TemporaryDirectory() as scratch:
            root=Path(scratch)
            result,node,unit,commands=self.run_helper(root,'setup')
            self.assertEqual(result.returncode,0,result.stderr)
            text=unit.read_text()
            self.assertIn('PHAROS_NODE_HOME='+str(node).replace('%','%%'),text)
            if platform.system() == 'Linux':
                runtime=root/'analysis-runtime'
                runtime.mkdir(mode=0o700)
                verify_env=os.environ.copy()
                verify_env['XDG_RUNTIME_DIR']=str(runtime)
                verified=subprocess.run(['systemd-analyze','--user','verify',str(unit)],env=verify_env,capture_output=True,text=True)
                self.assertEqual(verified.returncode,0,verified.stderr)
            self.assertIn('Restart=on-failure',text)
            self.assertIn('WantedBy=default.target',text)
            self.assertIn(['--user','enable','--now','pharos-node.service'],commands)
            self.assertNotIn('enable-linger',str(commands))
            self.assertTrue((node/'config/pharos/node/device.json').is_file())
            result,_,_,commands=self.run_helper(root,'uninstall')
            self.assertEqual(result.returncode,0,result.stderr)
            self.assertFalse(unit.exists())
            self.assertTrue((node/'config/pharos/node/device.json').is_file())
            self.assertTrue((node/'owner-token').is_file())
            self.assertIn(['--user','disable','pharos-node.service'],commands)

    def test_setup_fails_before_creating_identity_without_user_manager(self):
        with tempfile.TemporaryDirectory() as scratch:
            result,node,unit,_=self.run_helper(Path(scratch),'setup',unavailable=True)
            self.assertNotEqual(result.returncode,0)
            self.assertIn('user manager unavailable',result.stderr)
            self.assertFalse(node.exists())
            self.assertFalse(unit.exists())

    def test_stop_refuses_foreign_service(self):
        with tempfile.TemporaryDirectory() as scratch:
            root=Path(scratch)
            unit=root/'home/.config/systemd/user/pharos-node.service'
            unit.parent.mkdir(parents=True)
            unit.write_text('[Service]\nExecStart=/unrelated\n')
            result,_,_,commands=self.run_helper(root,'stop')
            self.assertNotEqual(result.returncode,0)
            self.assertIn('another Node home',result.stderr)
            self.assertNotIn(['--user','stop','pharos-node.service'],commands)
            self.assertIn('/unrelated',unit.read_text())

if __name__=='__main__':unittest.main()
