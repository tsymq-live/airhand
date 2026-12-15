# Building

[← Back to README](../README.md) · [简体中文](building.zh-CN.md)

Clients bake in the **relay address and cert fingerprint** as defaults; [deploy the relay](deploy.md#relay-server) first.

## Desktop client

### Requirements

| System | Needs |
|---|---|
| All | Stable Rust (edition 2024), Node.js 22.18+, CMake (for libopus) |
| Windows | Windows 10/11 (installer fetches WebView2 if absent) |
| macOS | macOS 13+, Xcode CLI tools with macOS 14.2+ SDK (`xcode-select --install`), CMake (`brew install cmake`) |
| Linux | Tauri/GTK, PulseAudio, PipeWire, and GStreamer dev libs & plugins: |

```bash
sudo apt install build-essential cmake pkg-config libssl-dev libwebkit2gtk-4.1-dev \
  libayatana-appindicator3-dev librsvg2-dev libxdo-dev libpulse-dev libpipewire-0.3-dev \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav
```

For hosting under Wayland at runtime, also install `pipewire`, `gstreamer1.0-pipewire`, `xdg-desktop-portal`, and a desktop portal backend (`xdg-desktop-portal-gnome`, `xdg-desktop-portal-kde`, etc.).

### Server address and certificate fingerprint

Set `AIRHAND_SERVER` (default `127.0.0.1:4433`) and `AIRHAND_SERVER_FP` (64 hex digits, `:`/spaces allowed; malformed fails build) at build time, or edit `client/src-tauri/src/config.rs`. Runtime `server` / `server_fp` in `config.toml` override these ([Configuration file](usage.md#configuration-file)).

> [!NOTE]
> Empty `AIRHAND_SERVER_FP` enables trust-on-first-use (`[server_trust]` in `config.toml`). Pin a fingerprint for releases.

### Updates

Set `AIRHAND_UPDATE_REPO=owner/repo` at build time (used by `.github/workflows/release.yml`; unset disables auto-updates so custom builds don't replace themselves from upstream releases). Malformed values fail desktop/Android builds. Android updates require consistent signing keys.

### Build

```bash
cd client && npm install
export AIRHAND_SERVER=relay.example.com:4433 AIRHAND_SERVER_FP=<fp>   # PowerShell: $env:...
npm run tauri build
```

Artifacts in `client/src-tauri/target/release/`:
- Windows: `bundle/nsis/AirhandPlus_<ver>_x64-setup.exe`
- macOS: `bundle/macos/Airhand Plus.app` (~8 MB), `bundle/dmg/AirhandPlus_<ver>_<arch>.dmg`
- Linux: `airhand-plus` (~10 MB), `bundle/deb/AirhandPlus_<ver>_amd64.deb`

### Windows notes

- Installer requires administrator rights (`perMachine`), installs the system service and bundled drivers by default without confirmation prompts, and displays the installation result summary ([Windows installation](usage.md#windows-installation); `client/src-tauri/windows/hooks.nsh`).
- Bundles MttVDD (`client/src-tauri/windows/vdd/`, keep unmodified for signature) and usbip-win2 minimal drivers (`client/src-tauri/windows/usbip/`, offline bundled; see [Virtual display](usage.md#virtual-display), [Gamepads](usage.md#gamepads)).
- Release `.exe` requires installation; CRT is statically linked (no VC++ redist needed); Media Foundation is delay-loaded (Windows N falls back to software encode).

### macOS notes

- `--bundles app` builds `.app` only for the host arch. Uses Hardened Runtime (`client/src-tauri/Entitlements.plist`, incl. `com.apple.security.device.audio-input`).
- Local builds default to ad-hoc signing (`signingIdentity: "-"` in `client/src-tauri/tauri.macos.conf.json`), which changes `cdhash` on every rebuild and causes TCC to re-prompt; set `APPLE_SIGNING_IDENTITY` (or `signingIdentity`) for local persistent permissions.
- The release workflow ([`.github/workflows/release.yml`](../.github/workflows/release.yml) + [`.github/scripts/macos-signing.sh`](../.github/scripts/macos-signing.sh)) selects among three signing modes via GitHub Secrets:
  1. **Apple Developer ID + Notarization** (highest priority): set `APPLE_CERTIFICATE` (base64 `.p12`) and `APPLE_CERTIFICATE_PASSWORD` (optionally `APPLE_SIGNING_IDENTITY`, `APPLE_TEAM_ID`; auto-detected from the `Developer ID Application` cert and passed as `AIRHAND_APPLE_TEAM_ID` to the AWDL helper). When App Store Connect API Key secrets (`APPLE_API_KEY`, `APPLE_API_ISSUER`, `APPLE_API_PRIVATE_KEY`) or Apple ID credentials (`APPLE_ID`, `APPLE_PASSWORD`) are also set, `.app` and `.dmg` are notarized and stapled so users can open them without `xattr` and keep permissions across updates.
  2. **Fixed self-signed Code Signing certificate** (free, preserves TCC permissions across updates): set `MACOS_CERTIFICATE` and `MACOS_CERTIFICATE_PASSWORD`. Generate a long-lived certificate once (20 years by default), back up the `.p12` and password offline (**never commit `.p12` to git**; losing or rotating it forces one round of re-grants), and upload the secrets as printed:
     ```bash
     MACOS_CERTIFICATE_PASSWORD='<strong-password>' bash .github/scripts/macos-signing.sh new ~/airhand-macos-signing.p12
     ```
     Every release then shares the same designated requirement (`identifier "app.airhandplus.client" and certificate root = H"..."`), so Screen Recording, Accessibility, and Microphone permissions survive both in-app updates and manual `.dmg` upgrades. Manual browser `.dmg` installs still need `xattr -dr com.apple.quarantine "/Applications/Airhand Plus.app"` once (in-app updates carry no quarantine attribute).
  3. **Ad-hoc fallback**: when neither secret pair is configured, CI builds with `-`, manual installs require `xattr -dr com.apple.quarantine "/Applications/Airhand Plus.app"`, and every update resets TCC grants.
- **Migrating from an older ad-hoc build**: switching to a certificate changes the designated requirement once, requiring one final re-grant. In-app auto-updates reset stale entries automatically (`tccutil reset All app.airhandplus.client`); if upgrading manually via `.dmg` leaves toggles appearing ON without working, run `tccutil reset All app.airhandplus.client` (or remove the stale entry with `-` in System Settings → Privacy & Security) and re-grant once.

## Android (APK)

Needs JDK 17+, Android SDK 35, NDK 27, Rust Android targets, `cargo-ndk`, and `client/node_modules` (for xterm.js):

```bash
sdkmanager "platforms;android-35" "build-tools;36.0.0" "ndk;27.2.12479018"
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-ndk
(cd client && npm ci --omit=dev --ignore-scripts)
cd android
export AIRHAND_SERVER=relay.example.com:4433 AIRHAND_SERVER_FP=<fp>
./gradlew assembleRelease   # or assembleDebug (.debug suffix); -Pairhand.abis=arm64-v8a for single ABI
```

Output: `android/app/build/outputs/apk/release/AirhandPlus-<ver>-release.apk` (~12 MB). Set `ANDROID_HOME` (or `sdk.dir` in `local.properties`). Sign releases consistently with `AIRHAND_KEYSTORE`, `AIRHAND_KEYSTORE_PASSWORD`, `AIRHAND_KEY_ALIAS`, `AIRHAND_KEY_PASSWORD` (defaults to debug key).

## Relay server & admin dashboard (`server/` + `admin/`)

```bash
(cd admin && npm ci && npm run build)
cargo build --release -p airhand-server
```

`airhand-server` serves assets from `AIRHAND_HTTP_ROOT` or probes `./admin`, `/usr/share/airhand/admin`, and `admin/dist`. Root `Dockerfile` bundles `admin/dist` and exposes `4433/udp` and `8091/tcp`.
