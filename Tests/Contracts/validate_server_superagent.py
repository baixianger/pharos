#!/usr/bin/env python3
"""Check positive and negative examples against generated Server SuperAgent schemas."""
import json
import sys
from jsonschema import Draft202012Validator
from referencing import Registry, Resource

with open(sys.argv[1], encoding="utf-8") as stream:
    doc = json.load(stream)
registry = Registry().with_resource("urn:pharos:server", Resource.from_contents({"$schema": "https://json-schema.org/draft/2020-12/schema", **doc}))

def check(name, value, valid):
    schema = {"$ref": f"urn:pharos:server#/components/schemas/{name}"}
    issues = list(Draft202012Validator(schema, registry=registry).iter_errors(value))
    assert (not issues) == valid, (name, value, [issue.message for issue in issues])

check("ServerSuperAgentSend", {"body": "Hello"}, True)
check("ServerSuperAgentSend", {"body": "Hello", "consent": None}, True)
check("ServerSuperAgentSend", {"body": "Hello", "consent": {"actions": ["create_task"], "threadIds": ["t"]}}, True)
check("ServerSuperAgentSend", {"body": "Hello", "extra": True}, False)
check("ServerSuperAgentSend", {"body": "Hello", "consent": {"actions": ["delete"], "threadIds": []}}, False)
check("ServerSuperAgentConsent", {"actions": ["create_task", "create_task"], "threadIds": ["t"]}, False)
check("ServerSuperAgentConsent", {"actions": [], "threadIds": ["t", "t"]}, False)
check("ServerSuperAgentConsent", {"actions": [], "threadIds": ["t"]}, False)
check("ServerSuperAgentConsent", {"actions": ["create_task"], "threadIds": []}, False)
check("ServerSuperAgentConsent", {"actions": ["create_thread", "create_task"], "threadIds": []}, True)
check("ServerSuperAgentAccepted", {"messageId": "m", "runId": "r", "status": "accepted"}, True)
check("ServerSuperAgentAccepted", {"messageId": "m", "runId": "r", "status": "completed"}, False)
check("ServerSuperAgentRun", {"runId": "r", "status": "uncertain", "blockedReason": None, "effects": []}, True)
check("ServerSuperAgentRun", {"runId": "r", "status": "uncertain", "blockedReason": None}, False)
check("ServerSuperAgentRun", {"runId": "r", "status": "unknown", "blockedReason": None, "effects": []}, False)
effect = {"operationId": "tool-op", "tool": "dispatch_task", "state": "complete", "outcome": "succeeded", "references": {"operationId": "node-op", "revision": 1}}
check("ServerSuperAgentRun", {"runId": "r", "status": "completed", "blockedReason": None, "effects": [effect]}, True)
check("ServerSuperAgentEffect", {**effect, "references": {"token": "not-exposed"}}, False)
check("ServerSuperAgentEffect", {**effect, "references": {"revision": -1}}, False)
check("ServerSuperAgentEffect", {**effect, "outcome": "node_completed"}, False)
check("ServerSuperAgentEffect", {**effect, "state": "invented"}, False)
check("ServerSuperAgentEffect", {**effect, "references": {"threadId": "x" * 513}}, False)
check("ServerSuperAgentMessage", {"id": "1", "runId": "r", "role": "assistant", "body": "Hello"}, True)
check("ServerSuperAgentMessage", {"id": "1", "runId": "r", "role": "tool", "body": "Hello"}, False)
path = "/api/v1/tenants/{tenantId}/channels/{channelId}/superagent/messages"
response = doc["paths"][path]["get"]["responses"]["200"]["content"]["application/json"]["schema"]
validator = Draft202012Validator({**response, "components": doc["components"]}, registry=registry)
for page, valid in [({"messages": [], "nextCursor": None}, True), ({"messages": [], "previousCursor": "9"}, True), ({"messages": []}, False), ({"messages": [], "nextCursor": None, "previousCursor": None}, False)]:
    assert validator.is_valid(page) == valid, page
post = doc["paths"][path]["post"]
key = next(p["schema"] for p in post["parameters"] if p["name"] == "Idempotency-Key")
for value, valid in [("request-1_abc.~", True), (".a", True), ("a.", True), ("...", True), ("contains/slash", False), ("contains space", False), (".", False), ("..", False), ("x" * 129, False)]:
    assert Draft202012Validator(key).is_valid(value) == valid, value
print("Server SuperAgent schema examples passed")
