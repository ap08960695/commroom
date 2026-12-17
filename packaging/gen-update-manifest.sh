#!/usr/bin/env bash
# Write dist/commroom-update.json (the in-app updater manifest, format in crates/commroom-ui/src/update.rs)
# from dist/SHA256SUMS for the current version. Upload it next to the packages; asset URLs are relative.
# Env: NOTES (short text shown on hover).
. "$(dirname "$0")/common.sh"
[ -f "$DIST/SHA256SUMS" ] || { echo "no $DIST/SHA256SUMS: build packages first" >&2; exit 1; }
python3 -I - "$DIST/SHA256SUMS" "$VERSION" "${NOTES:-}" > "$DIST/commroom-update.json" <<'P'
import json, re, sys
sums, ver, notes = sys.argv[1:4]
keys = [(r"_amd64\.deb$", "linux-x86_64"), (r"_arm64\.deb$", "linux-aarch64"),
        (r"_macos_arm64\.dmg$", "macos-aarch64"), (r"_macos_x86_64\.dmg$", "macos-x86_64")]
# No windows-x86_64 entry: the app cannot save to Downloads or open an installer on Windows yet,
# and update.rs refuses Windows assets. Add it back together with Windows support there.
assets = {}
for line in open(sums):
    sha, name = line.split()[:2]
    name = name.lstrip("*")
    if not name.startswith(f"commroom_{ver}_"): continue
    for pat, key in keys:
        if re.search(pat, name): assets[key] = {"url": name, "sha256": sha}
if not assets: sys.exit(f"no packages for {ver} in SHA256SUMS")
print(json.dumps({"version": ver, "notes": notes, "assets": assets}, indent=2))
P
echo "$DIST/commroom-update.json"
