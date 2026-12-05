#!/bin/sh
# macOS/Linux user installer. Run setup from /dev/tty when piped to sh.
set -eu
umask 077
fail() { echo "pharos: $*" >&2; exit 1; }
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64)
    platform=darwin-arm64
    [ "$(sw_vers -productVersion | cut -d. -f1)" -ge 13 ] || fail 'macOS 13 or later is required'
    ;;
  Linux-x86_64) platform=linux-amd64 ;;
  Linux-aarch64|Linux-arm64) platform=linux-arm64 ;;
  *) fail 'Supported targets: Apple Silicon macOS and glibc Linux x86_64/arm64' ;;
esac
for tool in curl tar; do command -v "$tool" >/dev/null || fail "$tool is required"; done
if [ "$platform" != darwin-arm64 ]; then
  for tool in python3 gpg gpgv sha256sum systemctl; do command -v "$tool" >/dev/null || fail "$tool is required for Linux installation"; done
  getconf GNU_LIBC_VERSION >/dev/null 2>&1 || fail 'A glibc Linux distribution is required; Alpine/musl is not supported'
fi
base=${PHAROS_INSTALL_ROOT:-"$HOME/.local/share/pharos"}
bin=${PHAROS_INSTALL_BIN_DIR:-"$HOME/.local/bin"}
validate_directory() {
  path=$1
  case $path in /*) ;; *) fail 'Install paths must be absolute';; esac
  case $path/ in */./*|*/../*|*//* ) fail 'Install paths must be normalized';; esac
  if LC_ALL=C printf '%s' "$path" | LC_ALL=C grep -q '[[:cntrl:]]'; then fail 'Install paths must not contain control characters'; fi
  [ ! -L "$path" ] || fail 'Install path must not be a symlink'
  if [ -e "$path" ]; then
    [ -d "$path" ] && [ -O "$path" ] || fail 'Install path must be an owned directory'
  fi
}
prepare=${PHAROS_INSTALL_PREPARE_DIR:-}
prepared=${PHAROS_INSTALL_PREPARED_PACKAGE:-}
[ -z "$prepare" ] || [ -z "$prepared" ] || fail 'Prepare and apply modes are mutually exclusive'
private_dir() {
  validate_directory "$1"
  [ -d "$1" ] || fail 'Private directory must already exist'
  if [ "$(uname -s)" = Darwin ]; then mode=$(stat -f %Lp "$1"); else mode=$(stat -c %a "$1"); fi
  [ "$mode" = 700 ] || fail 'Private directory must have mode 700'
}
if [ -n "$prepare" ]; then
  private_dir "$prepare"
  [ ! -e "$prepare/package" ] && [ ! -L "$prepare/package" ] || fail 'Prepared package already exists'
fi
if [ -n "$prepared" ]; then
  validate_directory "$prepared"
  [ -d "$prepared" ] || fail 'Prepared package must exist'
  [ "$(basename "$prepared")" = package ] || fail 'Invalid prepared package path'
  private_dir "$(dirname "$prepared")"
  [ "${PHAROS_INSTALL_ONLY:-0}" = 1 ] || fail 'Prepared apply requires install-only mode'
fi
validate_directory "$base"
validate_directory "$bin"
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
if [ -z "$prepared" ]; then
url=https://github.com/baixianger/pharos/releases/latest/download
if [ -n "${PHAROS_INSTALL_VERSION:-}" ]; then
  case $PHAROS_INSTALL_VERSION in *[!0-9.]*|.*|*..*|*.) fail 'Invalid requested stable version';; esac
  url="https://github.com/baixianger/pharos/releases/download/v$PHAROS_INSTALL_VERSION"
fi
archive="pharos-$platform.tar.gz"
fetch() { curl --proto '=https' --tlsv1.2 --fail --silent --show-error --location "$1" -o "$2"; }
fetch "$url/$archive" "$scratch/$archive"
fetch "$url/$archive.sha256" "$scratch/$archive.sha256"
if [ "$platform" = darwin-arm64 ]; then
  (cd "$scratch" && shasum -a 256 -c "$archive.sha256")
else
  # The repository entry is the installer's trust source, distinct from release
  # assets: replacing an archive/checksum alone cannot replace the trusted key.
  fetch https://raw.githubusercontent.com/baixianger/pharos/main/Scripts/release-signing-public-key.asc "$scratch/release-key.asc"
  fetch "$url/$archive.asc" "$scratch/$archive.asc"
  mkdir "$scratch/gnupg"; chmod 700 "$scratch/gnupg"
  gpg --no-options --homedir "$scratch/gnupg" --batch --dearmor --output "$scratch/release-key.gpg" "$scratch/release-key.asc"
  gpgv --homedir "$scratch/gnupg" --keyring "$scratch/release-key.gpg" "$scratch/$archive.asc" "$scratch/$archive" || fail 'Release signature verification failed'
  (cd "$scratch" && sha256sum -c "$archive.sha256")
fi
# Refuse traversal and links before extracting. Official packages have one root.
names=$(tar -tzf "$scratch/$archive")
printf '%s\n' "$names" | grep -Eq '(^|/)\.\.(/|$)|^/' && fail 'Unsafe archive paths'
tar -tvzf "$scratch/$archive" | awk 'substr($0,1,1)!="d" && substr($0,1,1)!="-" {exit 1}' || fail 'Archive contains links or special files'
tar -xzf "$scratch/$archive" -C "$scratch"
set -- "$scratch"/pharos-core-*
[ "$#" -eq 1 ] && [ -d "$1" ] || fail 'Invalid package root'
package=$1
else
  package=$prepared
  [ -z "$(find "$package" ! -type d ! -type f -print -quit)" ] || fail 'Prepared package contains links or special files'
fi
if [ "$platform" = darwin-arm64 ]; then
  (cd "$package" && shasum -a 256 -c SHA256SUMS >/dev/null)
  for name in pharos pharos-magpie-reader; do
    codesign --verify --strict -R='anchor apple generic and certificate leaf[subject.OU] = "TN7ZDD72P2" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists' "$package/bin/$name"
  done
  [ "$(plutil -extract platform raw -o - "$package/MANIFEST.json")" = "$platform" ] || fail 'Package platform differs from host'
  version=$(plutil -extract release raw -o - "$package/MANIFEST.json")
else
  (cd "$package" && sha256sum -c SHA256SUMS >/dev/null)
  version=$(python3 -c 'import json,sys; v=json.load(open(sys.argv[1])); assert v["platform"]==sys.argv[2]; print(v["release"])' "$package/MANIFEST.json" "$platform")
  # Prove glibc/runtime compatibility before changing the active installation.
  actual=$(PHAROS_NO_UPDATE_CHECK=1 "$package/bin/pharos" --version) || fail 'CLI cannot run on this Linux host'
  [ "$actual" = "pharos $version" ] || fail 'Executable version differs from package'
fi
case $version in ''|*[!a-zA-Z0-9._+-]*) fail 'Invalid package version';; esac
[ -z "${PHAROS_INSTALL_VERSION:-}" ] || [ "$version" = "$PHAROS_INSTALL_VERSION" ] || fail 'Downloaded version differs from request'
if [ -n "$prepare" ]; then
  mv "$package" "$prepare/package"
  echo "Prepared Pharos $version in $prepare/package"
  exit 0
fi
mkdir -p "$base" "$bin"
validate_directory "$base"
validate_directory "$bin"
[ ! -L "$base/releases" ] || fail 'Releases directory must not be a symlink'
mkdir -p "$base/releases"
[ -d "$base/releases" ] && [ -O "$base/releases" ] || fail 'Releases directory must be owned'

if [ -e "$base/releases/$version" ]; then
  cmp "$package/MANIFEST.json" "$base/releases/$version/MANIFEST.json" >/dev/null || fail 'Different package already installed under this version'
else
  mv "$package" "$base/releases/$version"
fi
receipt="$base/releases/$version/INSTALLATION.json"
[ ! -d "$receipt" ] || fail 'Installation receipt path is a directory'
receipt_tmp="$base/releases/$version/.INSTALLATION.$$.json"
if [ "$platform" = darwin-arm64 ]; then
  (set -C; printf '{}' > "$receipt_tmp") || fail 'Cannot create installation receipt'
  # Empty {} is also OpenStep syntax; select a writable plist format explicitly.
  plutil -convert xml1 "$receipt_tmp"
  plutil -insert schemaVersion -integer 1 "$receipt_tmp"
  plutil -insert manager -string shell "$receipt_tmp"
  plutil -insert entrypoint -string "$base/current/bin/pharos" "$receipt_tmp"
  plutil -insert installRoot -string "$base" "$receipt_tmp"
  plutil -insert binDir -string "$bin" "$receipt_tmp"
  plutil -convert json "$receipt_tmp"
else
  python3 -c 'import json,sys; f=open(sys.argv[1],"x"); json.dump({"schemaVersion":1,"manager":"shell","entrypoint":sys.argv[2],"installRoot":sys.argv[3],"binDir":sys.argv[4]},f); f.close()' "$receipt_tmp" "$base/current/bin/pharos" "$base" "$bin"
fi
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
