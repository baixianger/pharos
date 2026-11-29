#!/usr/bin/env python3
"""Compare source route declarations with a generated Server OpenAPI snapshot.

Static inventory only: routing conditions and auth/framework catch-alls need manual review.
"""
import json, re, sys
from pathlib import Path
root = Path(__file__).resolve().parents[2]
doc = json.loads(Path(sys.argv[1]).read_text())
files = {
 'always': ['pharos-server-http/src/server_identity.rs','pharos-server-host/src/tenant_provision.rs','pharos-server-http/src/tenant_projects.rs','pharos-server-http/src/agents.rs','pharos-server-http/src/collaboration.rs','pharos-server-http/src/channel_stream.rs','pharos-server-http/src/files_memory.rs','pharos-server-http/src/webhooks_manage.rs','pharos-server-http/src/human_requests.rs','pharos-server-http/src/nodes.rs','pharos-server-http/src/node_stream.rs'],
 'guest flag': ['pharos-server-http/src/guest_channel.rs','pharos-server-http/src/guest_human.rs','pharos-server-http/src/guest_pending.rs'],
 'worker configured': ['pharos-server-http/src/superagent_surface.rs','pharos-server-http/src/feedback.rs'],
 'invitations configured': ['pharos-server-host/src/invitations.rs'],
 'native human flag': ['pharos-server-http/src/native_human.rs'],
 'directory mounted': ['pharos-server-http/src/directory.rs'],
}
def key(path): return re.sub(r'\{[^}]+\}', '{}', path)
oas = {(method.upper(),key(path)): (path, op.get('operationId'),op.get('x-pharos-schema-status')) for path, item in doc['paths'].items() for method,op in item.items() if method in ('get','post','put','patch','delete')}
seen=set()
for condition, names in files.items():
 for name in names:
  p=root/'rust/crates'/name
  text=p.read_text()
  for match in re.finditer(r'\.route\(\s*"([^"]+)"\s*,', text):
   path = match.group(1)
   i, depth = match.end(), 1
   while i < len(text) and depth:
    if text[i] == '(': depth += 1
    elif text[i] == ')': depth -= 1
    i += 1
   expr = text[match.end():i - 1]
   for method in dict.fromkeys(re.findall(r'\b(get|post|put|delete|patch)\s*(?:\(|::<)',expr)):
    k=(method.upper(),key(path)); seen.add(k); o=oas.get(k)
    print(json.dumps({'source':name,'line':text.count('\n',0,match.start())+1,'condition':condition,'method':method.upper(),'path':path,'openapi':o},ensure_ascii=False))
for k,v in sorted(oas.items()):
 if k not in seen: print(json.dumps({'source':None,'method':k[0],'path':v[0],'openapi':v,'note':'not found in selected route declarations; inspect manually'}))
