#!/usr/bin/env bash
# Lint committed OpenAPI snapshots with Spectral (stoplight).
# Uses npx so CI does not need a global install.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
RULESET="$ROOT/contracts/openapi/.spectral.yaml"
SPECTRAL=(npx --yes @stoplight/spectral-cli@6.17.1)

fail=0
for doc in current.json protected.json server.json; do
  echo "spectral lint contracts/openapi/$doc"
  if ! "${SPECTRAL[@]}" lint "contracts/openapi/$doc" --ruleset "$RULESET" --fail-severity error; then
    fail=1
  fi
done
if [[ "$fail" -ne 0 ]]; then
  echo "Spectral lint failed. Fix schemas or adjust contracts/openapi/.spectral.yaml." >&2
  exit 1
fi
echo "Spectral lint passed (errors only; warnings may remain)."
