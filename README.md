<p align="center"><img src="assets/icon.svg" width="96" alt="Airhand Plus"></p>

<h1 align="center">Airhand Plus</h1>

<p align="center"><b>High-performance, low-latency remote desktop</b><br>QUIC transport · hardware encoding and decoding · up to 120 fps<br>Windows · macOS · Linux · Android · iOS · browser</p>

<p align="center"><b>English</b> · <a href="README.zh-CN.md">简体中文</a></p>

---

Airhand Plus is a **high-performance, low-latency** remote desktop: the screen is encoded on the GPU (AV1 / HEVC / H.264) at up to 120 fps and sent over QUIC; when the network slows down it skips to the latest frame instead of letting lag pile up; and the mouse pointer is drawn locally, so it moves without delay.

The same program is both the **host** (the device being controlled) and the **controller** (the device you control it from). The two sides meet through a **relay server** that you deploy yourself (single-node or multi-node edge relays). It's small, and Docker Compose deploys it with one command. Enter the other side's 6-digit **control code** to connect, or sign into an account to connect directly to your bound hosts.

> [!NOTE]
> **Work in progress (0.4.1).** Build the relay / edge nodes, clients and web service from the same **v12** revision (`SIGNAL_VERSION = 12`, `SESSION_VERSION = 2`); earlier builds cannot be mixed. Video uses one QUIC stream per frame. [Protocol versions](docs/development.md#protocol-versions)

## Performance

Every stage from capture to display is built for low latency:

- **Hardware encoding and decoding**: the host encodes on the GPU (Windows Media Foundation NVENC / Quick Sync / AMF, macOS VideoToolbox, Linux GStreamer VA-API / NVENC, Android MediaCodec) in low-latency mode without B-frames; on Windows, hardware encoders are probed in an isolated subprocess (preventing unstable GPU drivers from crashing the host) with automatic bidirectional codec fallback between host and controller; the controller decodes on the GPU (WebCodecs / MediaCodec). Measured with a 4K screen streamed at 1080p, hardware AV1 encoding takes about 7 ms per frame (RTX graphics card)
- **The best format**: AV1 > HEVC > H.264, automatically picking the most efficient format both sides support; scaling and color conversion use SIMD, and all buffers are reused
- **No lag build-up**: the host limits the bytes in flight (≈ bitrate × (RTT + 50 ms)) and skips to the latest frame on a slow network; the bitrate follows the measured queueing delay and bandwidth on every acknowledgement, backing off within a few hundred milliseconds and recovering gradually
- **Direct path & smart relay routing**: besides the relay, the two ends punch a direct path through their NATs (on the same LAN, or whenever the NAT isn't symmetric), so video and audio stop detouring through the server; the lower-latency path is picked automatically, and if the direct path breaks the session falls back to the relay without dropping. When relaying is needed in a multi-node deployment, clients probe edge nodes and route through the lowest-latency relay
- **QUIC + BBR**: BBR congestion control is steadier than Cubic on lossy networks such as Wi-Fi or long-distance links; control messages, audio and video are queued separately, so mouse input and pings never wait behind a large frame; the relay only forwards bytes and never parses the video
- **Loss doesn't stall the picture**: each frame travels on its own QUIC stream, so a lost packet only holds up that frame. A frame that keeps not arriving is abandoned (no more retransmitting stale data) and the encoder continues from a long-term reference frame the controller already has (reference invalidation) instead of sending a large keyframe (Windows H.264, NVIDIA AV1; other encoders send a keyframe)
- **Decode and show**: the decoder runs in low-latency mode, and each frame is drawn to a desynchronized canvas as soon as it's decoded, without waiting for vsync
- **Local pointer**: the remote cursor's shape is mirrored locally, and moving it happens locally
- **Low bandwidth**: no frames are sent while the screen is still, so an idle desktop uses almost nothing; sessions that aren't on screen drop to 5 fps

See [How it works → Video](docs/architecture.md#video) for details.

## Features

- **Windows system service**: the lock screen, the sign-in screen and UAC prompts can be seen and controlled, and the computer can be reached after boot, before anyone signs in
- **Virtual displays & works with the monitor off** (Windows, macOS): when the host's monitor is switched off (or there's none), a virtual display fills in automatically; while a controller is connected the screen doesn't turn off and the computer doesn't sleep (on a Mac the same goes for a closed laptop lid on a power adapter or a headless Mac mini). Controllers can also create **custom virtual displays** on demand (up to 4 independent virtual/desktop sessions per host, openable in separate tabs, with auto-fit or custom resolutions from `640×480` to `7680×4320`)
- **Smooth on a Mac's Wi-Fi** (macOS): AirDrop's Wi-Fi peer-to-peer link (AWDL) keeps borrowing a Mac's wireless card, which makes remote control over Wi-Fi stutter now and then. The controller says so when it happens, and an option in the menu pauses AWDL while a remote session runs on Wi-Fi (as host or controller) and resumes it afterwards
- **Privacy mode** (Windows, macOS): unified with virtual-display settings — with one click it activates a virtual display, blanks all remote physical monitors and disables local keyboard, mouse and trackpad input so only you can see and control it; turning off the virtual display or disconnecting ends privacy mode automatically and locks the remote screen first
- **Fixed control codes**: they survive restarts, upgrades and even server restarts until you change them yourself
- **Multi-node relay**: a single `airhand-server` binary can run in `full` (all-in-one center + fallback relay), `control` (center signaling & account control plane), or stateless `relay` (edge node) mode; edge nodes connect to the center over WSS, clients probe edge latency and authenticate with short-lived Ed25519 relay tickets, and admins monitor and manage nodes in the web dashboard
- **Accounts, cloud sync & admin console**: optional self-hosted accounts and embedded emerald-green web admin dashboard built into the server (container `TCP 8443`, default Docker host port `TCP 8091`, supporting both HTTP and HTTPS on the same port). Sign in or register natively in-app (open / invite-only / admin-only) or via browser OAuth (Google / GitHub / WeChat) across desktop, web console, Android and iOS to bind hosts, view live online status, organize cloud device groups and connect to your own bound hosts without entering a pairing code; the admin UI provides overview analytics charts, real-time throughput (bps), user/device/invite/node management, filtering, detail drawers, batch actions and configurable log retention; guest sessions remain supported with configurable relay bandwidth throttling
- **Console & per-device preferences**: redesigned light-green UI with concise toolbar labels, browser-style tabs (including multiple virtual screen tabs) and a multi-screen overview. Saved computers reconnect with one click and remember **per-device connection & session preferences** (resolution, FPS, codec, audio/mic, mouse mode, virtual display, etc.) locally and in cloud sync, paired with **4-tier non-intrusive session notices** with per-device muting
- **Web console**: the controller can also run in Docker (`TCP 8090` by default) and be used from a browser, with nothing to install on the computer you control from, including per-browser-session account sign-in and cloud device sync
- **Remote terminal**: when you only want to run command-line programs such as `claude`, `codex` or `pi` on the other computer, open just a terminal there instead of the screen (Windows / macOS / Linux hosts, running as the signed-in user), from the desktop app or from a phone (Android / iOS): next to no bandwidth, and after a dropped connection you get the same terminal back with its programs still running. [Details](docs/usage.md#remote-terminal)
- **Android**: unified light-green UI with native in-app sign-in/registration, host binding, cloud groups and per-device preference sync; control computers and phones from a phone as a trackpad or touchscreen, or share your own screen to get help (a device needs the pairing code shown on the phone the first time, and you're notified whenever one connects); watch on a TV with the remote
- **iPhone / iPad**: unified light-green UI with native in-app sign-in/registration, host binding, cloud groups and per-device preference sync; full remote control (trackpad / touch gestures, keyboard, mouse with pointer lock on iPad, game controls), or share the screen through the system screen broadcast (view only: iOS doesn't let apps be controlled)
- **Audio**: the host's system audio plays on the controller (Opus + adaptive jitter buffer), with optional A/V sync for watching videos. The other way, the controller can send its microphone to meeting apps and voice typing on Windows, macOS 14.2+ and Linux (PipeWire) hosts, where it's the recording device **Airhand Plus Microphone**: on Windows a virtual USB microphone plugged through the in-tree `airhand-dock` crate and `usbip-win2`, like gamepads. [Details](docs/usage.md#microphone)
- **Gamepads**: gamepads on the controller (desktop and web consoles, Android phones and TVs, iPhone / iPad) are plugged into Windows and Linux hosts as wired Xbox 360 controllers through the in-tree `airhand-dock` crate (`crates/airhand-dock`), so every game sees a real gamepad, and games make your gamepad vibrate. Game keys on phones can be an on-screen gamepad too. Windows hosts use the [usbip-win2](https://github.com/vadimgrn/usbip-win2) driver — the Airhand Plus installer offline-bundles the minimal Microsoft WHCP-signed kernel driver files (~241 KB, no VC++ redistributable needed) and offers clean installation and removal. [Details](docs/usage.md#gamepads)
- **Handy tools**: two-way clipboard sync (text, plus files and folders, sent when you paste), typing the clipboard as keystrokes, system shortcuts (Win, Alt+Tab, Ctrl+Shift+Esc…), multiple monitors (switch between them, show and control several at once, or give each its own window to put on your own screens in full screen), keyboard lock in fullscreen, quality presets
- **Secure by default**: sessions are end-to-end encrypted, so the relay server can't see the screen or keystrokes; the first connection needs the pairing code from the other computer's tray (it never goes through the server), and its identity is recognized afterwards; TLS 1.3 with certificate pinning, brute-force protection for control codes; the host always sees who is connected and can disconnect them with one click
- **Leaves nothing behind**: the host is just a tray icon and doesn't start a WebView; everything worth keeping is in one `config.toml`, other runtime files are deleted on exit, and nothing is left after [uninstalling](docs/usage.md#uninstalling) (Windows has an uninstaller, where you choose whether the virtual display and `usbip-win2` drivers go too; macOS has "Uninstall Airhand Plus…" in the menu, Linux takes two commands)
- **Automatic updates**: released builds check GitHub Releases for new versions, on the stable (default) or pre-release channel; computers download, verify and install them with one click (Windows, macOS, Linux), Android hands them to the system installer, iOS opens the download page. [Details](docs/usage.md#updates)
- **English and Chinese**: follows the system language; notices from the other computer and the server also appear in **your** language

## Platforms

| Platform | Host | Controller | Notes |
|---|:-:|:-:|---|
| Windows 10 / 11 | ✅ | ✅ | Installed; for all users the host runs as a system service |
| macOS 13+ | ✅ | ✅ | The host needs the Screen & System Audio Recording and Accessibility permissions |
| Linux | ✅ | ✅ | The host supports X11 desktops only; hardware encoding via GStreamer VA-API / NVENC with OpenH264 fallback |
| Android 7+ phones / tablets | ✅ | ✅ | Can only be watched until the accessibility service is turned on; the controller connects to one device at a time |
| Android TV / Google TV | — | View only | Operated entirely with the remote |
| iOS / iPadOS 17+ | View only | ✅ | Sharing uses the system screen broadcast; iOS doesn't allow controlling the device |
| Browser (web console) | — | ✅ | Chrome / Edge, Safari 16.4+, Firefox 130+ |

See [Known limitations](docs/limitations.md) for platform-specific caveats.

## How it works

```mermaid
flowchart LR
    host["Host<br>Windows / macOS / Linux / Android / iOS"]
    relay["Relay & Signaling Server<br>airhand-server (full / control · UDP 4433)"]
    edge["Edge Relay Nodes (optional)<br>--mode relay · UDP 4433"]
    ctrl["Controller<br>desktop / web console / Android / iOS"]
    dash["Account API & Admin UI<br>HTTP/HTTPS · TCP 8091 → 8443"]
    host <-->|"QUIC · UDP 4433"| relay
    relay <-->|"QUIC · UDP 4433"| ctrl
    host <-. "QUIC + Ed25519 ticket" .-> edge
    edge <-. "QUIC + Ed25519 ticket" .-> ctrl
    edge -. "WSS node control" .- dash
    ctrl <-->|"Account / Devices / OAuth"| dash
    host -. "direct (when possible)" .- ctrl
```

The host connects to the server and gets a 6-digit control code; the controller uses that code to find it. The server only registers codes, pairs sessions and forwards bytes (or assigns short-lived Ed25519 relay tickets to stateless edge nodes in multi-node deployments); sessions are end-to-end encrypted, so neither the center nor edge nodes can see their content. Both the host and the controller connect out to the server, so neither needs an open port or a public IP. Once a session starts, the two ends also try to punch a direct path; when that works, the video no longer goes through the relay (otherwise it stays on the lowest-latency relay). Alongside UDP 4433, the server exposes an HTTP/HTTPS control plane on container port TCP 8443 (mapped to host port `TCP 8091` by default in Docker Compose) for account login, bound-host registration, cloud device/group sync, node management and administration. See [How it works](docs/architecture.md) for details.

## Quick start

You need:

- A machine both sides can reach, with Docker and **UDP 4433** open (plus **TCP 8091** mapped to container **8443** if using accounts, cloud sync and the web admin dashboard)
- Rust, Node.js 20+ and CMake to build the client (per-platform requirements in [Building](docs/building.md#requirements))

### 1. Deploy the relay server

```bash
git clone https://github.com/tsymq-live/airhand.git
cd airhand
docker compose up -d
docker compose logs airhand-plus | grep fingerprint   # note the certificate's SHA-256 fingerprint
```

The certificate and the database (`airhand.db`, holding control codes, accounts, cloud devices and node configuration) live in `data/`. **Keep that directory**: with a new certificate, clients you've already built with a pinned fingerprint can no longer connect. On first launch, open `https://<relay-address>:8091` (or `http://`, same port) in your browser to create the initial administrator account. Optional multi-node deployments can set `AIRHAND_MODE=full|control|relay` (configured in `docker-compose.yml` or CLI `--mode`). Server settings are in [Deployment](docs/deploy.md#relay-server).

### 2. Build the client

Compile in the server address and (optionally) the fingerprint from step 1.

Windows (PowerShell):

```powershell
cd client
npm install
$env:AIRHAND_SERVER    = "relay.example.com:4433"
$env:AIRHAND_SERVER_FP = "<fingerprint from step 1>"
npm run tauri build
```

macOS / Linux:

```bash
cd client
npm install
export AIRHAND_SERVER=relay.example.com:4433
export AIRHAND_SERVER_FP=<fingerprint from step 1>
npm run tauri build
```

The packages are under `client/src-tauri/target/release/bundle/`:

| System | Package |
|---|---|
| Windows | `nsis/AirhandPlus_<version>_x64-setup.exe` |
| macOS | `macos/Airhand Plus.app`, `dmg/AirhandPlus_<version>_<arch>.dmg` |
| Linux | `deb/AirhandPlus_<version>_amd64.deb` |

The server address and fingerprint are configured at build time (`AIRHAND_SERVER` / `AIRHAND_SERVER_FP`; if `AIRHAND_SERVER_FP` is left empty, clients remember the server's certificate on first connection via TOFU) or on desktop in [`config.toml`](docs/usage.md#configuration-file). For the Android APK, see [Building → Android](docs/building.md#android-apk).

### 3. Connect

1. Install Airhand Plus on both computers (on Windows run the installer: installing for all users needs administrator rights, installing just for yourself doesn't but can't control the lock screen and UAC prompts; on macOS grant the permissions it asks for the first time). Airhand Plus uses an independent application ID, installation directories, service name, and configuration, so it can be installed and run side by side with original Airhand without overwriting it.
2. On the computer **to be controlled**, right-click the tray icon (on macOS, click the menu bar icon) to see its 6-digit **control code**
3. On **your** computer, choose **Open console** from the tray menu and enter the code (this computer can still be controlled while the console is open). The first time you connect to that computer, also enter the 6-digit **pairing code** from its tray menu; after that it isn't needed (or sign into the same account on both ends and bind the host to connect without a pairing code)

The full guide is in [Usage](docs/usage.md).

### Without installing a client: the web console

Start the web console on any machine with Docker and use it from a browser:

```bash
cd web
AIRHAND_SERVER=relay.example.com:4433 AIRHAND_SERVER_FP=<fingerprint> docker compose up -d
```

Open `http://localhost:8090` on that machine, or `https://<its address>:8090` from other computers. For the access password, optional `AIRHAND_API_URL`, HTTPS certificate and reverse proxies, see [Deployment → Web console](docs/deploy.md#web-console-docker).

## Documentation

| Document | Contents |
|---|---|
| [Usage](docs/usage.md) | Accounts & cloud sync, host binding, Windows installation, configuration file, console, quality, language |
| [Deployment](docs/deploy.md) | Relay server settings (UDP 4433 & TCP 8091/8443), multi-node relay, admin setup, web console, reverse proxies |
| [Android](docs/android.md) | Controlling from a phone, sharing the phone, account & cloud sync, gestures, TVs |
| [iOS](docs/ios.md) | iPhone / iPad: controlling, sharing the screen, account & host binding, building the IPA |
| [Building](docs/building.md) | Per-platform requirements and packages, signing, admin UI, APK |
| [How it works](docs/architecture.md) | Architecture, source layout, Windows service, account plane, video and audio pipelines, files on disk |
| [Security](docs/security.md) | Encryption and pinning, brute-force protection, account auth & E2EE isolation, control codes and resume tokens |
| [Known limitations](docs/limitations.md) | Known issues by platform |
| [Development](docs/development.md) | Tests, debugging tools, project conventions |

## Security notes

- Everything runs over TLS 1.3 (QUIC on UDP 4433 and HTTP/HTTPS on TCP 8091/8443), and clients verify the server by its certificate fingerprint. A client built without a fingerprint remembers the server's certificate on its first connection and refuses a different one later, so only that first connection is unprotected; pin the fingerprint for releases
- **End-to-end encryption**: the picture, sound, keyboard and mouse input and the clipboard are encrypted between the host and the controller, so neither the center server nor multi-node edge relays (which authenticate sessions with short-lived Ed25519 tickets and forward only ciphertext) can read or alter them; the server only knows who connected to whom, when, and how much traffic flowed. Signing into an account does not weaken or expose E2EE session keys. The web console is where end-to-end encryption ends, so the machine running it can see the picture
- **Control code + pairing code**: the server knows every control code, so the first connection also needs the pairing code from the host's tray (it never goes through the server, and pairing pauses after 5 wrong codes), unless both devices are bound/signed into the same account; the host then remembers that controller. The Windows host runs as SYSTEM, so whoever can connect controls the computer with administrator rights; the host's tray always shows who is connected and lets you disconnect them or change the control code or pairing code

See [Security](docs/security.md) for details.

## Contributing

| Directory | Contents |
|---|---|
| `crates/` | Protocol (`airhand-proto`), client-to-relay link (`airhand-link`), shared mobile core for Android and iOS (`airhand-mobile`), and virtual USB gamepad/microphone dock (`airhand-dock`) |
| `server/` | Relay & signaling server (`full` / `control` / `relay` multi-node modes), account API and embedded HTTP/HTTPS control plane |
| `admin/` | Self-service account & admin web dashboard (React UI, served by `server/` on TCP 8443, default Docker host port `8091`) |
| `web/` | Web console service |
| `client/` | Desktop client: Tauri (Rust) + React UI, which the web console uses too |
| `android/` | Android app (Kotlin + Jetpack Compose) and its JNI wrapper of the phone core |
| `ios/` | iOS / iPadOS app (SwiftUI + UIKit), screen broadcast extension and the C ABI wrapper of the phone core |

How to run the tests, the debugging tools and the project conventions (PR titles, protocol versions, UI strings…) are in [Development](docs/development.md).

## License

[MIT](LICENSE)
