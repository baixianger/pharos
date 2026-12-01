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

    def test_server_core_client_operations_are_published(self):
        server = json.loads((ROOT / "contracts/openapi/server.json").read_text())
        expected = {
            "/api/v1/tenants/{tenantId}/nodes": {"get"},
            "/api/v1/tenants/{tenant}/nodes/{nodeId}/inventory": {"get"},
            "/api/v1/tenants/{tenant}/nodes/{nodeId}/usage": {"get"},
            "/api/v1/tenants/{tenant}/nodes/{nodeId}/sessions/{sessionId}/history": {"get"},
            "/api/v1/tenants/{tenant}/nodes/{nodeId}/sessions/{sessionId}/messages": {"post"},
            "/api/v1/tenants/{tenant}/nodes/{nodeId}/sessions/{sessionId}/events": {"get"},
            "/api/v1/tenants/{tenant}/nodes/{nodeId}/sessions/{sessionId}/requests/{requestId}": {"get"},
            "/api/v1/tenants/{tenant}/nodes/{nodeId}/sessions/{sessionId}/interrupt-request": {"post"},
            "/api/v1/tenants/{tenant}/nodes/{nodeId}/sessions/{sessionId}/interrupt-operations/{operationId}": {"get"},
            "/api/v1/tenants/{tenantId}/channels": {"get", "post"},
            "/api/v1/tenants/{tenantId}/channels/{channelId}/threads": {"get", "post"},
            "/api/v1/tenants/{tenantId}/channels/{channelId}/messages": {"get", "post"},
            "/api/v1/tenants/{tenantId}/channels/{channelId}/tasks": {"get"},
            "/api/v1/tenants/{tenantId}/tasks/{threadId}/dispatch": {"post"},
            "/api/v1/tenants/{tenantId}/tasks/{threadId}/review": {"post"},
            "/api/v1/tenants/{tenantId}/channels/{channelId}/superagent/messages": {"get", "post"},
            "/api/v1/tenants/{tenant}/connections": {"get", "post"},
            "/api/v1/tenants/{tenantId}/channels/{channelId}/provider-webhooks": {"post"},
        }
        for path, methods in expected.items():
            with self.subTest(path=path):
                self.assertTrue(methods <= server["paths"].get(path, {}).keys())

    def test_partial_contract_cannot_claim_complete(self):
        self.document["x-pharos-coverage"] = "complete"
        self.assertTrue(any("advertised as complete" in item for item in CHECKER.inspect(self.document)["issues"]))


if __name__ == "__main__":
    unittest.main()
