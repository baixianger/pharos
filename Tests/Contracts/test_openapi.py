"""Fault injections prove that the contract gate detects structural regressions."""
import importlib.util
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("check_openapi", ROOT / "Scripts/check_openapi.py")
CHECKER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CHECKER)


class OpenAPIContractTests(unittest.TestCase):
    def setUp(self):
        self.document = json.loads((ROOT / "contracts/openapi/current.json").read_text())

    def test_published_structure_is_valid_and_partial(self):
        report = CHECKER.inspect(self.document)
        self.assertFalse(report["issues"], report)
        self.assertGreater(report["operations"], 0)
        self.assertEqual(report["coverage"], "partial")
        self.assertTrue(report["operationsWithIncompleteSchemas"])

    def test_missing_path_parameter_fails(self):
        operation = self.document["paths"]["/api/v1/sessions/{sessionId}/messages"]["post"]
        operation["parameters"] = []
        self.assertTrue(any("path parameters" in item for item in CHECKER.inspect(self.document)["issues"]))

    def test_duplicate_operation_id_fails(self):
        self.document["paths"]["/health"]["get"]["operationId"] = "listSessions"
        self.assertTrue(any("duplicate operationId" in item for item in CHECKER.inspect(self.document)["issues"]))

    def test_dangling_schema_reference_fails(self):
        del self.document["components"]["schemas"]["HealthResponse"]
        self.assertTrue(any("Unresolved reference" in item for item in CHECKER.inspect(self.document)["issues"]))

    def test_partial_contract_cannot_claim_complete(self):
        self.document["x-pharos-coverage"] = "complete"
        self.assertTrue(any("advertised as complete" in item for item in CHECKER.inspect(self.document)["issues"]))


if __name__ == "__main__":
    unittest.main()
