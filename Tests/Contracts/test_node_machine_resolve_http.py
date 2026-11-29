"""Synthetic regression controls for the Node machine wire validator."""
import copy
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("machine_wire", Path(__file__).with_name("validate_node_machine_resolve_http.py"))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


def fixture():
    request = {"type": "object", "additionalProperties": False, "required": sorted(module.REQUEST_KEYS), "properties": {k: {"type": "string", "minLength": 1} for k in module.REQUEST_KEYS}}
    success = {"type": "object", "additionalProperties": False, "required": ["localNodeId"], "properties": {"localNodeId": {"type": "string", "minLength": 1}}}
    responses = {}
    for status in module.STATUSES:
        if status == 200:
            schema = {"$ref": "#/components/schemas/Response"}
        else:
            error = {"type": "object", "required": ["code"], "properties": {"code": {"const": module.CODES[status]}}}
            if status == 401:
                error["required"].append("message")
                error["properties"]["message"] = {"const": "missing or invalid bearer token"}
            schema = {"type": "object", "required": ["error"], "properties": {"error": error}}
        responses[str(status)] = {"headers": {"Cache-Control": {"required": True, "schema": {"const": "no-store"}}}, "content": {"application/json": {"schema": schema}}}
    op = {"operationId": module.OPERATION, "x-pharos-role": "node", "security": [{"PharosOwnerBearer": []}], "requestBody": {"content": {"application/json": {"schema": {"$ref": "#/components/schemas/Request"}}}}, "responses": responses}
    op["parameters"] = [{"name": "Origin", "in": "header", "required": True, "schema": {"type": "string", "minLength": 1}}]
    doc = {"openapi": "3.1.0", "components": {"schemas": {"Request": request, "Response": success}}, "paths": {module.PATH: {"post": op}}}
    records = []
    for status in sorted(module.STATUSES):
        payload = {"localNodeId": "local"} if status == 200 else {"error": {"code": module.CODES[status]}}
        if status == 401:
            payload["error"]["message"] = "missing or invalid bearer token"
        records.append({"operationId": module.OPERATION, "status": status, "cacheControl": "no-store", "request": {"serverOrigin": "https://synthetic.invalid", "tenantId": "tenant", "serverNodeId": "node"} if status == 200 else {"invalid": True}, "response": payload})
    return doc, records


class NodeMachineWireTests(unittest.TestCase):
    def setUp(self):
        self.doc, self.records = fixture()

    def test_valid_and_intentionally_invalid_negative_request(self):
        self.assertEqual(module.validate(self.doc, self.records), 5)

    def reject(self, mutate):
        doc, records = copy.deepcopy(self.doc), copy.deepcopy(self.records)
        mutate(doc, records)
        with self.assertRaises((ValueError, KeyError, TypeError)):
            module.validate(doc, records)

    def test_missing_or_malformed_receipts(self):
        for mutation in (lambda d, r: r.clear(), lambda d, r: r.pop(), lambda d, r: r.append(copy.deepcopy(r[0])), lambda d, r: r[0].update(status=True), lambda d, r: r[0].update(operationId="resolveNodeDirectorySession"), lambda d, r: r[0].update(cacheControl="public"), lambda d, r: r[1]["response"]["error"].update(code="wrong"), lambda d, r: r[0]["response"].update(credential="synthetic"), lambda d, r: r[0]["request"].update(sessionRef="invented")):
            with self.subTest(mutation=mutation):
                self.reject(mutation)

    def test_wrong_or_weakened_contract(self):
        for mutation in (lambda d, r: d["paths"][module.PATH]["post"].update(operationId="other"), lambda d, r: d["paths"][module.PATH]["post"].update(security=[]), lambda d, r: d["components"]["schemas"]["Request"].update(additionalProperties=True), lambda d, r: d["components"]["schemas"]["Response"].update(required=[]), lambda d, r: d["paths"][module.PATH]["post"]["responses"]["403"]["headers"]["Cache-Control"]["schema"].update(const="public"), lambda d, r: d["paths"][module.PATH]["post"]["responses"]["403"]["content"]["application/json"]["schema"]["properties"]["error"]["properties"]["code"].clear()):
            with self.subTest(mutation=mutation):
                self.reject(mutation)

    def test_cli_returns_nonzero_without_echoing_payload(self):
        with tempfile.TemporaryDirectory() as directory:
            doc = Path(directory) / "oas.json"
            records = Path(directory) / "records.json"
            doc.write_text(json.dumps(self.doc))
            records.write_text(json.dumps(self.records))
            command = [sys.executable, str(Path(__file__).with_name("validate_node_machine_resolve_http.py")), str(doc), str(records)]
            good = subprocess.run(command, capture_output=True, text=True, check=False)
            self.assertEqual(good.returncode, 0)
            self.records[0]["response"]["secret"] = "do-not-echo"
            records.write_text(json.dumps(self.records))
            bad = subprocess.run(command, capture_output=True, text=True, check=False)
            self.assertNotEqual(bad.returncode, 0)
            self.assertNotIn("do-not-echo", bad.stdout + bad.stderr)

    def test_missing_optional_or_wrong_origin_contract(self):
        for mutation in (
            lambda p: p.clear(),
            lambda p: p[0].update(required=False),
            lambda p: p[0].update(name="Referer"),
            lambda p: p[0].update(**{"in": "query"}),
            lambda p: p[0]["schema"].update(type="integer"),
            lambda p: p[0]["schema"].update(minLength=0),
            lambda p: p.append(copy.deepcopy(p[0])),
        ):
            with self.subTest(mutation=mutation):
                self.reject(lambda d, r: mutation(d["paths"][module.PATH]["post"]["parameters"]))


if __name__ == "__main__":
    unittest.main()
