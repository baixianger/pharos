#!/usr/bin/env python3
"""Positive and negative cases for generated Channel main stream OpenAPI."""
import json
import sys
from jsonschema import Draft202012Validator
from referencing import Registry, Resource

with open(sys.argv[1], encoding="utf-8") as stream:
    doc = json.load(stream)
registry = Registry().with_resource("urn:pharos:server", Resource.from_contents({"$schema": "https://json-schema.org/draft/2020-12/schema", **doc}))

def check(name, value, valid):
    schema = {"$ref": f"urn:pharos:server#/components/schemas/{name}"}
    problems = list(Draft202012Validator(schema, registry=registry).iter_errors(value))
    assert (not problems) == valid, (name, value, [p.message for p in problems])

check("ServerChannelMainSend", {"body": "hello"}, True)
check("ServerChannelMainSend", {"body": "hello", "replyToMessageId": "x"}, True)
check("ServerChannelMainSend", {"body": "hello", "unknown": 1}, False)
check("ServerChannelMainSend", {"body": "hello", "replyToMessageId": 1}, False)
check("ServerChannelMainSend", {"body": 3}, False)
author = {"kind": "user", "actorId": "a", "ownerPrincipalId": "p", "sessionRef": None, "origin": "local", "homeTenantId": None}
message = {"id": "m", "channelId": "c", "author": author, "body": "hello", "replyToMessageId": None, "createdAtMs": 1700000000000}
check("ServerChannelMainMessage", {k: v for k, v in message.items() if k != "createdAtMs"}, False)
check("ServerChannelMainMessage", {**message, "createdAtMs": "invalid"}, False)
check("ServerChannelMainMessage", message, True)
check("ServerChannelMainMessage", {**message, "replyToMessageId": "source"}, True)
guest = {"kind": "agent", "actorId": "guest-agent", "ownerPrincipalId": "guest-owner", "sessionRef": None, "homeTenantId": "guest-tenant", "origin": "guest"}
check("ServerChannelMainMessage", {**message, "author": guest}, True)
check("ServerChannelMainMessage", {**message, "author": {**guest, "homeTenantId": 5}}, False)
check("ServerChannelMainMessage", {**message, "author": {**guest, "origin": "unknown"}}, False)
check("ServerChannelMainMessage", {**message, "author": {**guest, "homeTenantId": None}}, False)
check("ServerChannelMainMessage", {**message, "author": {**author, "homeTenantId": "other"}}, False)
check("ServerChannelMainMessage", {**message, "author": {**guest, "sessionRef": "local-session"}}, False)
check("ServerChannelMainMessage", {**message, "author": {k: v for k, v in author.items() if k != "origin"}}, False)
thread_message = {"id": "m", "threadId": "t", "author": author, "body": "hello", "replyToMessageId": None, "createdAtMs": 1700000000000}
check("HostedMessage", {k: v for k, v in thread_message.items() if k != "createdAtMs"}, False)
check("HostedMessage", {**thread_message, "createdAtMs": "invalid"}, False)
check("HostedMessage", thread_message, True)
check("HostedMessage", {**thread_message, "author": guest}, True)
check("HostedMessage", {**thread_message, "author": {**guest, "homeTenantId": None}}, False)
check("HostedMessage", {**thread_message, "author": {**author, "homeTenantId": "other"}}, False)
check("ServerChannelMainMessage", {**message, "replyToMessageId": 4}, False)
check("ServerChannelMainPage", {"messages": [message], "previousCursor": None}, True)
check("ServerChannelMainPage", {"messages": [], "nextCursor": "m"}, True)
check("ServerChannelMainPage", {"messages": []}, False)
check("ServerChannelMainPage", {"messages": [], "nextCursor": None, "previousCursor": None}, False)
path = "/api/v1/tenants/{tenantId}/channels/{channelId}/messages"
key = next(p["schema"] for p in doc["paths"][path]["post"]["parameters"] if p["name"] == "Idempotency-Key")
for value, valid in [("request-1_abc.~", True), ("a/b", False), (".", False), ("..", False), ("x" * 129, False)]:
    assert Draft202012Validator(key).is_valid(value) == valid, value
print("Server Channel main schema examples passed")
