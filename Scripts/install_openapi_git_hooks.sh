#!/usr/bin/env bash
# Opt-in: install a pre-commit (and optional pre-push) hook that runs the OpenAPI gate.
# Does not replace other hooks; appends a Pharos OpenAPI block if missing.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
HOOK_DIR="$ROOT/.git/hooks"
mkdir -p "$HOOK_DIR"

BLOCK_BEGIN="# >>> pharos-openapi-gate"
BLOCK_END="# <<< pharos-openapi-gate"
SNIPPET=$(cat <<'EOF'
# >>> pharos-openapi-gate
if git rev-parse --show-toplevel >/dev/null 2>&1; then
  root="$(git rev-parse --show-toplevel)"
  if [ -x "$root/Scripts/ci_openapi_gate.sh" ]; then
    # Skip full cargo export on every commit if OpenAPI paths are untouched.
    if git diff --cached --name-only | grep -E '^(contracts/openapi/|rust/crates/pharos-api/src/openapi)' >/dev/null 2>&1 \
      || git diff --name-only | grep -E '^(contracts/openapi/|rust/crates/pharos-api/src/openapi)' >/dev/null 2>&1; then
      "$root/Scripts/ci_openapi_gate.sh" || {
        echo "OpenAPI gate failed. Run: Scripts/export_openapi.sh && git add contracts/openapi && commit." >&2
        exit 1
      }
    fi
  fi
fi
# <<< pharos-openapi-gate
EOF
)

install_hook() {
  local name="$1"
  local path="$HOOK_DIR/$name"
  if [[ -f "$path" ]] && grep -q "$BLOCK_BEGIN" "$path"; then
    echo "Already installed: $path"
    return
  fi
  if [[ ! -f "$path" ]]; then
    printf '#!/usr/bin/env bash\nset -euo pipefail\n' >"$path"
    chmod +x "$path"
  fi
  printf '\n%s\n' "$SNIPPET" >>"$path"
  echo "Installed OpenAPI gate into $path"
}

install_hook pre-commit
if [[ "${1:-}" == "--with-pre-push" ]]; then
  install_hook pre-push
fi
echo "Opt-in OpenAPI hooks ready. Documented in docs/api/openapi-workflow.md / AGENTS.md."
