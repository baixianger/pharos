#!/usr/bin/env python3
"""Validate organization provisioning schemas and optional HTTP receipts."""
import json
import sys
from jsonschema import Draft202012Validator
from referencing import Registry, Resource

with open(sys.argv[1], encoding="utf-8") as stream:
    doc = json.load(stream)
registry = Registry().with_resource("urn:pharos:server", Resource.from_contents({"$schema": "https://json-schema.org/draft/2020-12/schema", **doc}))

def check(schema, value, valid):
    errors = list(Draft202012Validator({**schema, "components": doc["components"]}, registry=registry).iter_errors(value))
    assert (not errors) == valid, (value, [e.message for e in errors])

op = doc["paths"]["/api/v1/organizations/{organizationId}/tenant"]["post"]
assert "requestBody" not in op
success = op["responses"]["200"]["content"]["application/json"]["schema"]
check(success, {"tenantId": "t", "orgId": "o"}, True)
check(success, {"tenantId": "t"}, False)
for status, code in [("401", "unauthorized"), ("403", "forbidden"), ("503", "unavailable")]:
    schema = op["responses"][status]["content"]["application/json"]["schema"]
    check(schema, {"error": {"code": code, "message": "Request rejected"}}, True)
    check(schema, {"error": {"code": "unknown", "message": "Request rejected"}}, False)
if len(sys.argv) > 2:
    with open(sys.argv[2], encoding="utf-8") as stream:
        records = json.load(stream)
    assert records, "No HTTP receipts"
    for record in records:
        assert record["operationId"] == "provisionOrganizationTenant"
        status = str(record["status"])
        content = "text/plain" if isinstance(record["response"], str) else "application/json"
        if content == "application/json":
            assert record["cacheControl"] == "no-store"
        check(op["responses"][status]["content"][content]["schema"], record["response"], True)
print("Organization provisioning schema examples passed")
