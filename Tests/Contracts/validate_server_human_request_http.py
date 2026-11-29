#!/usr/bin/env python3
"""Compare synthetic HumanRequest HTTP receipts with generated Server OpenAPI."""
import json
import sys
from jsonschema import Draft202012Validator
from referencing import Registry, Resource

with open(sys.argv[1], encoding="utf-8") as stream:
    doc = json.load(stream)
with open(sys.argv[2], encoding="utf-8") as stream:
    records = json.load(stream)
registry = Registry().with_resource("urn:pharos:server", Resource.from_contents({"$schema": "https://json-schema.org/draft/2020-12/schema", **doc}))
operations = {op["operationId"]: op for path in doc["paths"].values() for method, op in path.items() if method in {"get", "put", "post", "delete", "patch"} and isinstance(op, dict) and "operationId" in op}
required = {("createServerHumanRequest", 200), ("createServerHumanRequest", 404), ("decideServerHumanRequest", 200), ("decideServerHumanRequest", 409), ("listServerHumanRequests", 200), ("listServerHumanRequests", 403)}
assert len(records) == len(required)
assert {(r["operationId"], r["status"]) for r in records} == required

def issues(schema, value):
    return list(Draft202012Validator({**schema, "components": doc["components"]}, registry=registry).iter_errors(value))

for record in records:
    op = operations[record["operationId"]]
    status = str(record["status"])
    assert record["cacheControl"] == "no-store", record["operationId"]
    response = op["responses"][status]["content"]["application/json"]["schema"]
    problems = issues(response, record["response"])
    assert not problems, (record["operationId"], status, [p.message for p in problems])
    if record["request"] is not None and "requestBody" in op and 200 <= record["status"] < 300:
        request = op["requestBody"]["content"]["application/json"]["schema"]
        problems = issues(request, record["request"])
        assert not problems, (record["operationId"], [p.message for p in problems])
print(f"Validated {len(records)} synthetic HumanRequest HTTP receipts against Server OpenAPI")
