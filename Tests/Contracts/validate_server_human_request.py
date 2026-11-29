#!/usr/bin/env python3
"""Positive and negative examples for HumanRequest OpenAPI schemas."""
import json
import sys
from jsonschema import Draft202012Validator
from referencing import Registry, Resource

with open(sys.argv[1], encoding="utf-8") as stream:
    doc = json.load(stream)
registry = Registry().with_resource("urn:pharos:server", Resource.from_contents({"$schema": "https://json-schema.org/draft/2020-12/schema", **doc}))

def check(name, value, valid):
    problems = list(Draft202012Validator({"$ref": f"urn:pharos:server#/components/schemas/{name}"}, registry=registry).iter_errors(value))
    assert (not problems) == valid, (name, value, [p.message for p in problems])

choice = {"kind": "choice", "question": "Choose", "options": [{"id": "a", "label": "A"}], "eligible": "reviewers", "expiresAt": None}
check("ServerHumanCreate", choice, True)
check("ServerHumanCreate", {**choice, "options": []}, False)
check("ServerHumanCreate", {**choice, "extra": 1}, False)
check("ServerHumanCreate", {**choice, "eligible": "agents"}, False)
check("ServerHumanCreate", {**choice, "kind": "clarification", "options": []}, True)
check("ServerHumanCreate", {**choice, "options": [{"id": "a", "label": "A", "extra": 1}]}, False)
check("ServerHumanDecide", {"revision": 1, "answer": {"optionId": "a", "text": None}}, True)
check("ServerHumanDecide", {"revision": 1, "answer": {"text": "explain"}}, True)
check("ServerHumanDecide", {"revision": 1, "answer": {"optionId": None, "text": None}}, False)
check("ServerHumanDecide", {"revision": 1, "answer": {"optionId": "a", "text": ""}}, False)
check("ServerHumanDecide", {"revision": 1, "answer": {"text": "x", "extra": True}}, False)
check("ServerHumanDecide", {"revision": "1", "answer": {"text": "x"}}, False)
request = {"id": "r", "channelId": "c", "threadId": "t", **choice, "revision": 1, "state": "pending", "delivery": None, "sourceKind": "thread", "sourceId": "t", "sourceRevision": "1", "sourceHash": "thread"}
check("ServerHumanRequest", request, True)
check("ServerHumanRequest", {**request, "state": "expired"}, True)
check("ServerHumanRequest", {**request, "state": "unknown"}, False)
decision = {"id": "d", "requestId": "r", "revision": 1, "answer": {"optionId": "a", "text": None}, "delivery": "pending", "decidedAt": 1}
check("ServerHumanDecision", decision, True)
check("ServerHumanDecision", {**decision, "delivery": "sent"}, False)
print("Server HumanRequest schema examples passed")
