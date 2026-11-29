# Source before xcodebuild/simctl/xcodegen on this MacBook Pro.
# Do NOT run sudo xcode-select; CLT is the default select path.
export DEVELOPER_DIR="${DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}"

# Resolve apps/ios even when sourced from zsh (BASH_SOURCE is bash-only).
_env_src="${BASH_SOURCE[0]-}"
if [[ -z "$_env_src" ]]; then
  _env_src="${(%):-%x}"
fi
_IOS_ROOT="$(cd "$(dirname "$_env_src")/.." && pwd)"
unset _env_src
export PATH="$_IOS_ROOT/tools/xcodegen/bin:$PATH"
