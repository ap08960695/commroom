#!/usr/bin/env bash
# User-local Linux install with one-step rollback (L6). No root, no network.
#   install-linux.sh BINARY VERSION   install BINARY as VERSION and make it current; the old current becomes previous
#   install-linux.sh --rollback        swap current and previous
#   install-linux.sh --status          print current and previous
# Layout (PREFIX defaults to ~/.local):
#   $PREFIX/opt/commroom/<version>/commroom   one folder per version; only current and previous are kept
#   $PREFIX/opt/commroom/{current,previous}   symlinks to version folders
#   $PREFIX/bin/commroom                      symlink to current/commroom
#   $PREFIX/share/applications/commroom.desktop and hicolor icons (when run from a source checkout)
# The .deb is the system-wide way; dpkg keeps one version only, so rollback there = install the older .deb.
set -euo pipefail
PREFIX="${PREFIX:-$HOME/.local}"
OPT="$PREFIX/opt/commroom"
HERE="$(cd "$(dirname "$0")" && pwd)"
ver_of() { [ -L "$OPT/$1" ] && basename "$(readlink "$OPT/$1")" || true; }
relink() { ln -sfn "$2" "$OPT/$1.tmp" && mv -Tf "$OPT/$1.tmp" "$OPT/$1"; }   # atomic replace of a symlink

case "${1:-}" in
  --status) echo "current:  $(ver_of current)"; echo "previous: $(ver_of previous)"; exit 0 ;;
  --rollback)
    cur="$(ver_of current)"; prev="$(ver_of previous)"
    [ -n "$prev" ] && [ -x "$OPT/$prev/commroom" ] || { echo "no previous version to roll back to" >&2; exit 1; }
    relink current "$prev"; relink previous "$cur"
    echo "current: $prev (previous: $cur)"; exit 0 ;;
  ""|-*) sed -n '2,10p' "$0" >&2; exit 2 ;;
esac

BIN="$1"; VER="${2:?version required}"
[[ "$VER" =~ ^[0-9A-Za-z][0-9A-Za-z._+-]*$ ]] && [ "$VER" != current ] && [ "$VER" != previous ] || { echo "bad version: $VER" >&2; exit 2; }
[ -f "$BIN" ] || { echo "binary not found: $BIN" >&2; exit 1; }
mkdir -p "$OPT" "$PREFIX/bin"
cur="$(ver_of current)"
install -Dm755 "$BIN" "$OPT/$VER/commroom.new" && mv -f "$OPT/$VER/commroom.new" "$OPT/$VER/commroom"
if [ -n "$cur" ] && [ "$cur" != "$VER" ]; then relink previous "$cur"; fi
relink current "$VER"
ln -sfn "$OPT/current/commroom" "$PREFIX/bin/commroom"
# Drop version folders that are neither current nor previous.
keep_prev="$(ver_of previous)"
for d in "$OPT"/*/; do
  v="$(basename "$d")"
  [ -L "${d%/}" ] || [ "$v" = "$VER" ] || [ "$v" = "$keep_prev" ] || rm -rf -- "${OPT:?}/$v"
done
# Desktop entry and icons, only when the source tree is next to this script.
if [ -f "$HERE/commroom.desktop" ]; then
  sed "s|^Exec=.*|Exec=$PREFIX/bin/commroom|" "$HERE/commroom.desktop" | install -Dm644 /dev/stdin "$PREFIX/share/applications/commroom.desktop"
  ICONS="$HERE/../assets/icon/desktop/hicolor"
  [ -d "$ICONS" ] && (cd "$ICONS" && find . -name commroom.png | while read -r f; do install -Dm644 "$f" "$PREFIX/share/icons/hicolor/$f"; done)
fi
echo "current: $VER${keep_prev:+ (previous: $keep_prev)}"
