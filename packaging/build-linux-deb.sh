#!/usr/bin/env bash
# Plain dpkg-deb package (no cargo-deb). Unsigned. Offline.
# Depends come from `ldd target/release/commroom` (libc, libm, libgcc_s only) plus the libraries eframe
# dlopen()s at run time (GL, xkbcommon; X11/Wayland are Recommends so either session type works).
# xdg-utils: sign-in opens the system browser with xdg-open.
# Env: MAINTAINER, ARCH (default dpkg arch).
. "$(dirname "$0")/common.sh"
ARCH="${ARCH:-$(dpkg --print-architecture)}"
MAINTAINER="${MAINTAINER:-ap08960695 <noreply@users.noreply.github.com>}"
build_release
PKG="commroom_${VERSION}_${ARCH}"
STAGE="$(mktemp -d)"; trap 'rm -rf "$STAGE"' EXIT
chmod 755 "$STAGE"
install -Dm755 "$ROOT/target/release/commroom" "$STAGE/usr/bin/commroom"
install -Dm644 "$ROOT/packaging/commroom.desktop" "$STAGE/usr/share/applications/commroom.desktop"
(cd "$ROOT/assets/icon/desktop/hicolor" && find . -name commroom.png | while read -r f; do install -Dm644 "$f" "$STAGE/usr/share/icons/hicolor/$f"; done)
install -Dm644 "$ROOT/LICENSE" "$STAGE/usr/share/doc/commroom/copyright"
install -Dm644 "$ROOT/THIRD_PARTY_NOTICES.md" "$STAGE/usr/share/doc/commroom/THIRD_PARTY_NOTICES.md"
SIZE=$(du -sk "$STAGE/usr" | cut -f1)
install -Dm644 /dev/stdin "$STAGE/DEBIAN/control" <<C
Package: commroom
Version: $VERSION
Architecture: $ARCH
Maintainer: $MAINTAINER
Installed-Size: $SIZE
Depends: libc6, libgcc-s1, libgl1, libxkbcommon0
Recommends: xdg-utils, libwayland-client0, libx11-6, libxcursor1, libxrandr2, libxi6
Section: net
Priority: optional
Description: Commroom desktop
 One-window shell for rooms, bots and supervised jobs.
C
dpkg-deb --root-owner-group --build "$STAGE" "$DIST/$PKG.deb"
sums "$PKG.deb"
echo "$DIST/$PKG.deb"
