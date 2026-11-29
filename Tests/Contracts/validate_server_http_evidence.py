#!/usr/bin/env python3
"""Compare synthetic real HTTP receipts with a generated Server OpenAPI document."""
import json
import sys
from jsonschema import Draft202012Validator
from referencing import Registry, Resource

with open(sys.argv[1], encoding="utf-8") as stream:
    doc = json.load(stream)
with open(sys.argv[2], encoding="utf-8") as stream:
    records = json.load(stream)
resource = {"$schema": "https://json-schema.org/draft/2020-12/schema", **doc}
registry = Registry().with_resource("urn:pharos:server", Resource.from_contents(resource))
operations = {
    op["operationId"]: op
    for path in doc["paths"].values()
    for method, op in path.items()
    if method in {"get", "put", "post", "delete", "patch"} and isinstance(op, dict) and "operationId" in op
}
expected = {
    ("createServerInvitation", 200), ("createServerInvitation", 400),
    ("listServerInvitations", 200), ("acceptServerInvitation", 200), ("acceptServerInvitation", 400),
    ("createHostedChannel", 200), ("listHostedChannels", 200),
    ("createHostedThread", 200), ("createHostedTask", 200),
    ("createHostedTask", 400), ("getHostedTask", 200), ("claimHostedCommand", 401),
    ("publishHostedGrant", 200), ("listHostedTargets", 200), ("dispatchHostedTask", 200),
    ("claimHostedCommand", 200), ("receiptHostedCommand", 200),
    ("cancelHostedTask", 200), ("getHostedCancelControl", 200), ("reportHostedCancellation", 200),
}
assert len(records) == len(expected) + 1, (len(records), len(expected))
assert sum(r["operationId"] == "receiptHostedCommand" for r in records) == 2
assert {(r["operationId"], r["status"]) for r in records} == expected

def errors(schema, instance):
    return list(Draft202012Validator({**schema, "components": doc["components"]}, registry=registry).iter_errors(instance))

for record in records:
    op = operations[record["operationId"]]
    status = str(record["status"])
    assert record["cacheControl"] == "no-store", record
    response = op["responses"][status]["content"]["application/json"]["schema"]
    issues = errors(response, record["response"])
    assert not issues, (record["operationId"], status, [e.message for e in issues])
    if record["request"] is not None and "requestBody" in op:
        request = op["requestBody"]["content"]["application/json"]["schema"]
        issues = errors(request, record["request"])
        if status == "200":
            assert not issues, (record["operationId"], [e.message for e in issues])
        elif record["operationId"] in {"createServerInvitation", "createHostedTask"}:
            assert issues, (record["operationId"], "invalid request unexpectedly matched")
print(f"Validated {len(records)} synthetic real HTTP receipts against Server OpenAPI")
