#!/usr/bin/env python3
"""Check Pharos contract structure and report coverage; not a full OAS validator."""
import argparse
import json
from pathlib import Path
from typing import Optional
import re

METHODS = {"get", "put", "post", "delete", "options", "head", "patch", "trace"}


def inspect(document):
    issues, incomplete, operation_ids = [], [], set()
    count = 0
    if document.get("openapi") != "3.1.0":
        issues.append("Review contract tooling before changing the OAS version")
    if not document.get("paths"):
        issues.append("No paths collected")
    for path, item in document.get("paths", {}).items():
        expected = set(re.findall(r"\{([^}]+)\}", path))
        for method, operation in item.items():
            if method not in METHODS:
                continue
            count += 1
            label = f"{method.upper()} {path}"
            identity = operation.get("operationId")
            if not identity or identity in operation_ids:
                issues.append(f"{label}: missing or duplicate operationId {identity}")
            operation_ids.add(identity)
            parameters = item.get("parameters", []) + operation.get("parameters", [])
            declared = {p.get("name") for p in parameters if p.get("in") == "path"}
            if declared != expected:
                issues.append(f"{label}: path parameters do not match template")
            for parameter in parameters:
                if parameter.get("in") == "path" and (
                    parameter.get("required") is not True or "schema" not in parameter
                ):
                    issues.append(f"{label}: path parameter must be required and typed")
            if not operation.get("responses"):
                issues.append(f"{label}: no responses")
            if operation.get("x-pharos-schema-status") != "complete":
                incomplete.append(label)

    def visit(value):
        if isinstance(value, dict):
            if "$ref" in value:
                reference = value["$ref"]
                if not reference.startswith("#/"):
                    issues.append(f"Unbundled reference: {reference}")
                else:
                    target = document
                    try:
                        for part in reference[2:].split("/"):
                            target = target[part.replace("~1", "/").replace("~0", "~")]
                    except (KeyError, TypeError):
                        issues.append(f"Unresolved reference: {reference}")
            for child in value.values():
                visit(child)
        elif isinstance(value, list):
            for child in value:
                visit(child)

    visit(document)
    if document.get("x-pharos-coverage") != "partial" and incomplete:
        issues.append("Incomplete schemas must not be advertised as complete coverage")
    return {
        "scope": "Structural checks only; not handler coverage or full OAS validation",
        "operations": count,
        "coverage": document.get("x-pharos-coverage", "unknown"),
        "operationsWithIncompleteSchemas": incomplete,
        "issues": issues,
    }


def apply_baseline(report, document_path: Path, baseline_path: Optional[Path]):
    if baseline_path is None:
        return
    baseline = json.loads(baseline_path.read_text())
    docs = baseline.get("documents") or {}
    entry = docs.get(document_path.name)
    if not entry:
        report["issues"].append(
            f"No incomplete baseline for {document_path.name} in {baseline_path}"
        )
        return
    max_incomplete = entry["maxIncomplete"]
    incomplete = len(report["operationsWithIncompleteSchemas"])
    report["incompleteCount"] = incomplete
    report["maxIncomplete"] = max_incomplete
    if incomplete > max_incomplete:
        report["issues"].append(
            f"{document_path.name}: incomplete ops rose to {incomplete} "
            f"(baseline maxIncomplete={max_incomplete}). "
            "Complete schemas or raise the ceiling in "
            "contracts/openapi/incomplete-baseline.json after review. "
            "If snapshots drifted: run Scripts/export_openapi.sh and commit."
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("document", type=Path)
    parser.add_argument("--require-complete", action="store_true")
    parser.add_argument(
        "--baseline",
        type=Path,
        help="incomplete-baseline.json; fail if incomplete count increases",
    )
    args = parser.parse_args()
    report = inspect(json.loads(args.document.read_text()))
    if args.require_complete and report["coverage"] != "complete":
        report["issues"].append("Full contract coverage has not been established")
    apply_baseline(report, args.document, args.baseline)
    print(json.dumps(report, indent=2))
    return 1 if report["issues"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
