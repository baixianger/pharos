#!/usr/bin/env python3
"""Compare redacted mounted SuperAgent HTTP receipts with generated Server OpenAPI."""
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
assert records, "No SuperAgent HTTP receipts"
observed = {(r["operationId"], r["status"]) for r in records}
assert ("sendServerSuperAgentMessage", 202) in observed
assert ("getServerSuperAgentRequest", 200) in observed
assert ("listServerSuperAgentMessages", 200) in observed

def issues(schema, value):
    return list(Draft202012Validator({**schema, "components": doc["components"]}, registry=registry).iter_errors(value))

for record in records:
    op = operations[record["operationId"]]
    status = str(record["status"])
    content_type = "text/plain" if isinstance(record["response"], str) else "application/json"
    if content_type == "application/json":
        assert record["cacheControl"] == "no-store", record["operationId"]
    response = op["responses"][status]["content"][content_type]["schema"]
    errors = issues(response, record["response"])
    assert not errors, (record["operationId"], status, [e.message for e in errors])
    if record["request"] is not None and "requestBody" in op and 200 <= record["status"] < 300:
        request = op["requestBody"]["content"]["application/json"]["schema"]
        errors = issues(request, record["request"])
        assert not errors, (record["operationId"], [e.message for e in errors])
print(f"Validated {len(records)} mounted SuperAgent HTTP receipts against Server OpenAPI")
