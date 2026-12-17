#!/usr/bin/env bash
# Self-check for install-linux.sh in a temp PREFIX: install 3 versions, roll back, roll forward.
set -euo pipefail
S="$(cd "$(dirname "$0")" && pwd)/install-linux.sh"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
export PREFIX="$T/p"
for v in 1.0.0 1.1.0 1.2.0; do printf '#!/bin/sh\necho %s\n' "$v" > "$T/bin-$v"; done
run() { "$PREFIX/bin/commroom"; }
fail() { echo "FAIL: $*" >&2; exit 1; }
bash "$S" "$T/bin-1.0.0" 1.0.0 >/dev/null; [ "$(run)" = 1.0.0 ] || fail first
bash "$S" --rollback >/dev/null 2>&1 && fail "rollback with no previous"
bash "$S" "$T/bin-1.1.0" 1.1.0 >/dev/null; [ "$(run)" = 1.1.0 ] || fail second
bash "$S" "$T/bin-1.2.0" 1.2.0 >/dev/null; [ "$(run)" = 1.2.0 ] || fail third
[ -d "$PREFIX/opt/commroom/1.0.0" ] && fail "old folder kept"
[ -d "$PREFIX/opt/commroom/1.1.0" ] || fail "previous folder gone"
bash "$S" --rollback >/dev/null; [ "$(run)" = 1.1.0 ] || fail rollback
bash "$S" --rollback >/dev/null; [ "$(run)" = 1.2.0 ] || fail "roll forward"
bash "$S" "$T/bin-1.2.0" 1.2.0 >/dev/null; [ "$(bash "$S" --status | tail -1)" = "previous: 1.1.0" ] || fail "reinstall same version kept previous"
for bad in ../x . .. .x -x current; do bash "$S" "$T/bin-1.0.0" "$bad" >/dev/null 2>&1 && fail "bad version accepted: $bad"; done
[ "$(run)" = 1.2.0 ] || fail "bad version changed current"
grep -q "^Exec=$PREFIX/bin/commroom\$" "$PREFIX/share/applications/commroom.desktop" || fail desktop
echo "install-linux.sh: ok"
