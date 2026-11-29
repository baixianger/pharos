#!/usr/bin/env python3
"""Seed a private same-origin UI fixture via authenticated HTTP only."""
import argparse
import http.cookiejar
import json
import os
from pathlib import Path
import urllib.error
import urllib.parse
import urllib.request


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', required=True, type=Path)
    args = parser.parse_args()
    root = args.root.resolve(strict=True)
    output = root / 'seed.json'
    if output.exists() or output.is_symlink(): raise RuntimeError('seed output already exists')
    fixture = json.loads((root/'fixture.json').read_text())
    bootstrap = json.loads((root/'bootstrap.json').read_text())
    origin = fixture['origin']
    password = (root/'password').read_text().rstrip('\n')
    jar = http.cookiejar.CookieJar()
    client = urllib.request.build_opener(urllib.request.ProxyHandler({}), urllib.request.HTTPCookieProcessor(jar))
    result = {'origin':origin,'tenantId':bootstrap['tenant_id'],'operations':{}}
    fd = os.open(output, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    os.close(fd)
    def save(): output.write_text(json.dumps(result, indent=2, sort_keys=True)+'\n')
    def call(label, path, body=None, key=None):
        headers = {'Origin':origin}
        if body is not None: headers['Content-Type'] = 'application/json'
        if key: headers['Idempotency-Key'] = key
        req = urllib.request.Request(origin+path, data=None if body is None else json.dumps(body).encode(), headers=headers, method='GET' if body is None else 'POST')
        try:
            with client.open(req, timeout=10) as response:
                status = response.status
                raw = response.read()
        except urllib.error.HTTPError as exc:
            status = exc.code
            raw = exc.read()
        try: parsed = json.loads(raw)
        except (ValueError, UnicodeDecodeError): parsed = {}
        result['operations'][label] = {'status':status}
        save()
        if status < 200 or status >= 300:
            print(label, status)
            return None
        print(label, status)
        return parsed
    login = call('login', '/auth/sign-in/email', {'email':'fixture@example.test','password':password})
    if login is None or not list(jar): raise RuntimeError('synthetic cookie login failed')
    prefix = '/api/v1/tenants/' + urllib.parse.quote(bootstrap['tenant_id'], safe='')
    project = call('project', prefix+'/projects', {'name':'Synthetic project','location':{'hostId':'synthetic-host','path':'/synthetic/project'}}, 'fixture-project-v1')
    if project is not None: result['projectId'] = project.get('projectId'); save()
    channel = call('channel', prefix+'/channels', {'name':'Synthetic channel'}, 'fixture-channel-v1')
    if channel is None or not isinstance(channel.get('id'), str): raise RuntimeError('channel creation failed')
    result['channelId']=channel['id']; save()
    channel_path=prefix+'/channels/'+urllib.parse.quote(channel['id'],safe='')
    main = call('channelMessage', channel_path+'/messages', {'body':'Synthetic main channel message.'}, 'fixture-main-message-v1')
    if main is not None: result['channelMessageId']=main.get('id'); save()
    thread = call('thread', channel_path+'/threads', {'title':'Synthetic discussion'}, 'fixture-thread-v1')
    if thread is None or not isinstance(thread.get('id'), str): raise RuntimeError('thread creation failed')
    result['threadId']=thread['id']; save()
    thread_path=prefix+'/threads/'+urllib.parse.quote(thread['id'],safe='')+'/messages'
    message_ids=[]
    for number, text in enumerate(('Synthetic history message one.','Synthetic history message two.'),1):
        message=call('threadMessage'+str(number),thread_path,{'body':text},'fixture-thread-message-'+str(number))
        if message is not None and isinstance(message.get('id'),str): message_ids.append(message['id'])
    result['threadMessageIds']=message_ids;save()
    history=call('threadHistory',thread_path)
    result['threadHistoryCount']=len(history.get('messages',[])) if history else None;save()
    if len(message_ids)!=2 or result['threadHistoryCount']!=2:
        raise RuntimeError('two persisted thread messages were not verified')
    if project is None or not result.get('projectId') or main is None or not result.get('channelMessageId'):
        raise RuntimeError('project or channel main message unavailable; inspect operation statuses')
    print('PASS: project, Channel, main message and two Thread messages verified')

if __name__ == '__main__': main()
