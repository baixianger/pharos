#!/usr/bin/env python3
"""Read back seeded synthetic fixture data over the real cookie-authenticated API."""
import argparse
import http.cookiejar
import json
from pathlib import Path
import urllib.parse
import urllib.request

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', type=Path, required=True)
    root=parser.parse_args().root.resolve(strict=True)
    seed=json.loads((root/'seed.json').read_text())
    origin=seed['origin']
    client=urllib.request.build_opener(urllib.request.ProxyHandler({}),urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
    body=json.dumps({'email':'fixture@example.test','password':(root/'password').read_text().rstrip('\n')}).encode()
    login=urllib.request.Request(origin+'/auth/sign-in/email',data=body,headers={'Origin':origin,'Content-Type':'application/json'},method='POST')
    with client.open(login,timeout=5) as response:
        if response.status!=200: raise RuntimeError('cookie login failed')
    prefix='/api/v1/tenants/'+urllib.parse.quote(seed['tenantId'],safe='')
    def get(path):
        with client.open(origin+path,timeout=5) as response:
            return json.load(response)
    projects=get(prefix+'/projects')['projects']
    assert any(p['projectId']==seed['projectId'] for p in projects)
    main=get(prefix+'/channels/'+urllib.parse.quote(seed['channelId'],safe='')+'/messages?window=latest')['messages']
    assert any(m['id']==seed['channelMessageId'] for m in main)
    history=get(prefix+'/threads/'+urllib.parse.quote(seed['threadId'],safe='')+'/messages')['messages']
    assert {m['id'] for m in history}==set(seed['threadMessageIds'])
    print('PASS: authenticated project, Channel main message and both Thread history items read back')
if __name__=='__main__': main()
