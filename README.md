# Commroom

Commroom is a desktop app (Rust, egui) for working with supervised bots through a Commroom gateway.
Left: rooms and bots with readable role labels. Centre: the conversation. Right: jobs and results.
Default language is English.

Status: v1.0.0. Tested against an in-process fake gateway and signed in to a real gateway (read-only page checks). See `RELEASE-NOTES-v1.0.0.md` for what is and is not verified and `docs/PARITY.md` for feature status.

## Run
- Linux: install `dist/commroom_1.0.0_amd64.deb` (`sudo apt install ./commroom_1.0.0_amd64.deb`)
  (`chmod +x` it first). Needs OpenGL and xkbcommon libraries, and `xdg-utils` to open the sign-in page.
- macOS (Apple silicon): open the `.dmg`, drag Commroom to Applications. The app uses a self-made signing certificate and is not notarised:
  the first time, right-click the app and choose **Open**.
- `commroom --demo` runs offline with sample data.

First start shows Settings: enter your gateway address (https only; plain http only for this computer), press
**Sign in**, finish in your browser. The sign-in is stored in the OS keychain / secret service (via `commroom-secrets`) and reused;
without a usable keychain it falls back to a private file (0600) in the config folder.

### Gateway with a private CA
If sign-in says "The gateway's certificate is not trusted", the gateway uses a certificate from your organisation's own CA.
Ask the gateway administrator for the CA certificate as a PEM text file (it starts with `-----BEGIN CERTIFICATE-----`;
one file may hold several). Save it somewhere on this computer, then in Settings type its path into **Extra CA certificate
(PEM file)** and press **Sign in**. The app checks that the file is readable and holds a certificate, and saves the path
(not the file) in its settings. The CA is added to the normal public roots; the gateway's certificate and name are still
checked, and plain http is still only accepted for this computer. Clear the field to go back to public roots only.

## Build
```
cargo build --offline --release -p commroom
cargo test --offline --lib --tests
packaging/build-linux-deb.sh        # .deb in dist/
packaging/build-appimage.sh         # needs appimagetool (checksum checked)
packaging/build-mac-dmg.sh          # run on macOS
```
Each script writes `dist/SHA256SUMS`. To see the real window with data and no gateway of your own:
`cargo run --offline -p commroom-ui --example dev_gateway -- --scenario approval` (developer tool: an in-process fake gateway, demo data only;
other scenarios: `plain`, `question`, `goal`, `inbox`, `attach --attach <file>`; `--light`, `--size WxH`). Screens: `docs/screens/`. Layout: `commroom-core` (protocol, sign-in, live connection, `testutil` fake gateway),
`commroom-secrets` (credential storage), `commroom-ui` (screens), `commroom` (binary). Wire protocol notes: `API.md`.

## Licence
Apache-2.0, see `LICENSE`. Dependencies: `THIRD_PARTY_NOTICES.md`. Publisher: ap08960695.

## Verified and not verified
- Verified: unit and end-to-end tests (`cargo test --offline --lib --tests`) against an in-process fake gateway; the real window under `xvfb-run`; pairing-code sign-in and every page loading read-only against a real gateway on Linux; `.deb`, AppImage and signed `.dmg` built and installed.
- Not verified: page write actions against a real gateway; a real OS keychain on every platform; the OS notification popup; Thai IME and screen readers; Windows.
