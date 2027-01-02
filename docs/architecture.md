# How it works

[← Back to README](../README.md) · [简体中文](architecture.zh-CN.md)

## Architecture

```mermaid
flowchart LR
    host["<b>Host</b> (Win/Mac/Linux/Android/iOS)<br>DXGI/SCK/X11/MediaProjection + GPU/OpenH264 + Opus + Input"]
    relay["<b>airhand-server</b><br>QUIC signaling/relay (UDP 4433) + HTTP/HTTPS & admin/ (TCP 8091)"]
    ctrl["<b>Controller</b> (Desktop/Web/Android/iOS)<br>WebCodecs/MediaCodec/VideoToolbox + local cursor + jitter audio"]
    host <-->|"QUIC + TLS 1.3"| relay
    relay <-->|"QUIC + TLS 1.3"| ctrl
    host -. "Noise (X25519) + AES-256-GCM" .- ctrl
    host <-. "Direct hole-punched QUIC" .-> ctrl
```

- **Signaling (v13)**: Bidirectional QUIC stream #0 exchanges `ClientHello`/`ServerHello` (carrying optional `auth_token`, returning `api_url`, `registration_mode`, guest throttling, and multi-node discovery/tickets). `ClientMsg::Connect` bundles `init` (and `same_account` check), forwarded in `ServerMsg::Incoming` so the host answers in 1 RTT. Long-lived connections push `DeviceStatus`, `DeviceUnbound`, and honor `RefreshAuth`. TCP `8091` serves the official homepage at `/`, `/api/*`, and the embedded `admin/` SPA at `/manage` backed by `airhand.db`.
- **Session lanes**: Unidirectional streams start with `session_id (u64 LE) | lane (u8)`: Control (`0`, persistent), Bulk (`1`, persistent), Video (`2–5`, one stream per frame), Files (`6`, one stream per fetch). Relay prioritizes by lane and throttles guest sessions if configured without reading ciphertext. Ending either Control stream terminates the session (`crates/airhand-proto/src/stream.rs`).
- **E2EE & datagrams**: After Noise handshake, all frames/datagrams are AES-256-GCM sealed. Control/bulk enforce sequential counters; video/audio accept out-of-order packets within a replay window. QUIC datagrams (`session_id | kind | ciphertext`) carry audio (with RED copies of 2 prior packets), pings/pongs, ACKs, and probes (`crates/airhand-proto/src/datagram.rs`).
- **Shared cores & UI parity**: `airhand_link::host` drives desktop/Android/iOS hosts via `host::Platform` (`host::serve`, `host::Outbox`, `host::pairing`, `InputClock` 2 s stale-input guard). Desktop/web consoles speak JSON/binary over WebSocket (`crates/airhand-link/src/console.rs`); mobile uses `airhand-mobile` (JNI / C ABI). `crates/airhand-link/tests/protocol.json` validates cross-language parity.
- **Mouse modes**: **Auto** uses zero-lag local mirrored cursors in absolute mode, switching to locked relative deltas (`Pointer Lock` / capture) when the host hides the cursor (`CursorVisibility::InFrame` keeps absolute mode + optional local cursor); **Desktop** stays absolute; **Game** stays locked/relative with host-drawn cursor (`QualitySettings::draw_cursor`). Hold `Esc` (~1 s) to unlock; `Ctrl+Alt+Shift+M` toggles Game mode.
- **Code lifecycle**: Server issues HMAC-signed secrets for fixed codes; `Rekey` invalidates all resume tokens (retried on reconnect if lost); `Release` retires codes for 7 days (`RETIRED_HOLD`, purged after 180 days). Two-part resume tokens distinguish `Offline` from `Revoked` without wasting guessing budget.

### Direct path

1. **Candidates & NAT probing**: Peers probe server/relay reflectors (`ReflexPacket`) to classify NAT mapping behavior (`open`, `cone`, `symmetric_seq`, `symmetric_rand`) and optionally map external ports via PCP/NAT-PMP/UPnP IGD. After E2EE admission, host and controller exchange up to 16 prioritized candidates (`HostMsg::Direct` / `ControllerMsg::Direct`: port mapping, dual-stack IPv6/IPv4 reflexive addresses, routed local IPs, tiered physical/VPN/virtual adapters, and `DirectNatInfo`) plus ephemeral cert fingerprints (`DirectOffer::cert`).
2. **Hole punching, escalation & auth**: Both peers reuse the relay UDP socket (preserving NAT mapping). Both run paced `PunchPacket` exchanges (`Ping`/`Pong`/`AuxPing`/`Ready`, HMAC-derived session token), discover peer-reflexive (`prflx`) addresses dynamically, predict ports for `symmetric_seq`, and escalate to coordinated multi-socket Birthday spray (`spray_ports` + `host_probe`/`controller_probe`) on Round 2+ when one peer is cone/open and the other symmetric. Controller dials same-LAN immediately and WAN candidates after 180 ms grace (or immediately on `Ping`/`Pong`/`Ready`), verifies mutual TLS pinning (`ALPN airhand-direct/2`), opens Control on the winner, and closes losing connections; failed sessions monitor NIC/NAT topology changes and retry every 120 s.
3. **Routing**: Control frames/datagrams duplicate on both paths and deduplicate in `crates/airhand-link/src/merge.rs`. Bulk stays on relay. Host sends 250 ms probes (`HostDatagram::Probe` / `Echo`), picking direct if ≤ relay + 2 ms, switching back only if relay beats direct by ≥ 5 ms / 10% for 3 s, or instantly (with `host::Acks::path_changed` + keyframe) if direct stalls >1 s. Host also announces the selected media path over the encrypted Control lane (`HostMsg::MediaPath`) on direct attach and on every switch so the controller's path indicator and microphone route stay accurate even on a still screen.

#### Windows physical interface probes

When the peer advertises public IPv6 addresses, the Windows controller keeps the shared socket and can advertise up to four extra source-bound sockets within the 16-address offer limit. Each races up to four distinct peer IPv6 addresses. The log entry `independent IPv6 direct candidates` identifies the local port and peers. A physical label describes the local interface only. Standby selection prefers a separate remote network after ranking the primary by measured cost.

A host recovering a degraded path waits 1, 2, 5 and then 12 seconds between rounds, excluding the time spent probing. The host version determines this schedule.

The client keeps both IPv4 and IPv6 answers per relay and filters reserved addresses such as `2001:2::/48`. If your relay has public IPv6 connectivity but DNS returns no usable AAAA record, set `AIRHAND_IPV6_REFLECTORS` before starting the client or service. Use comma-separated `[IPv6]:port` addresses of trusted Airhand UDP servers that support `ReflexPacket`. Existing relay addresses have priority, with at most two IPv6 targets per round. Peers can still exchange global IPv6 candidates directly without a reflector.

After a failed first round, the next two attempts wait 1 and 3 seconds respectively, excluding probe time. Windows logs `physical punch socket totals` cumulatively per local address and port. Compare successive entries on the same socket for successful sends, valid receives and send errors. A successful send only confirms acceptance by the local OS.

### Frame streams and reference invalidation

- **Per-frame streams**: Each frame uses its own short QUIC stream (`MAX_FRAME_STREAMS = 256` per peer/session) with a fixed 28-byte `VideoHeader` carrying an inline `reference` field (`crates/airhand-proto/src/media.rs`), preventing cross-frame head-of-line blocking.
- **Loss & recovery**: Controller holds frames only until their reference is decoded (`merge.rs`), reporting `ControllerDatagram::Lost { decoded }` after `1.5 × RTT + 30 ms` (60–800 ms, outlasting QUIC's `9/8 RTT` resend). Host resets stale in-flight streams and recovers from the newest delivered LTR slot (Windows H.264 NVIDIA/Intel, NVIDIA AV1 via MF `CODECAPI_AVEncVideoLTRBufferControl`, marked every 250 ms; verified bit-identical with ffmpeg) or a keyframe (after 2nd report via `refs::KeyframeGate` for HEVC/VideoToolbox/Linux/OpenH264/Android). 1 s fallback sends reliable `RequestKeyframe`.

### Multiple displays

Up to 4 displays stream independently on `SessionLane::Video(0..3)` with separate encoders, `host::Flows`, LTR state, and ACKs. `ControllerMsg::View` sets active displays & per-stream `StreamView::max_short`; `client/src/lib/screens.ts` tiles monitors on pixel boundaries; `client/src/lib/popout.ts` moves individual streams into `popout.rs` windows. Desktop hosts deduplicate cursor ownership across streams (`host/cursor.rs`).

### Remote app

`ControllerIntro::mode` selects desktop (omitted), terminal (`true`), application (`2`), view-only (`3`), or a one-shot device action (`[5, action]`), so older hosts expecting only a terminal boolean cannot mistake an application request for a desktop session. Hosts without `Gate::application` refuse at handshake (`Refusal::ApplicationUnavailable`). `host/application.rs` sends window titles and dimensions only after confirmation (`HostMsg::Applications`), and `ControllerMsg::Application` accepts only session-scoped temporary IDs, never native window handles.

Windows Graphics Capture supplies the selected window texture to the D3D11 encoding pipeline. Switching windows stops the previous encoder and advances `Flow::next_seq` so the console discards stale in-flight frames from the previous window. Input uses live DWM bounds in physical pixels and validates the input desktop, window identity, focus, and hit target. It is not an isolated user session; see [Usage](usage.md#remote-app).

In an all-users installation, SYSTEM may be unable to activate Windows Graphics Capture even in the console session. The host uses the same launcher as the terminal (`host/user_process.rs`) to start `airhand-plus.exe --capture-window` as that session's signed-in user. At handshake the helper only probes support and exits. After selection a fresh helper receives and rechecks just one window's identity (HWND, process and thread IDs). Only control messages cross the pipes. Both processes use the same GPU by adapter LUID. The host creates an unnamed shared D3D11 texture, duplicates its NT handle into the helper, and uses a keyed mutex to read each frame into its own pool before encoding. Helper failure never falls back to desktop capture. Per-user installs probe and capture in-process.

### Remote terminal

Signaled via `ControllerIntro::mode` (`SessionMode::Terminal`, `Gate::terminal`), runs over Control (`ControllerMsg::Terminal` / `HostMsg::Terminal`) using `openpty` (macOS/Linux) or ConPTY in a signed-in user helper (`airhand-plus.exe --terminal` on Windows). Output is byte-windowed (128 KiB unacked cap) and persists for 30 min (`GRACE`) with a 1 MiB ring buffer across network drops. Mobile clients support multiple concurrent hosts and up to 8 independent tabs per host using the native Rust `alacritty_terminal` emulator (`crates/airhand-mobile/src/terminal`) rendered directly on Android Canvas / iOS Core Text via JNI / C ABI (keyboard overlays without resizing ConPTY/CLIs).

### Protocol evolution

Exact matching on `SIGNAL_VERSION` & `SESSION_VERSION`; capabilities live in `HostHello` / `HostMsg::Mic`; CBOR skips unknown fields only inside whole messages, `cbor::opt`, and `cbor::open_vec`. Host begins capture immediately after sending its handshake verdict and reveals the session once it decrypts the controller's confirmation frame (10 s timeout).

### Source layout

| Directory | Role |
|---|---|
| `crates/airhand-proto` | Wire types, handshakes, CBOR, framing, media headers (no IO/async) |
| `crates/airhand-link` | QUIC, cert pinning, E2EE (`secure`), `paths`/`merge`/`flow`/`refs`/`files`, `controller`, `host`, `console` (`wire`+`udp` only when `client` feature off) |
| `crates/airhand-mobile` | Shared Android/iOS controller & host network core (`VideoHub`) |
| `crates/airhand-dock` | USB/IP virtual Xbox 360 & UAC1 mic dock (plus Linux `uinput`) |
| `server/` | `airhand-server` (`full`/`control`/`relay`, lock-order checker `lock.rs`, SQLite `store.rs`, HTTP/admin API) |
| `web/` | Axum web console proxy (`HttpOnly` cookie session isolation) |
| `admin/` | Embedded React 19 admin & self-service SPA |
| `client/` | React 19 UI + OffscreenCanvas/WebCodecs Worker (`src/`), Tauri desktop host/controller (`src-tauri/`) |
| `android/` | Kotlin/Compose app + `native/` JNI |
| `ios/` | SwiftUI/UIKit app + ReplayKit `Broadcast` + `native/` C ABI |

### The host on each platform

On Linux Wayland sessions, screen capture runs through `xdg-desktop-portal` (`ScreenCast` + PipeWire + `gstreamer1.0-pipewire`) and input injection uses the `RemoteDesktop` portal, while X11 continues to use MIT-SHM + XTEST.

| Stage | Windows | macOS | Linux (X11 / Wayland) | Android |
|---|---|---|---|---|
| Capture | DXGI Desktop Duplication | ScreenCaptureKit | MIT-SHM + DAMAGE + RandR / Portal + PipeWire | MediaProjection |
| Cursor / Game draw | DXGI / GPU patch | `NSCursor` / SCK `showsCursor` | XFIXES image + poll / Portal | — |
| Video encode | MF HW + OpenH264 | VideoToolbox + OpenH264 | GStreamer VA-API/NVENC + OpenH264 | MediaCodec |
| Input inject | USB/IP HID (`airhand-dock`), `SendInput` fallback | `CGEvent` | XTEST (evdev codes) / RemoteDesktop portal | Accessibility service |
| Audio capture | WASAPI loopback | ScreenCaptureKit mix | PulseAudio/PipeWire monitor | AudioPlaybackCapture (10+) |
| Mic forward | USB mic via usbip-win2 | Core Audio tap (14.2+) | PipeWire `Audio/Source` | — |
| Clipboard / Files | Seq + OLE virtual files (tray) | Pasteboard + Menu receive | XFIXES (X11/XWayland) + FUSE | Write-only + `ClipFilesProvider` / Share |

## Windows service

Single `airhand-plus.exe` switches roles by flag (`client/src-tauri/src/winsvc/`): default (tray/console), `--service` (`AirhandPlus` SYSTEM session 0 supervisor), `--agent` (SYSTEM host on console session switching to `Winlogon` desktop via `host/desktop.rs` and patching `win32u!NtGdiDdDDIGetCachedHybridQueryValue` in `dxgi/hybrid.rs` for hybrid GPUs), `--install`, `--stop` / `--uninstall`, `--terminal` (user-session helper), and `--capture-window` (user-session [Remote app](#remote-app) capture helper; with `probe`, only checks support). Tray and SYSTEM host communicate over secured named pipes (`airhand-plus-host-<sid>`, `airhand-plus-clip-<sid>`). With autostart disabled, the host waits for a verified tray connection and exits intentionally when the last tray disconnects, so Windows Fast Startup cannot restore remote access by restarting the service alone. On the active physical console session, desktop input attaches a shared USB HID keyboard/mouse via `airhand-dock` (`usbip-win2`) on handshake confirmation and falls back to tagged `SendInput` during startup, missing drivers, local input blocking, Unicode text, or multi-monitor absolute moves (`host/input/windows.rs`).

### Virtual display, privacy mode, keeping the screen on

- **Power & wake**: Windows holds `PowerRequestDisplayRequired` + `PowerRequestSystemRequired`; macOS holds IOKit assertions (`PreventUserIdleDisplaySleep`/`PreventUserIdleSystemSleep`/`PreventSystemSleep`), wakes displays via `IOPMAssertionDeclareUserActivity`, and reopens capture on `CGSSessionScreenIsLocked` changes.
- **Virtual display**: Windows uses MttVDD (`ROOT\AIRHANDPLUSVIRTUALDISPLAY\0000`) driven by `plan.rs` (`QueryDisplayConfig` + `CM_Locate_DevNodeW` disconnect verification) for monitor-off fallback and custom displays. On headless Windows reconnects (`#191`), active desktop sessions report raw DXGI enumerations so repeated ≥1 s empty results enable or attach the fill-in display even when CCD fails or lags (with rate-limited restarts on the manager thread, excluding privacy/custom-virtual/linger). macOS creates `CGVirtualDisplay*` (`mac.rs`/`mac.m`) mirrored before lid close (with child-process `ModeWatch` enforcing HiDPI mode) and standalone on headless Macs.
- **Privacy & screen lock on exit**: Windows defaults to physical display isolation. Windows 10 2004+ supports an optional privacy screen (`privacy_saver = true`, `saver.rs`/`saver/cover.rs` topmost click-through per-monitor windows with `WDA_EXCLUDEFROMCAPTURE` verified before show, returning `on` only once hooks + all covers compose, falling back to `starting` on secure desktop, tray-decoded PNG written only to fixed `airhand-privacy.png`); physical display isolation (`privacy_saver = false`) keeps only VDD on the desktop (`SetDisplayConfig` without `SDC_SAVE_TO_DATABASE`; crash flag in `HKLM\SOFTWARE\AirhandPlus\VirtualDisplay`). Both methods block local input via shared LL hooks (`block.rs`) by default; only with privacy screen + opt-in `privacy_saver_usb = true`, `saver.rs` drops hooks on the ordinary user desktop while connected with ready USB HID (`input::usb_ready()`) and reports `PrivacyState::ScreenOnly`, restoring hooks on disconnect/reconnect/secure desktop (held controls still release on their original path). macOS uses 0-gamma tables + excluded black windows + `CGEventTap` (`curtain.rs`/`curtain.m`). On disconnect (or 30 s after drop, cancelled early by local input), `ending.rs` **locks the screen first** (`LockWorkStation` / `SACLockScreenImmediate` / `loginctl`) then restores displays/covers.

## Video

Event-driven capture paced by capture timestamps (`pace.rs`) with up to 8 still-screen refinement frames (200 ms after idle). Windows uses zero-copy D3D11→NV12→MF; macOS passes SCK NV12 `CVPixelBuffer` directly; Linux/SW uses `fast_image_resize` + `yuvutils-rs`. Rate control (`airhand_link::flow`) caps in-flight bytes to `bitrate × (base_RTT + 50 ms)` (≤32 frames, 4 MiB), drops bitrate 15% on >30 ms queue or policing/loss (arrival time includes retransmission wait in `merge.rs`; pauses growth >2% loss, cuts >10% loss), and terminates frozen sessions after 20 s unacked. Controller Worker decodes in WebCodecs (`optimizeForLatency`) to a `desynchronized` canvas with optional WebGL2 Catmull-Rom + luma CAS (`enhance.ts`) and 10-byte binary ACKs (8 ms coalescing). Background tabs without visible popouts cap at 5 fps with a proportionally scaled bitrate limit (100 kbps min) and restore saved quality when visible again; when the console is minimized or the page is hidden, sessions without a visible popout send trailing `video_paused` in `QualitySettings` so desktop hosts release capture/encoders and phone hosts drop that viewer while keeping display selection and audio intact (resuming on a keyframe).

## Audio

48 kHz stereo Opus (96 kbps, 20 ms, silent suppression) over QUIC datagrams with 2× RED copies (16 KiB send buffer, 40 ms max wait) and adaptive jitter buffer (~40 ms baseline, ±1–2% clock-drift resampling). The console Worker probes WebCodecs and falls back per-direction to bundled `libopus-wasm` when unavailable or failing at runtime (`opus.ts`, buffering up to 100 ms during warmup). Only the active focused tab plays/captures audio. **Mute host speakers** holds an independent host output mute lease (restored when the last lease drops): while muted, Windows switches capture to pre-master-volume WASAPI process loopback (excluding Airhand Plus's process tree), PulseAudio mixes per-sink-input monitor streams, and PipeWire/macOS keep using the sink monitor / ScreenCaptureKit.

### Microphone

48 kHz mono Opus (32 kbps, AEC/NS/AGC) in the console Worker (`mic.ts`, `mic-worklet.ts`, `mic-encoder.ts` via WebCodecs or `libopus-wasm`) → binary WS → RED datagrams → `MicSink` (60 ms buffer, 40 ms device queue). Host uses `Airhand Plus Microphone`: UAC 1.0 USB device (`airhand-dock` + `usbip-win2`) on Windows, `CATapMuted` Core Audio tap on macOS 14.2+, or PipeWire `Audio/Source` on Linux.

## Gamepads

4 ms Gamepad API / Android / iOS `GCMouse`/controller polling (plus mobile on-screen Xbox layout) → XInput state (`InputEvent::Gamepad`, deadzone 1/1024, 500 ms keepalive) → `airhand-dock` virtual Xbox 360 pad (`usbip-win2` / `vhci-hcd` / `uinput`), persisting 30 s across drops and forwarding `HostMsg::Rumble`.

## A/V sync (optional, off by default)

Uses shared host capture timestamps (DXGI + WASAPI QPC; clock offset cancels out) to align video display to audio jitter latency (~70 ms typical, −3 to −4 ms residual error, caps audio hold ≤300 ms).

## Files on the clipboard

Lazy copy-on-paste (`airhand_proto::files`, `airhand_link::files`): `Offer` (bulk lane, latest 2 retained; `Ready` unblocks paste keys) → paginated `List`/`Listing` (1000/page) → `Fetch`/`Credit`/`Cancel`/`Failed` on `SessionLane::File` (per-fetch derived AES key, 2 MiB `WINDOW`, 4 concurrent fetches, 8 served, 16 relayed, priority 0). Uses direct path or enforces `AIRHAND_MAX_FILE_SIZE` (`RELAY_LIMIT`). Symlinks validated with `O_NOFOLLOW` (relative in-folder recreated on Linux FUSE only); names sanitized (259-char cap on Windows). Copied bitmaps/screenshots use `FileMsg::Offer` with `png: true` serving an in-memory lossless RGBA8 `clipboard.png` (`MAX_CLIPBOARD_PNG` = 32 MiB, ≤16,384 px/side, ≤64 MiB RGBA), auto-fetched by desktop receivers while web/mobile/file-only peers keep ordinary `clipboard.png` handling. Platform adapters: Windows OLE virtual files via tray (`clipfiles/windows.rs`), Linux read-only FUSE (`$XDG_RUNTIME_DIR/airhand-plus-clip/<pid>`), macOS menu receive + atomic rename, Android `ClipFilesProvider` / Downloads, web download / ZIP (≤1 GiB).

## Files on disk

Desktop stores persistent config/keys/devices solely in `config.toml` (with Windows optional custom privacy image saved alongside as `airhand-privacy.png`); runtime logs go to stderr / `OutputDebugString`. No WebView spawns until console opens (ephemeral private data dir cleaned on exit/startup). Single-instance locks use kernel objects (mutex / abstract Unix socket / Mach port). Linux runtime icons/GStreamer cache/FUSE live under `$XDG_RUNTIME_DIR`. Web console stores HTTPS cert in `web/data/` and browser tokens in RAM (`HttpOnly` cookie).
