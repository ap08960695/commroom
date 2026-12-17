#!/usr/bin/env bash
# AppImage via a pre-downloaded appimagetool (checksum verified, run extracted, no network). Unsigned.
# Env: APPIMAGETOOL (default tools-dl/appimagetool/appimagetool-x86_64.AppImage under the repo root).
. "$(dirname "$0")/common.sh"
TOOL="${APPIMAGETOOL:-$ROOT/tools-dl/appimagetool/appimagetool-x86_64.AppImage}"
WANT=e8c1169c4af66c3184d7ee110713d4be04befe671fa358e2c1591ee840553b03
[ -f "$TOOL" ] || { echo "appimagetool not found: $TOOL" >&2; exit 1; }
[ "$(sha256sum "$TOOL" | cut -d' ' -f1)" = "$WANT" ] || { echo "appimagetool checksum mismatch" >&2; exit 1; }
build_release
OUT="commroom_${VERSION}_x86_64.AppImage"
STAGE="$(mktemp -d)"; trap 'rm -rf "$STAGE"' EXIT
APPDIR="$STAGE/Commroom.AppDir"
install -Dm755 "$ROOT/target/release/commroom" "$APPDIR/usr/bin/commroom"
install -Dm644 "$ROOT/packaging/commroom.desktop" "$APPDIR/usr/share/applications/commroom.desktop"
install -Dm644 "$ROOT/packaging/commroom.desktop" "$APPDIR/commroom.desktop"
(cd "$ROOT/assets/icon/desktop/hicolor" && find . -name commroom.png | while read -r f; do install -Dm644 "$f" "$APPDIR/usr/share/icons/hicolor/$f"; done)
install -Dm644 "$ROOT/assets/icon/desktop/commroom-256.png" "$APPDIR/commroom.png"
ln -s commroom.png "$APPDIR/.DirIcon"
install -Dm644 "$ROOT/LICENSE" "$APPDIR/usr/share/doc/commroom/copyright"
install -Dm644 "$ROOT/THIRD_PARTY_NOTICES.md" "$APPDIR/usr/share/doc/commroom/THIRD_PARTY_NOTICES.md"
ln -s usr/bin/commroom "$APPDIR/AppRun"
rm -f "$DIST/$OUT"
cp "$TOOL" "$STAGE/appimagetool" && chmod 755 "$STAGE/appimagetool"   # the download is not executable; use a private copy
ARCH=x86_64 "$STAGE/appimagetool" --appimage-extract-and-run --no-appstream "$APPDIR" "$DIST/$OUT"
chmod 755 "$DIST/$OUT"
sums "$OUT"
echo "$DIST/$OUT"
