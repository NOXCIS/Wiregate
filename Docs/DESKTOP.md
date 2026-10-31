# WireGate Desktop

WireGate ships a native desktop client built from the same `wiregate-ui` crate as
the browser dashboard. It talks to a running WireGate server over HTTPS; it does
not embed Docker, WireGuard, or privileged host helpers.

## Platforms and artifacts

| Platform | Formats | Native WebView |
|----------|---------|----------------|
| macOS | `.app`, `.dmg` | WKWebView |
| Linux | `.deb`, `.AppImage` | WebKitGTK 4.1 |
| Windows | `.msi`, NSIS `-setup.exe` | WebView2 |

Installers are unsigned development artifacts unless a release pipeline adds
platform signing. macOS Gatekeeper and Windows SmartScreen will warn on unsigned
builds. Production releases should sign and notarize with the project's Apple
Developer ID and an Authenticode certificate.

## Building locally

Prerequisites:

- Rust 1.90 or newer (`rustup`)
- Dioxus CLI `0.7.10`: `cargo install dioxus-cli --version 0.7.10 --locked`
- Linux only: GTK 3 and WebKitGTK 4.1 development packages, `patchelf`,
  `librsvg2-dev`, and `libayatana-appindicator3-dev`

Build the native formats for the host:

```bash
bash scripts/build-desktop-installer.sh
```

Choose formats explicitly when needed:

```bash
bash scripts/build-desktop-installer.sh --types "deb,appimage"
bash scripts/build-desktop-installer.sh --types "macos,dmg" --debug
```

Artifacts land in `Src/rust/dist/desktop/` with product-style names such as
`WireGate.app`, `WireGate_3.0.0_aarch64.dmg`, and `WireGate_3.0.0_amd64.deb`.
The bundled application also contains `LICENSE` and `NOTICE` under its resources
directory, and the About screen reports the GPL-3.0-or-later license.

## Desktop behavior

- Profiles store server URL, display name, and optional pinned TLS certificate.
  Credentials are kept in the operating-system keyring.
- First contact uses trust-on-first-use: the certificate fingerprint is shown
  for confirmation and can be pinned per profile.
- The native client uses a cookie jar and CSRF header, matching the browser
  contract. API keys cannot be used for desktop sign-in.
- File exports use native save dialogs; the web build uses Blob downloads.
- Notifications and clipboard access go through the platform service layer, so
  the shared UI does not branch on `wasm32` throughout components.

## Release CI

`.github/workflows/desktop-installers.yml` builds on native GitHub runners:

- macOS 14 arm64 and macOS 13 x86_64
- Ubuntu 24.04 x86_64
- Windows 2022 x86_64

Every job runs `scripts/build-desktop-installer.sh`, uploads the installers, and
the release job attaches them plus `SHA256SUMS` to a GitHub release when a `v*`
tag is pushed. Linux `.deb` packaging is also available as the manual
`package:desktop:linux` GitLab job, which uses
`docker/Dockerfile.desktop-builder` and publishes a checksummed artifact.

## Web client

`bash scripts/build-web.sh` runs `dx build --platform web --package wiregate-web
--release` and publishes the output to `Src/static/app/dist` (and
`Src/rust/dist/web`). The Rust server serves that directory and falls back to
`index.html` for client-side routes. The Dockerfile builds the same bundle in its
`web-builder` stage, so the runtime image never needs Node.
