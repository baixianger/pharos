#!/usr/bin/env bash
# Build only the current headless executable from a narrow, committed-source context.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
PLATFORM=${1:-}
OUTPUT_DIR=${2:-"$ROOT/dist/linux/$PLATFORM"}
case "$PLATFORM" in amd64|arm64) ;; *) echo "usage: Scripts/build_linux_artifacts.sh amd64|arm64 [NEW_OUTPUT_DIR]" >&2; exit 2 ;; esac
command -v docker >/dev/null || { echo "error: docker is required" >&2; exit 1; }
[[ ! -e "$OUTPUT_DIR" ]] || { echo "error: output must be new; retain the prior attempt" >&2; exit 1; }
# No project checkout, provider data or credentials enter the Docker build context.
CONTEXT=$(python3 - "$ROOT" <<'PY'
from pathlib import Path
import hashlib,json,subprocess,sys,tempfile
root=Path(sys.argv[1]);parent=root/'internal/build/linux-release';parent.mkdir(parents=True,exist_ok=True)
context=Path(tempfile.mkdtemp(prefix='owned-',dir=parent));commit=subprocess.check_output(['git','rev-parse','HEAD'],cwd=root,text=True).strip()
names=subprocess.check_output(['git','ls-tree','-r','--name-only',commit,'--','rust'],cwd=root,text=True).splitlines();hashes={}
for name in names:
 raw=subprocess.check_output(['git','show',commit+':'+name],cwd=root);assert (root/name).read_bytes()==raw,'uncommitted Rust source: '+name
 p=context/name;p.parent.mkdir(parents=True,exist_ok=True);p.write_bytes(raw);hashes[name]=hashlib.sha256(raw).hexdigest()
(context/'Dockerfile').write_bytes((root/'Dockerfile.mesh-linux').read_bytes())
(context/'source-manifest.json').write_text(json.dumps({'sourceCommit':commit,'sourceFiles':hashes,'dockerfileSha256':hashlib.sha256((context/'Dockerfile').read_bytes()).hexdigest()},indent=2)+'\n')
print(context)
PY
)
# Keep the owned context and logs as reproducible evidence; never prune shared caches.
mkdir -p "$(dirname "$OUTPUT_DIR")"
docker build --platform "linux/$PLATFORM" \
  --build-arg "PHAROS_TARGET=$PLATFORM" \
  --file "$CONTEXT/Dockerfile" --target artifacts \
  --output "type=local,dest=$OUTPUT_DIR" "$CONTEXT"
cp "$CONTEXT/source-manifest.json" "$OUTPUT_DIR/source-manifest.json"
chmod 0755 "$OUTPUT_DIR/pharos"
printf '%s\n' "$OUTPUT_DIR/pharos"
