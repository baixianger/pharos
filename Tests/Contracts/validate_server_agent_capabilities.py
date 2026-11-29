#!/usr/bin/env python3
"""Verify published Agent capability schemas include all current capabilities."""
import json
import sys
from jsonschema import Draft202012Validator
from referencing import Registry, Resource

with open(sys.argv[1], encoding="utf-8") as stream:
    doc = json.load(stream)
registry = Registry().with_resource("urn:pharos:server", Resource.from_contents({"$schema": "https://json-schema.org/draft/2020-12/schema", **doc}))
all_caps = ["channel.read", "channel.post", "task.create", "task.dispatch", "review.request", "feedback.submit"]
create = {"name": "Agent", "expiresAt": 2000000000, "capabilities": all_caps}
metadata = {"id": "a", "name": "Agent", "ownerPrincipalId": "p", "providerType": None, "sessionRef": None, "expiresAt": 2000000000, "revoked": False, "capabilities": all_caps}
for model, example in [("ServerAgentCreate", create), ("ServerAgentMetadata", metadata)]:
    validator = Draft202012Validator({"$ref": f"urn:pharos:server#/components/schemas/{model}"}, registry=registry)
    assert validator.is_valid(example), model
    assert not validator.is_valid({**example, "capabilities": all_caps + ["feedback.submit"]}), model
    assert not validator.is_valid({**example, "capabilities": ["unknown"]}), model
print("Both Agent schemas accept six capabilities and reject invalid sets")
