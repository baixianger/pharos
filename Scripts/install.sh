#!/bin/sh
# macOS Apple Silicon installer. Run setup from /dev/tty when piped to sh.
set -eu
umask 077
fail() { echo "pharos: $*" >&2; exit 1; }
[ "$(uname -s)-$(uname -m)" = Darwin-arm64 ] || fail 'This release supports Apple Silicon macOS only'
[ "$(sw_vers -productVersion | cut -d. -f1)" -ge 13 ] || fail 'macOS 13 or later is required'
base="$HOME/.local/share/pharos"
bin="$HOME/.local/bin"
[ ! -L "$base" ] || fail 'Install directory must not be a symlink'
if [ -e "$base/current" ] && [ "${PHAROS_INSTALL_ONLY:-0}" != 1 ]; then
  fail 'Existing installation: use pharos update. For manual recovery, stop Node and rerun with PHAROS_INSTALL_ONLY=1; do not interrupt active work.'
fi
for name in pharos pharos-node; do
  if [ -e "$bin/$name" ] || [ -L "$bin/$name" ]; then
    [ -L "$bin/$name" ] && [ "$(readlink "$bin/$name")" = "$base/current/bin/$name" ] || fail "$bin/$name already exists; preserve or remove it before installing"
  fi
done
scratch=$(mktemp -d "${TMPDIR:-/tmp}/pharos-install.XXXXXXXX")
trap 'rm -rf "$scratch"' EXIT HUP INT TERM
url=https://github.com/baixianger/pharos/releases/latest/download
if [ -n "${PHAROS_INSTALL_VERSION:-}" ]; then
  case $PHAROS_INSTALL_VERSION in *[!0-9.]*|.*|*..*|*.) fail 'Invalid requested stable version';; esac
  url="https://github.com/baixianger/pharos/releases/download/v$PHAROS_INSTALL_VERSION"
fi
archive=pharos-darwin-arm64.tar.gz
fetch() { curl --proto '=https' --tlsv1.2 --fail --silent --show-error --location "$1" -o "$2"; }
fetch "$url/$archive" "$scratch/$archive"
fetch "$url/$archive.sha256" "$scratch/$archive.sha256"
(cd "$scratch" && shasum -a 256 -c "$archive.sha256")
# Refuse traversal and links before extracting. Official packages have one root.
names=$(tar -tzf "$scratch/$archive")
printf '%s\n' "$names" | grep -Eq '(^|/)\.\.(/|$)|^/' && fail 'Unsafe archive paths'
tar -tvzf "$scratch/$archive" | awk 'substr($0,1,1)!="d" && substr($0,1,1)!="-" {exit 1}' || fail 'Archive contains links or special files'
tar -xzf "$scratch/$archive" -C "$scratch"
set -- "$scratch"/pharos-core-*
[ "$#" -eq 1 ] && [ -d "$1" ] || fail 'Invalid package root'
package=$1
(cd "$package" && shasum -a 256 -c SHA256SUMS >/dev/null)
for name in pharos pharos-magpie-reader; do
  codesign --verify --strict -R='anchor apple generic and certificate leaf[subject.OU] = "TN7ZDD72P2" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists' "$package/bin/$name"
done
version=$(plutil -extract release raw -o - "$package/MANIFEST.json")
case $version in ''|*[!a-zA-Z0-9._+-]*) fail 'Invalid package version';; esac
[ -z "${PHAROS_INSTALL_VERSION:-}" ] || [ "$version" = "$PHAROS_INSTALL_VERSION" ] || fail 'Downloaded version differs from request'
mkdir -p "$base/releases" "$bin"
if [ -e "$base/releases/$version" ]; then
  cmp "$package/MANIFEST.json" "$base/releases/$version/MANIFEST.json" >/dev/null || fail 'Different package already installed under this version'
else
  mv "$package" "$base/releases/$version"
fi
receipt="$base/releases/$version/INSTALLATION.json"
[ ! -d "$receipt" ] || fail 'Installation receipt path is a directory'
receipt_tmp="$base/releases/$version/.INSTALLATION.$$.json"
(set -C; printf '{}' > "$receipt_tmp") || fail 'Cannot create installation receipt'
plutil -insert schemaVersion -integer 1 "$receipt_tmp"
plutil -insert manager -string shell "$receipt_tmp"
plutil -insert entrypoint -string "$base/current/bin/pharos" "$receipt_tmp"
mv -f "$receipt_tmp" "$receipt"
[ ! -e "$base/current" ] || [ -L "$base/current" ] || fail 'Current install path is not a symlink'
ln -sfn "$base/releases/$version" "$base/current"
for name in pharos pharos-node; do ln -sfn "$base/current/bin/$name" "$bin/$name"; done
echo "Installed Pharos $version in $base"
if [ "${PHAROS_INSTALL_ONLY:-0}" = 1 ]; then
  echo "Setup required: $bin/pharos-node setup"
elif [ -r /dev/tty ]; then
  # Downloaded files remain available if enrollment is cancelled; never claim online.
  "$bin/pharos-node" setup < /dev/tty
else
  echo "Setup required in a terminal: $bin/pharos-node setup"
  exit 1
fi
