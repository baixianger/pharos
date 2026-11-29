#!/usr/bin/env python3
"""Validate sanitized Host webhook response envelopes; never echo wire data."""
import collections
import json
import re
import sys
from pathlib import Path

EXPECTED = {"200", "400", "403", "404", "409", "413", "503"}
OPERATIONS = {"github": "receiveHostedGithubWebhook", "linear": "receiveHostedLinearWebhook"}
FIELDS = {"provider", "method", "path", "case", "status", "responseHeaders", "responseBodyHex"}
FORBIDDEN_HEADERS = {"set-cookie", "cookie", "authorization", "proxy-authorization", "x-hub-signature-256", "linear-signature"}


def validate(doc, records):
    if not isinstance(records, list) or len(records) != 25:
        raise ValueError("record count")
    coverage = {name: set() for name in OPERATIONS}
    seen = collections.Counter()
    for record in records:
        if not isinstance(record, dict) or set(record) != FIELDS:
            raise ValueError("record fields")
        provider = record["provider"]
        if record["method"] != "POST" or type(record["status"]) is not int:
            raise ValueError("method or status")
        path = record["path"]
        if not isinstance(path, str) or not re.fullmatch(r"/webhooks/[a-z]+/[A-Za-z0-9_-]+", path):
            raise ValueError("path")
        if record["responseBodyHex"] != "":
            raise ValueError("nonempty response")
        headers = record["responseHeaders"]
        if not isinstance(headers, list):
            raise ValueError("headers")
        for pair in headers:
            if not isinstance(pair, list) or len(pair) != 2 or not all(isinstance(x, str) for x in pair):
                raise ValueError("header shape")
            if pair[0].lower() in FORBIDDEN_HEADERS:
                raise ValueError("private response header")
            if pair[0].lower() not in {"content-length", "date"}:
                raise ValueError("unexpected response header")
            if pair[0].lower() == "content-length" and pair[1] != "0":
                raise ValueError("inconsistent response length")
        status = str(record["status"])
        if provider == "unknown":
            if path != "/webhooks/unknown/synthetic-subscription" or record["case"] != "unknown_provider" or status != "404":
                raise ValueError("unknown provider")
            seen["unknown"] += 1
            continue
        if provider not in OPERATIONS or not path.startswith(f"/webhooks/{provider}/") or status not in EXPECTED:
            raise ValueError("provider or status")
        op = doc["paths"][f"/webhooks/{provider}/{{subscriptionId}}"]["post"]
        if op.get("operationId") != OPERATIONS[provider] or status not in op["responses"] or "content" in op["responses"][status]:
            raise ValueError("OpenAPI response")
        coverage[provider].add(status)
    if seen["unknown"] != 1 or any(statuses != EXPECTED for statuses in coverage.values()):
        raise ValueError("incomplete coverage")


def main():
    doc = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
    records = json.loads(Path(sys.argv[2]).read_text(encoding="utf-8"))
    validate(doc, records)
    print("Validated 25 bodyless response envelopes; each provider covers seven statuses and unknown provider covers 404")


if __name__ == "__main__":
    try:
        main()
    except Exception:
        print("Host webhook response validation failed", file=sys.stderr)
        sys.exit(1)
