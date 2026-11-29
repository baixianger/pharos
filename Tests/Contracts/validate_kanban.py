"""Independent OpenAPI 3.1 and JSON Schema checks; see requirements-kanban.txt."""
import copy
import json
import os
from pathlib import Path

from jsonschema import Draft202012Validator
from openapi_spec_validator import validate_spec
from openapi_spec_validator.validation.exceptions import OpenAPIValidationError
from kanban_bindings import captured_exchanges, validate_bindings

ROOT = Path(__file__).resolve().parents[2]
document = json.loads((ROOT / "contracts/openapi/current.json").read_text())
validate_spec(document)
print(f"Validated {validate_bindings(document, captured_exchanges())} exchanges against their published operation/status")
broken = copy.deepcopy(document)
broken["paths"]["/api/v1/channels/{channelId}/kanban"]["get"]["responses"] = {}
try:
    validate_spec(broken)
except OpenAPIValidationError:
    pass
else:
    raise AssertionError("OAS validator accepted an operation without responses")


def check(name, good, bad):
    schema = {"$ref": f"#/components/schemas/{name}", "components": document["components"]}
    validator = Draft202012Validator(schema)
    for value in good:
        validator.validate(value)
    for value in bad:
        assert not validator.is_valid(value), (name, value)
    print(f"{name}: {len(good)} accepted, {len(bad)} rejected")


card = {"cardId": "c", "channelId": "ch", "title": "Task", "status": "backlog",
        "position": 0, "createdAtMs": 123, "updatedAtMs": 124}
check("CreateChannelKanbanCardRequest", [{"title": "Task"}, {"title": "Task", "status": None}],
      [{}, {"title": None}, {"title": 7}, {"title": "Task", "sessionId": 3}])
check("UpdateChannelKanbanCardRequest", [{}, {"sessionId": None}, {"sessionId": "  "}, {"position": -1}],
      [{"position": "1"}, {"title": []}])
check("ChannelKanbanCard", [card, dict(card, sessionId="s")],
      [{}, dict(card, position="0"), dict(card, sessionId=None)])
check("ChannelKanbanBoard", [{"channelId": "ch", "cards": [card]}],
      [{"channelId": "ch"}, {"channelId": "ch", "cards": [{}]}])
check("ChannelKanbanError", [
    {"contractsVersion": "x", "error": {"code": "sessionNotFound", "id": "c"}},
    {"contractsVersion": "x", "error": {"code": "unsupportedOperation", "message": "not configured", "field": "kanban"}},
], [{"error": {"code": "sessionNotFound"}},
    {"contractsVersion": "x", "error": {"code": "unsupportedOperation", "message": "x"}}])
check("ChannelKanbanUnauthorized", [{"error": {"code": "unauthorized", "message": "missing or invalid bearer token"}}],
      [{"error": {"code": "unauthorized"}}])
samples_path = os.environ["PHAROS_KANBAN_CONTRACT_SAMPLES"]
samples = json.loads(Path(samples_path).read_text())
assert len(samples) >= 12
for sample in samples:
    schema = {"$ref": f"#/components/schemas/{sample['schema']}", "components": document["components"]}
    Draft202012Validator(schema).validate(sample["body"])
bad_card = copy.deepcopy(next(sample["body"] for sample in samples if sample["schema"] == "ChannelKanbanCard"))
del bad_card["cardId"]
schema = {"$ref": "#/components/schemas/ChannelKanbanCard", "components": document["components"]}
assert not Draft202012Validator(schema).is_valid(bad_card), "mutated real response was accepted"
print(f"Validated {len(samples)} captured real router request/response bodies; rejected mutated real card")
print("OAS 3.1 validator accepted document and rejected injected missing responses")
