#!/usr/bin/env bash
# Hand-assembled Commroom.app + hdiutil dmg. Run ON macOS. Unsigned, not notarised
# (first launch: right-click > Open). Offline. Native arch of the build host.
. "$(dirname "$0")/common.sh"
[ "$(uname -s)" = Darwin ] || { echo "run on macOS" >&2; exit 1; }
BUNDLE_ID="${BUNDLE_ID:-io.github.ap08960695.commroom}"
build_release
ARCH="$(uname -m)"; [ "$ARCH" = arm64 ] || ARCH=x86_64
OUT="commroom_${VERSION}_macos_${ARCH}.dmg"
STAGE="$(mktemp -d)"; trap 'rm -rf "$STAGE"' EXIT
APP="$STAGE/Commroom.app/Contents"
mkdir -p "$APP/MacOS" "$APP/Resources"
cp "$ROOT/target/release/commroom" "$APP/MacOS/Commroom"
cp "$ROOT/assets/icon/desktop/commroom.icns" "$APP/Resources/Commroom.icns"   # shipped icon, nothing generated
cat > "$APP/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Commroom</string>
<key>CFBundleDisplayName</key><string>Commroom</string>
<key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
<key>CFBundleExecutable</key><string>Commroom</string>
<key>CFBundleVersion</key><string>$VERSION</string>
<key>CFBundleShortVersionString</key><string>$VERSION</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSMinimumSystemVersion</key><string>11.0</string>
<key>CFBundleIconFile</key><string>Commroom</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSLocalNetworkUsageDescription</key><string>Commroom connects to your gateway on your private network.</string>
<key>NSHumanReadableCopyright</key><string>Copyright ap08960695. Apache-2.0.</string>
</dict></plist>
P
# Stable identity keeps macOS privacy grants (Local Network, keychain) across builds. COMMROOM_SIGN_KEYCHAIN = a keychain
# holding the identity COMMROOM_SIGN_ID (name or hash); without them the bundle gets an ad-hoc signature (grants reset every build).
if [ -n "${COMMROOM_SIGN_KEYCHAIN:-}" ]; then
  security unlock-keychain -p "$(cat "${COMMROOM_SIGN_PASSFILE:?}")" "$COMMROOM_SIGN_KEYCHAIN"
  codesign --force --deep --sign "${COMMROOM_SIGN_ID:?}" --keychain "$COMMROOM_SIGN_KEYCHAIN" --identifier "$BUNDLE_ID" "$STAGE/Commroom.app"
else
  codesign --force --sign - --identifier "$BUNDLE_ID" "$STAGE/Commroom.app" || echo "note: ad-hoc codesign failed"
fi
codesign -dr - "$STAGE/Commroom.app" 2>&1 | tail -1 || true
ln -s /Applications "$STAGE/Applications"
rm -f "$DIST/$OUT"
hdiutil create -volname "Commroom $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$DIST/$OUT"
(cd "$DIST" && { grep -v " $OUT\$" SHA256SUMS 2>/dev/null || true; shasum -a 256 "$OUT"; } > SHA256SUMS.tmp && mv SHA256SUMS.tmp SHA256SUMS)
echo "$DIST/$OUT"
