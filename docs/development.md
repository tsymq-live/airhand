# Development

[← Back to README](../README.md) · [简体中文](development.zh-CN.md)

## Tests

```bash
cargo test                                         # root: proto, link, mobile, server (checks lock order)
cargo test -p airhand-link --no-default-features   # verify server-only wire/udp feature build
cargo +nightly fuzz run signal                     # crates/airhand-proto/fuzz/ (also: hello, session_header)
(cd web && cargo test --locked)                    # web console
(cd admin && npm test && npm run build)            # admin SPA
(cd client && npm test)                            # UI, jitter/A/V sync, protocol, i18n
(cd client/src-tauri && cargo test --lib)          # encoders, Opus, conversion, config
(cd ios && xcodegen generate && xcodebuild -project Airhand.xcodeproj -scheme Airhand -sdk iphonesimulator -destination 'platform=iOS Simulator,name=iPhone 17' test)
(cd android && ./gradlew testDebugUnitTest -Pairhand.abis=x86_64)
```

Optional hardware/e2e tests (`client/src-tauri/`, `--ignored --nocapture`):
- `ltr_probe`, `loopback_captures_tone`, `plugs_one_keyboard_and_mouse_until_the_last_session_ends`, `mic_reaches_airhand_microphone` (`AIRHAND_TEST_MIC_SERIAL=...`), `plugs_a_virtual_gamepad`, `native_mic_cleanup`, `list_displays`, `privacy_screen_is_not_captured`, `blanks_and_restores`, `gamma_is_not_captured`, `clipfiles --test-threads=1`.
- Against local `airhand-server` (`AIRHAND_CERT=target/e2e/cert.pem AIRHAND_KEY=target/e2e/key.pem ./target/debug/airhand-server &`): `e2e_roundtrip`, `e2e_reconnect`, `e2e_multi_display`, `e2e_mic`, `e2e_terminal`.
- `android/native/`: `cargo run --example probe -- <code> 8 --tap 0.5,0.5 --text hello --audio --pairing <pair>` (also `--pinch --action QuickSettings`).
- macOS capture/input tests skip automatically when Screen Recording / Accessibility permissions are missing.

## Debugging tools

```bash
AIRHAND_DEV_CONTROLLER=1 AIRHAND_LOG=debug npm run tauri dev   # controller-only dev UI (in client/)
node scripts/measure-avsync.mjs <code> [pairing]               # A/V sync measurement (in client/)
cargo run --release --example headless_host                    # local test host (mute controller; in client/src-tauri/)
cargo run --release --example encode_bench                     # encoder benchmark (in client/src-tauri/)
log stream --predicate 'subsystem == "app.airhandplus.awdl"' --level debug   # macOS AWDL helper log

# macOS login item (#194): run the packaged Airhand Plus.app from Applications, then leave only the menu bar icon.
# Look for bursts of reads every ~2 seconds: there should be none. Repeat with Settings -> This device open and idle.
sudo fs_usage -w -f filesys -t 30 backgroundtaskmanagementd | grep -F 'Contents/MacOS/airhand-plus'
```

Turn off Airhand Plus under Open at Login in macOS System Settings. Switch back to Settings -> This device and check that the switch turns off and stays off after restarting. `npm run tauri dev` doesn't run from an app bundle, so it can't exercise login items.

Judge smoothness/A/V sync in `--release` (debug CPU scaling can take ~0.5 s/frame).

## Debugging the Windows service

Test both window capture paths and the terminal helper from an unlocked desktop (PowerShell, `client/src-tauri/`). These tests launch the actual helpers with the current user's token without registering or stopping a service. The capture tests use only their own windows and cover occlusion, same-size updates, resizing, mismatched window identity and exit:

```powershell
cargo build --bin airhand-plus
$env:AIRHAND_TEST_EXE = (Resolve-Path .\target\debug\airhand-plus.exe).Path
cargo test --lib -- window_capture_ terminal_helper_runs_a_shell --ignored --test-threads=1
```

To verify the service itself, sign in on an all-users installation and open two test windows. Start a remote app session, switch windows, lock and unlock, select again and disconnect. `--agent` should run as SYSTEM, `--capture-window` as the signed-in user and exit when capture stops. A desktop session should still show the lock screen.

```powershell
# client/src-tauri/ (admin terminal)
target\release\airhand-plus.exe --install     # register & start service
target\release\airhand-plus.exe --stop        # stop service & tray before rebuild
target\release\airhand-plus.exe --uninstall   # remove service & startup entry
```

Service logs go to `OutputDebugString` (Sysinternals DebugView → Capture Global Win32). Set `AIRHAND_LOG=debug` in `HKLM\SYSTEM\CurrentControlSet\Services\AirhandPlus\Environment` (REG_MULTI_SZ) and restart the service.

## Web console

```bash
(cd client && npm run build)
(cd web && cargo run)   # serves ../client/dist on http://localhost:8090, connects to 127.0.0.1:4433
# Dev HMR: run `npm run dev` in client/ and open http://localhost:1420 (/ws proxies to :8090)
```

Console WebSocket protocol is documented in `crates/airhand-link/src/console.rs`.

## Linux / WSL

`bash client/scripts/linux-test.sh` runs unit, Xvfb X11 (`XDG_SESSION_TYPE=x11 WAYLAND_DISPLAY=`), audio, e2e, and frontend suites (needs `xvfb` and `x11-apps`). To test Wayland hosts interactively inside a desktop Wayland session, run the `#[ignore]` portal tests (`wayland_capture` or `e2e_roundtrip -- --ignored`) and approve the system prompt. On WSL2, copy repo to the Linux filesystem first (`rsync`), use `AIRHAND_DEV_CONTROLLER=1` on WSLg or `Xvfb :99` for a host, and connect from Windows via WSL's `eth0` IP.

## Conventions

### PR titles

Squash-merged PR titles follow [Conventional Commits](https://www.conventionalcommits.org/) (enforced by `.github/workflows/pr-title.yml`): `type(scope): subject` (add `!` before `:` for breaking changes, imperative lowercase subject without trailing period).

- **Types**: `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`, `ci`, `chore`, `style`, `revert`.
- **Scopes**: `windows`, `macos`, `linux`, `android`, `ios`, `client`, `admin`, `web`, `server`, `proto`, `link`, `mobile`, `clipboard`, `privacy`, `audio`, `video`, `input`, `update`, `deps`.

### Protocol versions

Exact version integers in `crates/airhand-proto/src/lib.rs` (no ranges/capability bits; see [Protocol evolution](architecture.md#protocol-evolution)):
- `SIGNAL_VERSION` (`13`): client↔relay handshake (`v12` added multi-node discovery, probing, Ed25519 relay tickets; `v13` moves to `airhand/2`, `ConnectOutcome`, and relay ticket v2).
- `SESSION_VERSION` (`3`): E2EE host↔controller handshake (`v3` adds fixed 28-byte `VideoHeader`, `airhand-direct/2`, and unified session framing).

Build all components from the same revision. Relay throughput bench: `cargo test --release -p airhand-server relay_video_bench -- --ignored --nocapture`.

### One protocol, four implementations

`crates/airhand-proto/tests/v13.rs` pins v13/v3 wire bytes. Rust, TypeScript, Kotlin, and Swift share camelCase JSON (`cmd` / `type` / `kind` tags) validated against `crates/airhand-link/tests/protocol.json` and `client/tests/protocol-contract.ts` (`satisfies`). Regenerate after changes: `AIRHAND_UPDATE_FIXTURES=1 cargo test -p airhand-link --test protocol`.

### Messages are types, not text

User-facing Rust/network messages are enums rendered per locale in the UI:
- Console: `client/src/locales/{zh,en}.ts`; Tray: `tr!` in `client/src-tauri/src/tray.rs`.
- Android: `android/app/src/main/res/values*/strings.xml` + `Messages.kt`.
- `npm test` (`i18n.test.ts`) and `./gradlew testDebugUnitTest` (`MessagesTest`) enforce full `Problem` / `NoticeView` / `SystemAction` / placeholder parity. Logs remain English.

### Icon

From `assets/logo.png` (1024×1024 RGBA) and `assets/icon.svg`:
- Tauri: `(cd client && npx tauri icon ../assets/logo.png -o src-tauri/icons)` then copy `32x32.png` to `tray.png`.
- Web UIs: `client/public/icon.png` (192×192), `client/src/assets/logo.png` (256×256), `admin/public/icon.png` (192×192).
- Android: `python3 android/scripts/gen_icons.py`.
- iOS: `ios/Airhand/Assets.xcassets/AppIcon.appiconset/AppIcon.png` (1024×1024 opaque), `Logo.imageset/Logo.png` (256×256 RGBA).
