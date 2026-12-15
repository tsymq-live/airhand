# iOS / iPadOS (iPhone, iPad)

[← Back to README](../README.md) · [简体中文](ios.zh-CN.md)

Universal app (`ios/`) for iPhone & iPad (iOS/iPadOS 17+), dark theme, EN/ZH system UI:

| Tab | Role |
|---|---|
| **Remote** | Control computers/phones, sync bound hosts & cloud device groups |
| **Share** | Broadcast screen + playback audio via ReplayKit (view-only; iOS forbids touch injection); supports host account binding |
| **Settings** | Account login/sync, server, device name, control code, default quality & input |

## Remote

- Enter 6-digit **control code** (or **Paste** without iOS paste prompt) or open `airhandplus://connect/123456?pairing=654321`, then choose **Control**, **View only**, or **Terminal** (device menus also offer **View only**; **Terminal** opens a shell-only tab, see [Remote terminal](usage.md#remote-terminal)). View-only sessions label both host and controller and disable keyboard, pointer/touch input, nav bar, game controls, clipboard, mic, file transfer, privacy mode, and host speaker muting while keeping quality, displays, audio, and A/V sync. First-time peers ask for the 6-digit pairing code unless bound to the same account with pairing-free access enabled.
- Saved & cloud devices (bound hosts, groups, live online status) connect in one tap (offline devices wait and auto-open). Guest relay throttling displays a banner with quick sign-in.
- **Session menu** (right-edge quick bar or draggable floating button that snaps left/right and shrinks to a thin edge line after a brief pause — hover to expand, or tap/drag either to open/move): status header (codec, fps, RTT, bitrate, path, safety code), quick controls (keyboard, audio, mic, input mode, lock mouse, fit, rotate on iPhone, send files, gestures, home, disconnect), plus **Shortcuts**, **Quality**, **Clipboard**, **Displays**, **Privacy mode**, and **Game controls**.
- **Gestures**: `Automatic` uses trackpad for computers, multi-touch pass-through for phones. Trackpad: 1-finger move, tap/double-tap, hold (~0.35 s, haptic) then slide drags with left button without clicking first, hold then release / 2-finger tap right-click, 2-finger inertia scroll, pinch zoom (requests 720p–4K up to native after stop), 3-finger tap toggles keyboard.
- **Keyboard, mouse & tools**: Extra key row with sticky modifiers & IME bar; hardware keys pass down/up (`⌘Tab`/`⌘Space`/Globe kept by OS); per-OS editable shortcuts; iPad `GCMouse` with pointer lock in fullscreen (hold `Esc` to release); clipboard text sync/type; file receive (`Files › On My iPhone › Airhand Plus`) and **Send files**; Opus audio + A/V sync + mic forwarding with echo cancellation; Privacy mode; background reconnect via resume token.

### Game controls

Desktop overlays identical to Android: hold/toggle/drag-to-look buttons, 8-way floating sticks, empty-space look, and **on-screen Xbox 360 gamepad** controls with CoreHaptics/phone rumble; dot-grid snap editor with pinch resize and undo; templates (Shooter, Skills, Arrow keys, Gamepad, Blank) saved per host.

### Gamepads

Physical controllers (Xbox, PlayStation, Switch Pro, MFi) plus the on-screen gamepad attach to Windows/Linux hosts as Xbox 360 pads with CoreHaptics rumble ([Usage → Gamepads](usage.md#gamepads)).

## Share

Tap **Start sharing the screen** → **Start Broadcast**:
- Displays fixed **control code**, **pairing code**, and **Viewing this device** list (marking view-only sessions) + **Disconnect all**; signing in automatically binds this device (stored in App Group for the broadcast extension, unbound automatically on sign-out) for same-account pairing-free access.
- View-only + playback audio (no mic); auto-rotates landscape upright; skips idle encoding with refinement frames; runs in background via system broadcast extension.

## Updates

Checks GitHub Releases (`Stable` default / `Pre-release`, max every 6 h automatically) when `AIRHAND_UPDATE_REPO` is set ([Building → Updates](building.md#updates)). Download opens the release page for manual re-signing/reinstall.

## Data

Settings, keys, `account-session.json`, `host-binding.json`, and game layouts live in App Group `group.app.airhandplus.ios` (unbacked, deleted on uninstall). Received files go to `Documents/Airhand Plus`; logs use `app.airhandplus` subsystem.

## Building

Requires Mac with Xcode 27+ (iOS 17+ target), Rust (`aarch64-apple-ios`, `aarch64-apple-ios-sim`), XcodeGen, and `client/node_modules` for xterm.js:

```bash
(cd client && npm ci --omit=dev --ignore-scripts)
cd ios
AIRHAND_SERVER=relay.example.com:4433 AIRHAND_SERVER_FP=<fp> scripts/build-ipa.sh   # ad-hoc build/Airhand.ipa
TEAM_ID=<id> EXPORT_METHOD=development AIRHAND_SERVER=... AIRHAND_SERVER_FP=... scripts/build-ipa.sh
```

For Xcode dev, run `xcodegen generate` and open `ios/Airhand.xcodeproj`. Re-sign unsigned IPAs with matching App Group for both app and broadcast extension.

## How it works

- **Shared Rust core**: `crates/airhand-mobile` wrapped via C ABI (`ios/native/include/airhand.h`), polled by Swift threads. Controller (`RemoteSession.swift`) mirrors Android; host (`Shared/HostRunner.swift`) runs in `AirhandBroadcast` (~50 MB RAM limit) using IPC files + Darwin notifications in App Group.
- **Media & input**: `VTDecompressionSession` → `AVSampleBufferDisplayLayer` (AV1 > HEVC > H.264); AudioToolbox Opus + `AVAudioEngine` (AEC); ReplayKit → VideoToolbox H.264/HEVC; 8 ms coalesced input (`Gestures.swift`, `GCMouse`). Reports platform `ios`.

## Testing

```bash
cargo test   # repo root
cd ios && xcodegen generate && xcodebuild -project Airhand.xcodeproj -scheme Airhand -sdk iphonesimulator -destination 'platform=iOS Simulator,name=iPhone 17' test
```

E2E simulator harness: run `airhand-server`, `cargo run --release --example fake_host` (in `ios/native/`), and `ios/scripts/sim-run.sh -AirhandConnect <code> -AirhandPairing <pair>` (supports `-AirhandSelfTest 1`, `-AirhandHostSelfTest 1` with `android/native` `probe`).

## Known limitations

View-only host (no touch injection); manual broadcast start; background app suspension (auto-reconnects); ~50 MB extension cap; AV1 HW decode needs A17 Pro / M3+ (simulator H.264 only); iPad-only fullscreen pointer lock; system-intercepted `⌘Tab`/`⌘Space`; paste prompt once; Local Network permission needed for LAN direct; IPv6/NAT64 requires server hostname.
