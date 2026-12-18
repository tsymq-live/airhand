<p align="center"><img src="assets/icon.svg" width="80" alt="Airhand Plus"></p>

<h1 align="center">Airhand Plus</h1>

<p align="center"><b>Low-latency remote desktop</b> · QUIC + hardware codecs · up to 120 fps<br>Windows · macOS · Linux · Android · iOS · Web<br><b>English</b> · <a href="README.zh-CN.md">简体中文</a></p>

---

Airhand Plus combines **host** and **controller** in one binary. Devices connect via a self-hosted **relay server** (single-node or multi-node edge relays) using 6-digit **control codes** or signed-in accounts with bound hosts.

> [!NOTE]
> **WIP (0.6.0):** Build relay/edge nodes, clients, and `airhand-web` from the same **v13** revision (`SIGNAL_VERSION = 13`, `SESSION_VERSION = 3`). Video uses one QUIC stream per frame. [Protocol versions](docs/development.md#protocol-versions)

## Performance

- **Hardware encode/decode**: GPU encoding without B-frames (Windows Media Foundation NVENC/QSV/AMF with isolated subprocess probe & bidirectional codec fallback, macOS VideoToolbox, Linux GStreamer VA-API/NVENC, Android MediaCodec; OpenH264 software fallback) and GPU decoding (WebCodecs / MediaCodec / VideoToolbox). Rank: **AV1 > HEVC > H.264**; SIMD scaling/color conversion.
- **Zero lag buildup**: In-flight cap `≈ bitrate × (RTT + 50 ms)` skips to the latest frame on congestion; bitrate adapts per ACK from queueing delay and bandwidth.
- **Direct path & edge routing**: NAT hole-punching bypasses the relay when direct is faster/equal and fails back seamlessly; multi-node setups probe edge relays and authenticate with short-lived Ed25519 tickets.
- **QUIC + BBR & per-frame streams**: Control, audio, and video use separate queues/lanes. Lost video streams are abandoned and recovered via LTR frames (Windows H.264, NVIDIA AV1) or keyframes instead of stalling later frames.
- **Local pointer & idle efficiency**: Mirrored cursor shapes move with zero lag; static desktops send 0 frames; background tabs drop to 5 fps with a proportionally scaled bitrate cap (100 kbps min).

See [How it works → Video](docs/architecture.md#video).

## Features

- **Windows service & virtual display**: SYSTEM service controls UAC/lock/sign-in screens; bundled MttVDD handles monitor-off sessions, custom virtual displays (up to 4 tabs, `640×480`–`7680×4320`), and one-click **Privacy mode** (Windows 10 2004+ defaults to a driverless privacy screen with an optional custom image that keeps monitor layout and can optionally allow USB HID input; physical display isolation is also available; locks local input by default, optional lock-screen on exit).
- **macOS host**: ScreenCaptureKit + VideoToolbox, closed-lid clamshell virtual display on AC power, optional AWDL pause for stutter-free Wi-Fi, privacy curtain.
- **Multi-node relay, accounts & admin UI**: Single `airhand-server` binary supports `full`, `control`, and stateless `relay` modes. Embedded HTTP/HTTPS control plane (`TCP 8091`) serves the official software website at `/`, account auth (open/invite/admin-only, Google/GitHub/WeChat OAuth, email verification), host binding (optional same-account pairing-free connect), cloud device groups, guest throttling, and the emerald-green admin SPA at `/manage`.
- **Multi-session console & web console**: Tabbed React UI (`client/`), **View only** sessions (no input/clipboard/file injection), multi-screen overview, pop-out display windows, per-device synced preferences, 4-tier muteable notices, and containerized **web console** (`TCP 8090`, per-browser isolated sessions).
- **Remote app**: Choose an open window on a Windows 10 (1903+) / 11 host and control it in its own local window from the desktop or web console without streaming the desktop ([Details](docs/usage.md#remote-app)).
- **Remote terminal**: Lightweight PTY/ConPTY terminal (`claude`, `codex`, builds) running as the signed-in user from desktop or mobile, surviving 30-min drops.
- **Audio, mic, USB input & gamepads**: 48 kHz Opus system audio (RED + adaptive jitter buffer + optional A/V sync); controller microphone (`Airhand Plus Microphone` via `airhand-dock`/usbip-win2, Core Audio tap, PipeWire); virtual USB HID keyboard/mouse on Windows via `airhand-dock`/usbip-win2 with `SendInput` fallback; Xbox 360 gamepad forwarding with rumble (and mobile on-screen gamepad layouts).
- **Tools & security**: E2EE (Noise IK/XX + AES-256-GCM), TLS 1.3 cert pinning/TOFU, fixed control codes, brute-force limits, bidirectional clipboard text/screenshot/image sync & lazy file/folder transfer, system shortcuts, multi-display, auto-updates (GitHub Releases), EN/ZH UI, clean uninstall.

## Platforms

| Platform | Host | Controller | Notes |
|---|:-:|:-:|---|
| Windows 10/11 | ✅ | ✅ | System service when installed for all users |
| macOS 13+ | ✅ | ✅ | Needs Screen Recording & Accessibility permissions |
| Linux | ✅ | ✅ | X11 and [Wayland](docs/usage.md#linux) (local approval by default, optional remembered grants; RemoteDesktop portal for input); GStreamer VA-API/NVENC + OpenH264 |
| Android 7+ | ✅ | ✅ | Accessibility needed for touch injection; 1 controller session at a time |
| Android TV / Google TV | — | View only | Remote-controlled UI |
| iOS / iPadOS 17+ | View only | ✅ | Screen sharing via ReplayKit broadcast extension |
| Browser (web console) | — | ✅ | Chrome/Edge, Safari 16.4+, Firefox 130+ |

See [Known limitations](docs/limitations.md).

## How it works

```mermaid
flowchart LR
    host["Host (Win/Mac/Linux/Android/iOS)"]
    relay["Relay & Control (airhand-server · UDP 4433)"]
    edge["Edge Relays (--mode relay · UDP 4433)"]
    ctrl["Controller (Desktop/Web/Android/iOS)"]
    dash["Homepage, Account API & Admin UI (TCP 8091)"]
    host <-->|"QUIC"| relay
    relay <-->|"QUIC"| ctrl
    host <-. "QUIC + Ed25519 ticket" .-> edge
    edge <-. "QUIC + Ed25519 ticket" .-> ctrl
    edge -. "WSS" .- dash
    ctrl <-->|"Account/OAuth"| dash
    host -. "direct QUIC" .- ctrl
```

Both ends connect outbound to the server (no public IP or open client ports needed). The server registers fixed control codes, brokers E2EE handshakes, and forwards ciphertext (or issues Ed25519 tickets to stateless edge nodes); once started, peers punch a direct QUIC path whenever possible. See [How it works](docs/architecture.md).

## Quick start

Prerequisites: Docker host with **UDP 4433** (and **TCP 8091** for website/accounts/admin) open; Rust, Node.js 22.18+, and CMake to build clients ([Requirements](docs/building.md#requirements)).

### 1. Deploy the relay server

```bash
git clone https://github.com/tsymq-live/airhand.git && cd airhand
docker compose up -d
docker compose logs airhand-plus | grep fingerprint
```

Keep `data/` (holds TLS cert and `airhand.db`). Open `https://<server>:8091` (or `http://`) for the official website, and `/manage` (`/manage/setup`) to create the initial admin user. Configure `AIRHAND_MODE=full|control|relay` as needed; see [Deployment](docs/deploy.md#relay-server).

### 2. Build the client

```bash
cd client && npm install
export AIRHAND_SERVER=relay.example.com:4433 AIRHAND_SERVER_FP=<sha256-fp> # PowerShell: $env:AIRHAND_SERVER=...
npm run tauri build
```

Outputs under `client/src-tauri/target/release/bundle/`: Windows `nsis/AirhandPlus_<ver>_x64-setup.exe`, macOS `macos/Airhand Plus.app` & `dmg/`, Linux `deb/`. Leave `AIRHAND_SERVER_FP` empty for TOFU, or edit [`config.toml`](docs/usage.md#configuration-file). For Android, see [Building → Android](docs/building.md#android-apk).

### 3. Connect

1. Install Airhand Plus on both machines (side-by-side safe with original Airhand). Windows all-users install enables lock-screen/UAC control.
2. Read the host's 6-digit **control code** from the tray/menu bar.
3. Choose **Open console** on the controller, enter the control code (choose **Control** or **View only**) and (on first connection, unless bound to the same account) the 6-digit **pairing code**. See [Usage](docs/usage.md).

### Without installing a client: the web console

```bash
cd web && AIRHAND_SERVER=relay.example.com:4433 AIRHAND_SERVER_FP=<fp> docker compose up -d
```

Open `http://localhost:8090` locally or `https://<host>:8090` remotely. See [Deployment → Web console](docs/deploy.md#web-console-docker).

## Documentation

| Document | Contents |
|---|---|
| [Usage](docs/usage.md) | Host/console usage, Windows install/VDD, `config.toml`, uninstall, peripherals, terminal |
| [Deployment](docs/deploy.md) | Relay env vars (`UDP 4433`, `TCP 8091`), web console (`TCP 8090`), Docker images |
| [Android](docs/android.md) | Phone/tablet/TV usage, gestures, game keys, screen sharing, storage |
| [iOS](docs/ios.md) | iPhone/iPad usage, broadcast extension, Xcode build & testing |
| [Building](docs/building.md) | Per-OS dependencies, build flags, signing, server/admin builds |
| [How it works](docs/architecture.md) | Protocol, direct path, frame streams, Windows service, virtual display, A/V, files |
| [Security](docs/security.md) | TLS pinning, rate limits, Noise/AES-256-GCM, account isolation, privacy mode |
| [Known limitations](docs/limitations.md) | Platform caveats |
| [Development](docs/development.md) | Test suites, debugging, protocol contracts, conventions |

## Security notes

- **Transport & E2EE**: All QUIC/HTTPS links use TLS 1.3 with cert pinning (or TOFU if unpinned). Session media, input, clipboard, and terminals are E2EE (Noise + AES-256-GCM); relay/edge nodes only see metadata and ciphertext (note: web console terminates E2EE).
- **Pairing & privileges**: Anonymous control codes never grant access alone — first-time peers require the host's out-of-band pairing code (paused after 5 wrong guesses) unless both are bound to the same account with pairing-free access enabled. Windows SYSTEM service grants admin control; hosts always see active controllers and can kick or rotate codes. See [Security](docs/security.md).

## Contributing

| Directory | Contents |
|---|---|
| `crates/` | `airhand-proto` (wire types), `airhand-link` (QUIC/E2EE/host/controller/console), `airhand-mobile` (mobile core), `airhand-dock` (USB/IP gamepad & mic) |
| `server/` | Relay & control-plane server (`full`/`control`/`relay`) |
| `admin/` | Embedded React homepage (`/`) & account/admin SPA (`/manage`, served on TCP 8091) |
| `web/` | Web console server |
| `client/` | Desktop Tauri (Rust) + React UI |
| `android/` | Android Kotlin/Compose app + JNI wrapper |
| `ios/` | iOS/iPadOS SwiftUI/UIKit app + broadcast extension + C ABI |

See [Development](docs/development.md) for test commands and conventions.

## License

[MIT](LICENSE)
