# sourced by build scripts. Version = [workspace.package] version in root Cargo.toml.
# shellcheck shell=bash
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="$(awk -F'"' '/^\[workspace.package\]/{f=1;next} /^\[/{f=0} f&&/^version *=/{print $2;exit}' "$ROOT/Cargo.toml")"
[ -n "$VERSION" ] || { echo "version not found" >&2; exit 1; }
DIST="$ROOT/dist"; mkdir -p "$DIST"
# Remap build-host paths (home, cargo registry, rustc sysroot) so panic messages in the binary carry none.
build_release() {
  local sys; sys="$(rustc --print sysroot)"
  (cd "$ROOT" && RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$ROOT=/src --remap-path-prefix=$sys=/rust" \
    nice -n 19 cargo build --offline --release -p commroom)
}
# Append/replace sha256 line for $1 (file in $DIST) in SHA256SUMS.
sums() { (cd "$DIST" && { grep -v " $1\$" SHA256SUMS 2>/dev/null || true; sha256sum "$1"; } > SHA256SUMS.tmp && mv SHA256SUMS.tmp SHA256SUMS); }
