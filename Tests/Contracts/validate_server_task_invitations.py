#!/usr/bin/env python3
"""Validate positive and negative Server wire examples against generated OpenAPI 3.1."""
import json
import sys
from jsonschema import Draft202012Validator, FormatChecker
from referencing import Registry, Resource

with open(sys.argv[1], encoding="utf-8") as stream:
    doc = json.load(stream)
registry = Registry().with_resource("urn:pharos:server", Resource.from_contents({"$schema": "https://json-schema.org/draft/2020-12/schema", **doc}))

def check(name, value, valid):
    schema = {"$ref": f"urn:pharos:server#/components/schemas/{name}"}
    errors = list(Draft202012Validator(schema, registry=registry, format_checker=FormatChecker()).iter_errors(value))
    assert (not errors) == valid, (name, value, [e.message for e in errors])

check("ServerInvitationCreate", {"email": "a@example.org", "role": "member"}, True)
check("ServerInvitationCreate", {"email": "a@example.org", "role": "owner"}, False)
check("ServerInvitationCreate", {"email": "a@example.org", "role": "member", "extra": 1}, False)
check("ServerInvitationAccept", {"token": "a" * 69}, True)
check("ServerInvitationAccept", {"token": "a" * 69, "extra": 1}, False)
check("HostedCreateTask", {"objective": "investigate", "reviewPolicy": "required"}, True)
check("HostedCreateTask", {"objective": "investigate", "reviewPolicy": "required", "extra": 1}, False)
check("HostedCreateTask", {"objective": "investigate", "reviewPolicy": "human"}, False)
check("HostedCancelTask", {"expectedRevision": 1}, True)
check("HostedCancelTask", {"expectedRevision": "1"}, False)
grant = {"channelId": "c", "sessionRef": "s", "allowedOperations": ["session.send"], "expiresAt": 10, "revision": 1, "enabled": True}
check("HostedGrant", grant, True)
check("HostedGrant", {**grant, "allowedOperations": ["session.read"]}, False)
check("HostedReceipt", {"attemptId": "a", "leaseEpoch": 1, "kind": "started"}, True)
check("HostedReceipt", {"attemptId": "a", "leaseEpoch": 1, "kind": "started", "result": "x"}, False)
check("HostedReceipt", {"attemptId": "a", "leaseEpoch": 1, "kind": "completed", "result": "x"}, True)
check("HostedReceipt", {"attemptId": "a", "leaseEpoch": 1, "kind": "completed"}, False)
# Cancellation additions are expected only after the Node writer finalizes the wire contract.
check("HostedReceipt", {"attemptId": "a", "leaseEpoch": 1, "kind": "cancelled", "cancelRevision": 3}, True)
check("HostedReceipt", {"attemptId": "a", "leaseEpoch": 1, "kind": "cancelled"}, False)
check("HostedReceipt", {"attemptId": "a", "leaseEpoch": 1, "kind": "cancelled", "cancelRevision": 3, "result": "x"}, False)
check("HostedReceipt", {"attemptId": "a", "leaseEpoch": 1, "kind": "started", "cancelRevision": 3}, False)
check("HostedCancelControl", {"attemptId": "a", "leaseEpoch": 1}, True)
check("HostedCancelControl", {"attemptId": "a", "leaseEpoch": 1, "extra": True}, False)

check("HostedReceipt", {"attemptId": "a", "leaseEpoch": 1, "kind": "started", "cancelRevision": None}, True)
check("HostedCancelReport", {"attemptId": "a", "leaseEpoch": 1, "cancelRevision": 3, "status": "unsupported"}, True)
check("HostedCancelReport", {"attemptId": "a", "leaseEpoch": 1, "cancelRevision": 3, "status": "uncertain"}, True)
check("HostedCancelReport", {"attemptId": "a", "leaseEpoch": 1, "cancelRevision": 3, "status": "not_authorized"}, True)
check("HostedCancelReport", {"attemptId": "a", "leaseEpoch": 1, "cancelRevision": 3, "status": "cancelled"}, False)
check("HostedCancelReport", {"attemptId": "a", "leaseEpoch": 1, "cancelRevision": 3, "status": "unsupported", "extra": True}, False)

task = {"threadId": "t", "objective": "work", "state": "cancel_requested", "revision": 4, "result": None, "resultDigest": None, "reviewPolicy": "required", "cancelStatus": "not_authorized", "author": "user:member", "createdAt": 1700000000, "updatedAt": 1700000001, "attempts": [], "reviews": []}
check("HostedTask", task, True)
for required in ("author", "createdAt", "updatedAt", "attempts", "reviews"):
    check("HostedTask", {k: v for k, v in task.items() if k != required}, False)
check("HostedTask", {**task, "cancelStatus": "done"}, False)
check("HostedTask", {**task, "result": "answer", "resultDigest": "a" * 64}, True)
# Empty result has a real digest; schema validates its shape, not its content.
check("HostedTask", {**task, "result": "", "resultDigest": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"}, True)
check("HostedTask", {**task, "result": "answer", "resultDigest": "0" * 64}, True)
check("HostedTask", {**task, "result": "answer", "resultDigest": None}, False)
check("HostedTask", {**task, "result": None, "resultDigest": "a" * 64}, False)
check("HostedTask", {**task, "result": "answer", "resultDigest": "A" * 64}, False)
check("HostedTask", {**task, "result": "answer", "resultDigest": "a" * 63}, False)
check("HostedTask", {**task, "result": "answer", "resultDigest": "a" * 64 + "\n"}, False)
# Unknown policies remain representable; task states follow the published enum.
check("HostedTask", {**task, "reviewPolicy": "future_policy"}, True)
check("HostedTask", {**task, "state": "future_state"}, False)

def check_inline(schema, value, valid):
    errors = list(Draft202012Validator({**schema, "components": doc["components"]}, registry=registry).iter_errors(value))
    assert (not errors) == valid, (value, [e.message for e in errors])

channel_request = doc["paths"]["/api/v1/tenants/{tenantId}/channels"]["post"]["requestBody"]["content"]["application/json"]["schema"]
check_inline(channel_request, {"name": "Channel", "ignored": True}, True)
check_inline(channel_request, {"name": 3}, False)
check("HostedReceipt", {"attemptId": "a", "leaseEpoch": 1, "kind": "unknown"}, False)
check("HostedReceipt", {"attemptId": "a", "leaseEpoch": 9223372036854775808, "kind": "started"}, False)
# Legacy HTTP command polling is retired; Node commands use WebSocket.
claim_response = doc["paths"]["/api/v1/tenants/{tenantId}/nodes/me/commands/claim"]["post"]["responses"]["410"]["content"]["application/json"]["schema"]
check_inline(claim_response, {"error": {"code": "nodeCommandsWebSocketOnly"}}, True)
check_inline(claim_response, {"error": {"code": "unavailable"}}, False)
print("Server invitation/task schema examples passed")
