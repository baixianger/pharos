#!/usr/bin/env bash
# Breaking-change gate via oasdiff. Intentional breaks: label openapi-breaking-ok
# on the PR, or commit trailer "OpenAPI-Breaking: ok".
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

if [[ "${OPENAPI_BREAKING_OK:-}" == "1" ]]; then
  echo "OPENAPI_BREAKING_OK=1 — skipping oasdiff breaking gate."
  exit 0
fi

BASE_REF="${OPENAPI_BASE_REF:-origin/main}"
if [[ "$BASE_REF" == "0000000000000000000000000000000000000000" ]]; then
  echo "Initial push: no previous contract exists."
  exit 0
fi
if [[ "$(git rev-parse --verify "$BASE_REF")" == "$(git rev-parse HEAD)" ]]; then
  echo "OpenAPI baseline equals HEAD; refusing an ineffective comparison." >&2
  exit 1
fi
if ! git rev-parse --verify "$BASE_REF" >/dev/null 2>&1; then
  echo "Base ref $BASE_REF missing; fetch it or set OPENAPI_BASE_REF." >&2
  exit 1
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

run_one() {
  local name="$1"
  if ! git cat-file -e "$BASE_REF:contracts/openapi/$name" 2>/dev/null; then
    echo "No $name on $BASE_REF — skipping (first introduction)."
    return 0
  fi
  git show "$BASE_REF:contracts/openapi/$name" >"$TMP/base-$name"
  echo "oasdiff breaking $BASE_REF:contracts/openapi/$name -> contracts/openapi/$name"
  if command -v oasdiff >/dev/null 2>&1; then
    oasdiff breaking --fail-on ERR "$TMP/base-$name" "contracts/openapi/$name"
  else
    docker run --rm -v "$ROOT:/work" -v "$TMP:/tmp/base" -w /work \
      tufin/oasdiff:latest \
      breaking --fail-on ERR "/tmp/base/base-$name" "contracts/openapi/$name"
  fi
}

fail=0
for name in current.json server.json; do
  if ! run_one "$name"; then
    echo "Breaking OpenAPI change in $name. Intentional? Set OPENAPI_BREAKING_OK=1 or add label/trailer openapi-breaking-ok, then bump info.version (CONTRACTS_VERSION)." >&2
    fail=1
  fi
done
exit "$fail"
