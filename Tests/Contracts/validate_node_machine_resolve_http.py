#!/usr/bin/env python3
"""Validate redacted actual owner-Node machine-resolution records against fresh Node OAS."""
import json
import sys
import unicodedata

from jsonschema import Draft202012Validator

PATH = "/api/v1/node/directory/resolve-node"
OPERATION = "resolveNodeDirectoryNode"
STATUSES = {200, 400, 401, 403, 503}
CODES = {400: "invalidRequest", 401: "unauthorized", 403: "forbidden", 503: "unavailable"}
REQUEST_KEYS = {"serverOrigin", "tenantId", "serverNodeId"}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def resolve_schema(document, schema):
    require(isinstance(schema, dict), "malformed schema")
    if "$ref" not in schema:
        return schema
    ref = schema["$ref"]
    require(isinstance(ref, str) and ref.startswith("#/components/schemas/"), "unexpected schema reference")
    name = ref.removeprefix("#/components/schemas/")
    require("/" not in name and name in document["components"]["schemas"], "unresolved schema reference")
    return document["components"]["schemas"][name]


def checked_schema(document, schema, required):
    schema = resolve_schema(document, schema)
    require(schema.get("type") == "object" and schema.get("additionalProperties") is False, "object schema must prohibit extras")
    require(set(schema.get("required", [])) == required and set(schema.get("properties", {})) == required, "object schema fields differ from contract")
    require(all(schema["properties"][key].get("type") == "string" and schema["properties"][key].get("minLength", 0) >= 1 for key in required), "object fields must be nonempty strings")
    Draft202012Validator.check_schema(schema)
    return schema


def validate(document, records):
    require(isinstance(document, dict) and document.get("openapi") == "3.1.0", "invalid Node OAS")
    op = document["paths"][PATH]["post"]
    require(op.get("operationId") == OPERATION and op.get("x-pharos-role") == "node", "wrong Node operation")
    require(op.get("security") == [{"PharosOwnerBearer": []}], "owner bearer security required")
    parameters = op.get("parameters")
    require(isinstance(parameters, list) and len(parameters) == 1 and isinstance(parameters[0], dict), "exactly one Origin parameter required")
    origin = parameters[0]
    require(origin.get("name") == "Origin" and origin.get("in") == "header" and origin.get("required") is True, "required Origin header missing")
    require(origin.get("schema", {}).get("type") == "string" and origin["schema"].get("minLength", 0) >= 1, "Origin must be a nonempty string")
    require(document.get("x-pharos-role") != "server", "Server OAS is not Node OAS")
    request_schema = checked_schema(document, op["requestBody"]["content"]["application/json"]["schema"], REQUEST_KEYS)
    responses = op["responses"]
    require(all(str(status) in responses for status in STATUSES), "missing response schema")
    response_schema = checked_schema(document, responses["200"]["content"]["application/json"]["schema"], {"localNodeId"})
    for status in STATUSES:
        response = responses[str(status)]
        require(response["headers"]["Cache-Control"]["required"] is True and response["headers"]["Cache-Control"]["schema"].get("const") == "no-store", "no-store response header missing")
        schema = response["content"]["application/json"]["schema"]
        Draft202012Validator.check_schema(schema)
        if status != 200:
            probe = Draft202012Validator(schema)
            valid = {"error": {"code": CODES[status]}}
            if status == 401:
                valid["error"]["message"] = "missing or invalid bearer token"
            require(probe.is_valid(valid), "error schema rejects expected response")
            wrong = {"error": {"code": "wrong", "message": "missing or invalid bearer token"}}
            require(not probe.is_valid(wrong), "error schema permits wrong code")
    require(isinstance(records, list) and records, "wire records must be a nonempty array")
    observed = set()
    successes = set()
    for record in records:
        require(isinstance(record, dict) and record.get("operationId") == OPERATION, "wrong receipt operation")
        status = record.get("status")
        require(type(status) is int and status in STATUSES, "unknown receipt status")
        require(record.get("cacheControl") == "no-store", "receipt missing no-store")
        require("response" in record, "receipt missing response")
        value = record["response"]
        schema = response_schema if status == 200 else responses[str(status)]["content"]["application/json"]["schema"]
        require(Draft202012Validator(schema).is_valid(value), "response violates schema")
        if status == 200:
            request = record.get("request")
            require(isinstance(request, dict) and set(request) == REQUEST_KEYS, "successful request has unexpected fields")
            require(Draft202012Validator(request_schema).is_valid(request), "successful request violates schema")
            require(all(isinstance(v, str) and 0 < len(v.encode("utf-8")) <= 512 and not any(unicodedata.category(ch) == "Cc" for ch in v) for v in request.values()), "invalid successful request field")
            require(isinstance(value, dict) and set(value) == {"localNodeId"}, "success contains extra fields")
            marker = json.dumps([request, value], sort_keys=True, separators=(",", ":"))
            require(marker not in successes, "duplicate success record")
            successes.add(marker)
        else:
            require(isinstance(value, dict) and isinstance(value.get("error"), dict) and value["error"].get("code") == CODES[status], "wrong typed error")
        observed.add(status)
    require(observed == STATUSES, "actual response status coverage incomplete")
    return len(records)


def main(argv):
    if len(argv) != 3:
        raise ValueError("expected explicit Node OAS and wire receipt paths")
    with open(argv[1], encoding="utf-8") as f:
        document = json.load(f)
    with open(argv[2], encoding="utf-8") as f:
        records = json.load(f)
    count = validate(document, records)
    print(f"Validated {count} Node machine-resolution records")


if __name__ == "__main__":
    try:
        main(sys.argv)
    except Exception as error:
        print(f"Node machine-resolution validation failed: {type(error).__name__}", file=sys.stderr)
        sys.exit(1)
