#!/usr/bin/env python3
"""Staged synthetic backup/restore verifier; no operator migration is wired."""
import hashlib
import json
import os
from pathlib import Path
import selectors
import time
import re
import stat
import subprocess

class VerificationError(Exception):
    pass

# Explicit connection parameters come from a private JSON config. Passwords
# remain in an already-provisioned owner-only libpq pgpass file, not arguments.
def connection(config):
    if set(config) != {'host','port','database','user','pgpassfile','sslmode'}:
        raise VerificationError('invalid connection config')
    for key in ('host','database','user'):
        if not isinstance(config[key], str) or not config[key] or '\x00' in config[key]:
            raise VerificationError('invalid connection config')
    if type(config['port']) is not int or not 1 <= config['port'] <= 65535:
        raise VerificationError('invalid connection config')
    if config['sslmode'] not in ('verify-full','verify-ca','require'):
        raise VerificationError('invalid TLS mode')
    path=Path(config['pgpassfile'])
    info=path.lstat()
    if not path.is_absolute() or not stat.S_ISREG(info.st_mode) or info.st_uid!=os.getuid() or stat.S_IMODE(info.st_mode)!=0o600:
        raise VerificationError('invalid pgpass')
    return {'PATH':'/usr/bin:/bin:/opt/homebrew/bin', 'HOME':os.environ['HOME'], 'PGHOST':config['host'], 'PGPORT':str(config['port']), 'PGDATABASE':config['database'], 'PGUSER':config['user'], 'PGPASSFILE':str(path), 'PGSSLMODE':config['sslmode'], 'PGCONNECT_TIMEOUT':'10'}

def reap_direct_child(proc):
    # Keep the actual Popen handle until exit; never target a PID or group.
    try:
        if proc.poll() is None:
            try: proc.terminate()
            except (PermissionError, ProcessLookupError): pass
        try: proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            if proc.poll() is None:
                try: proc.kill()
                except (PermissionError, ProcessLookupError): pass
            try: proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                # If direct signaling is denied retain the handle and await
                # natural exit; this is not a bounded production guarantee.
                proc.wait()
    finally:
        if proc.stdout is not None: proc.stdout.close()

def run(executable,args,env,timeout=120,pass_fds=()):
    if not Path(executable).is_absolute(): raise VerificationError('tool unavailable')
    proc=None
    selector=selectors.DefaultSelector()
    try:
        proc=subprocess.Popen([executable,*args],env=env,stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,start_new_session=True,pass_fds=pass_fds)
        selector.register(proc.stdout,selectors.EVENT_READ)
        deadline=time.monotonic()+timeout
        output=bytearray()
        while selector.get_map():
            remaining=deadline-time.monotonic()
            if remaining<=0: raise VerificationError('tool failed')
            for key,_ in selector.select(remaining):
                chunk=os.read(key.fileobj.fileno(),65536)
                if not chunk:
                    selector.unregister(key.fileobj)
                    continue
                output.extend(chunk)
                if len(output)>4_000_000: raise VerificationError('tool failed')
        remaining=deadline-time.monotonic()
        if remaining<=0 or proc.wait(timeout=remaining)!=0: raise VerificationError('tool failed')
        return bytes(output)
    except (OSError,subprocess.TimeoutExpired):
        raise VerificationError('tool failed') from None
    finally:
        selector.close()
        if proc is not None:
            reap_direct_child(proc)

def query(env,sql):
    return run('psql',['-X','-q','-A','-t','-v','ON_ERROR_STOP=1','-c',sql],env,30)

# Process adapter only: the caller must hold the same verified source transaction,
# export its snapshot, verify the restore target and compare restored data through
# that transaction. This function cannot issue a verified migration capability.
def dump_snapshot(source_env, archive_path, snapshot, pg_dump, max_bytes=10_737_418_240):
    if not isinstance(snapshot,str) or not re.fullmatch(r"[0-9A-Fa-f-]{1,128}",snapshot): raise VerificationError('invalid snapshot')
    if type(max_bytes) is not int or not 0 < max_bytes <= 10_737_418_240: raise VerificationError('invalid limit')
    archive=Path(archive_path)
    parent=archive.parent.lstat()
    if not archive.is_absolute() or not stat.S_ISDIR(parent.st_mode) or parent.st_uid!=os.getuid() or stat.S_IMODE(parent.st_mode)!=0o700: raise VerificationError('backup directory invalid')
    executable=pg_dump
    fd=os.open(archive,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o600)
    proc=None
    selector=selectors.DefaultSelector()
    try:
        proc=subprocess.Popen([executable,'--format=custom','--schema=pharos_identity','--snapshot',snapshot],env=source_env,stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,start_new_session=True)
        selector.register(proc.stdout,selectors.EVENT_READ)
        deadline=time.monotonic()+300
        total=0
        digest=hashlib.sha256()
        while selector.get_map():
            remaining=deadline-time.monotonic()
            if remaining<=0: raise VerificationError('dump failed')
            for key,_ in selector.select(remaining):
                chunk=os.read(key.fileobj.fileno(),65536)
                if not chunk:
                    selector.unregister(key.fileobj)
                    continue
                total+=len(chunk)
                if total>max_bytes: raise VerificationError('dump failed')
                digest.update(chunk)
                view=memoryview(chunk)
                while view:
                    n=os.write(fd,view)
                    if n<=0: raise VerificationError('dump failed')
                    view=view[n:]
        remaining=deadline-time.monotonic()
        if remaining<=0 or proc.wait(timeout=remaining)!=0 or total==0: raise VerificationError('dump failed')
        os.fsync(fd)
        info=os.fstat(fd)
        return (info.st_dev,info.st_ino,info.st_size,digest.hexdigest())
    except (OSError,subprocess.TimeoutExpired): raise VerificationError('dump failed') from None
    finally:
        selector.close()
        if proc is not None:
            try: reap_direct_child(proc)
            finally: os.close(fd)
        else: os.close(fd)

# Target ownership, isolation and emptiness must already be checked using the
# held transaction / trusted local lifecycle. This helper verifies archive inode
# and streamed digest before and after pg_restore; it returns no proof on its own.
def restore_archive(restore_env,archive_path,expected,pg_restore):
    fd=os.open(Path(archive_path),os.O_RDONLY|os.O_NOFOLLOW)
    try:
        def check():
            info=os.fstat(fd)
            if not stat.S_ISREG(info.st_mode) or info.st_uid!=os.getuid() or stat.S_IMODE(info.st_mode)!=0o600 or info.st_size>10_737_418_240: raise VerificationError('archive invalid')
            os.lseek(fd,0,os.SEEK_SET)
            digest=hashlib.sha256()
            while True:
                chunk=os.read(fd,65536)
                if not chunk: break
                digest.update(chunk)
            if (info.st_dev,info.st_ino,info.st_size,digest.hexdigest())!=expected: raise VerificationError('archive changed')
        check()
        os.lseek(fd,0,os.SEEK_SET)
        run(pg_restore,['--exit-on-error','--dbname',restore_env['PGDATABASE'],f'/dev/fd/{fd}'],restore_env,300,pass_fds=(fd,))
        check()
    finally: os.close(fd)


def checked_tools(raw):
    if not isinstance(raw,str) or not Path(raw).is_absolute(): raise VerificationError('invalid postgres binary directory')
    try:
        directory=Path(raw).resolve(strict=True)
        if not directory.is_dir(): raise VerificationError('invalid postgres binary directory')
        tools={}
        for name in ('psql','pg_dump','pg_restore'):
            path=(directory/name).resolve(strict=True)
            if path.parent!=directory or not path.is_file() or not os.access(path,os.X_OK): raise VerificationError('invalid postgres tool')
            tools[name]=str(path)
        return tools
    except (OSError,RuntimeError): raise VerificationError('invalid postgres binary directory') from None

def validate_tool_versions(tools,env):
    for name in ('psql','pg_dump','pg_restore'):
        value=run(tools[name],['--version'],env,10)
        try: text=value.decode('ascii')
        except UnicodeError: raise VerificationError('invalid postgres version') from None
        if not re.fullmatch(re.escape(name)+r' \(PostgreSQL\) 18(?:\.[0-9]+)?(?: [^\r\n]*)?\r?\n?',text):
            raise VerificationError('invalid postgres version')

def process_request(request, input_stream, output_stream):
    if not isinstance(request,dict) or set(request)!={'source','restore','archive','snapshot','targetChallenge','postgresBinDir'}:
        raise VerificationError('invalid request')
    challenge=request['targetChallenge']
    if type(challenge) is not int or not -(2**63) <= challenge < 2**63:
        raise VerificationError('invalid challenge')
    source=connection(request['source'])
    restore=connection(request['restore'])
    tools=checked_tools(request['postgresBinDir'])
    validate_tool_versions(tools,restore)
    executable=tools['psql']
    holder=None
    selector=selectors.DefaultSelector()
    try:
        holder=subprocess.Popen([executable,'-X','-q','-A','-t','-v','ON_ERROR_STOP=1'],env=restore,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,start_new_session=True)
        holder.stdin.write(('SELECT pg_catalog.pg_advisory_lock('+str(challenge)+"); SELECT 'PHAROS_TARGET_LOCK_HELD';\n").encode())
        holder.stdin.flush()
        selector.register(holder.stdout,selectors.EVENT_READ)
        deadline=time.monotonic()+10
        seen=bytearray()
        while b'PHAROS_TARGET_LOCK_HELD\n' not in seen:
            remaining=deadline-time.monotonic()
            if remaining<=0: raise VerificationError('lock holder unavailable')
            for key,_ in selector.select(remaining):
                chunk=os.read(key.fileobj.fileno(),1024)
                if not chunk: raise VerificationError('lock holder unavailable')
                seen.extend(chunk)
                if len(seen)>4096: raise VerificationError('lock holder unavailable')
        output_stream.write(b'{"status":"targetLockHeld","postgresMajor":18}\n');output_stream.flush()
        # Parent confirms the lock conflict before authorizing either process.
        selector.unregister(holder.stdout)
        selector.register(input_stream,selectors.EVENT_READ)
        if not selector.select(10): raise VerificationError('authorization unavailable')
        if input_stream.readline(16)!=b'go\n': raise VerificationError('authorization unavailable')
        selector.unregister(input_stream)
        if holder.poll() is not None: raise VerificationError('lock holder unavailable')
        info=dump_snapshot(source,request['archive'],request['snapshot'],tools['pg_dump'])
        if holder.poll() is not None: raise VerificationError('lock holder unavailable')
        restore_archive(restore,request['archive'],info,tools['pg_restore'])
        if holder.poll() is not None: raise VerificationError('lock holder unavailable')
        # A controlled child response is not a verified backup capability.
        return {'status':'restored','archiveSize':info[2],'archiveSha256':info[3]}
    finally:
        selector.close()
        if holder is not None:
            if holder.stdin is not None:
                try: holder.stdin.write(b'\\q\n');holder.stdin.close()
                except (OSError,BrokenPipeError): pass
            try: holder.wait(timeout=5)
            except subprocess.TimeoutExpired: reap_direct_child(holder)
            finally:
                if holder.stdout is not None: holder.stdout.close()

def main():
    import sys
    try:
        data=sys.stdin.buffer.readline(65537)
        if len(data)>65536 or not data.endswith(b'\n'): raise VerificationError('request too large')
        result=process_request(json.loads(data),sys.stdin.buffer,sys.stdout.buffer)
        sys.stdout.write(json.dumps(result,separators=(',',':'))+'\n');sys.stdout.flush()
        return 0
    except Exception:
        sys.stdout.write('{"status":"unavailable"}\n');sys.stdout.flush()
        return 1

if __name__=='__main__':
    raise SystemExit(main())
