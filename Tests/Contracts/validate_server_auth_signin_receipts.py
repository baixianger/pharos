#!/usr/bin/env python3
"""Validate only redacted Auth03 wire receipt metadata; never print receipt data."""
import json, os, pathlib, stat, sys
CASES={'omitted':(200,True),'remember_false':(200,True),'remember_true':(200,True),'trusted_callback':(200,True),'null_callback':(400,False),'null_remember':(400,False),'wrong_callback':(400,False),'wrong_remember':(400,False),'foreign_callback':(403,True),'foreign_origin':(403,True)}
KEYS={'case','method','path','status','requestSchemaValid','responseSchemaValid','jsonContentType'}
def private(path, mode, kind):
 st=path.lstat()
 if not kind(st.st_mode) or st.st_uid!=os.geteuid() or stat.S_IMODE(st.st_mode)!=mode:raise ValueError('unsafe permissions')
def check(root):
 if not root.is_absolute() or root.resolve(strict=True)!=root:raise ValueError('invalid root')
 private(root,0o700,stat.S_ISDIR);child=root/'auth-signin-optional';private(child,0o700,stat.S_ISDIR);receipt=child/'signin-receipts.json';private(receipt,0o600,stat.S_ISREG)
 if receipt.stat().st_size>65536:raise ValueError('receipt too large')
 rows=json.loads(receipt.read_bytes());
 if not isinstance(rows,list) or len(rows)!=len(CASES):raise ValueError('incorrect case count')
 seen=set()
 for row in rows:
  if not isinstance(row,dict) or set(row)!=KEYS:raise ValueError('unexpected receipt fields')
  name=row['case']
  if not isinstance(name,str) or name not in CASES or name in seen:raise ValueError('unexpected case')
  seen.add(name);status,request=CASES[name]
  if row['method']!='POST' or row['path']!='/auth/sign-in/email' or type(row['status']) is not int or row['status']!=status or row['requestSchemaValid'] is not request or row['responseSchemaValid'] is not True or row['jsonContentType'] is not True:raise ValueError('case invariant failed')
 if seen!=set(CASES):raise ValueError('case coverage incomplete')
if __name__=='__main__':
 try:
  if len(sys.argv)!=2:raise ValueError('expected private root')
  check(pathlib.Path(sys.argv[1]));print('redacted auth sign-in receipt accepted')
 except Exception:print('redacted auth sign-in receipt rejected',file=sys.stderr);sys.exit(1)
