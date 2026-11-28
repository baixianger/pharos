#!/usr/bin/env bash
# OpenAPI drift + incomplete ratchet + structural checks.
# Fail message always points at Scripts/export_openapi.sh.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

if ! Scripts/export_openapi.sh --check; then
  echo "OpenAPI drift detected. Run: Scripts/export_openapi.sh && git add contracts/openapi && commit." >&2
  exit 1
fi

python3 Scripts/check_openapi.py contracts/openapi/current.json \
  --baseline contracts/openapi/incomplete-baseline.json
python3 Scripts/check_openapi.py contracts/openapi/protected.json \
  --baseline contracts/openapi/incomplete-baseline.json
python3 Scripts/check_openapi.py contracts/openapi/server.json \
  --baseline contracts/openapi/incomplete-baseline.json
python3 -m unittest Tests.Contracts.test_openapi
echo "OpenAPI gate passed."
