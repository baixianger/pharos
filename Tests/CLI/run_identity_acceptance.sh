#!/bin/sh
# Run only against an explicitly supplied CLI and a new isolated evidence directory.
set -eu
if [ "$#" -ne 2 ]; then
  echo 'usage: run_identity_acceptance.sh ABSOLUTE_CLI ABSOLUTE_NEW_ROOT' >&2
  exit 2
fi
case "$1" in /*) ;; *) echo 'CLI must be an absolute path' >&2; exit 2;; esac
case "$2" in /*) ;; *) echo 'test root must be an absolute new path' >&2; exit 2;; esac
[ -f "$1" ] && [ -x "$1" ] || { echo 'CLI is not an executable file' >&2; exit 2; }
[ ! -e "$2" ] && [ ! -L "$2" ] || { echo 'test root already exists' >&2; exit 2; }
mkdir -m 700 "$2"
cli=$(cd "$(dirname "$1")" && pwd -P)/$(basename "$1")
root=$(cd "$2" && pwd -P)
repo=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd -P)
export PHAROS_ACCEPTANCE_CLI="$cli" PHAROS_ACCEPTANCE_ROOT="$root"
cd "$repo"
shasum -a 256 "$cli" > "$root/cli.sha256"
find rust/crates -type f \( -name '*.rs' -o -name Cargo.toml \) -print | LC_ALL=C sort | xargs shasum -a 256 > "$root/source.sha256"
shasum -a 256 rust/Cargo.toml rust/Cargo.lock Tests/CLI/run_identity_acceptance.sh >> "$root/source.sha256"
cd rust
cargo test --locked -p pharos-server-host --test cli_identity_acceptance -j 1 -- --ignored --list > "$root/discovery.log"
grep -Fx 'cli_device_login_node_recovery_and_logout: test' "$root/discovery.log"
cargo test --locked -p pharos-server-host --test cli_identity_acceptance -j 1 -- --ignored --exact cli_device_login_node_recovery_and_logout --nocapture > "$root/test.log" 2>&1
cd "$repo"
shasum -a 256 -c "$root/cli.sha256" > "$root/hash-check.log"
shasum -a 256 -c "$root/source.sha256" >> "$root/hash-check.log"
cat "$root/test.log"
