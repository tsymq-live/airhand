# Known limitations

[← Back to README](../README.md) · [简体中文](limitations.zh-CN.md)

## General

- **Clipboard files** ([details](architecture.md#files-on-the-clipboard)): relay pastes are capped at `AIRHAND_MAX_FILE_SIZE` (50 MiB default; direct path unlimited). Files modified after copy must be re-copied; only relative in-folder symlinks are recreated (Linux FUSE only). Progress/cancel UI is the receiver file manager's.
- **Audio / mic**: system muting can silence controller audio too—to mute speakers locally at the host, use [Mute host speakers](usage.md#mute-host-speakers) (affects default output only; apps routed elsewhere may still play, device switches can bleed briefly, some external macOS devices cannot system-mute, PipeWire setups linking monitor mute will go silent, and force-killing the host can leave it muted). Mic requires usbip-win2 on Windows, macOS 14.2+, or PipeWire 0.3.49+ on Linux (no Android support yet).
- **Relay visibility & web E2EE**: relay sees metadata, timing, and frame stream sizes ([Security](security.md#end-to-end-encryption)). Web console decrypts frames on the `airhand-web` host. First unpinned/unverified host identity relies on TOFU + pairing/safety code.
- **Direct path**: hole punching fails behind dual symmetric NAT (random/random without IPv6 or UPnP/NAT-PMP/PCP port mapping) or if UDP is blocked; asymmetric cone-to-symmetric NAT uses sequential port prediction and coordinated birthday probing (retrying every 120 s or on interface/NAT change). Sudden direct drops pause video ~1 s before falling back to relay. While direct is active, control still duplicates on relay and bulk stays on relay.
- **Frame streams & LTR**: requires signaling v13 relay. LTR recovery works only on Windows H.264 (NVIDIA/Intel) and NVIDIA AV1; HEVC, VideoToolbox, Linux, OpenH264, and Android fall back to keyframes ([details](architecture.md#frame-streams-and-reference-invalidation)). Lossy long-RTT links still wait for reference retransmissions.
- **Multi-display**: up to 4 simultaneous streams ([Usage](usage.md#multiple-displays)), multiplying encode/bandwidth load (excess hardware streams fall back to OpenH264); A/V sync delays all together. Android host has 1 screen; Android controller shows 1 display at a time.
- **Gamepads** ([Usage](usage.md#gamepads)): Windows (usbip-win2) and Linux (`/dev/uinput` or root) hosts only; up to 4 Xbox 360 pads (no gyro/touchpad/paddles/lightbar). Browsers require a button press to detect; Linux desktop needs WebKitGTK built with libmanette.

## Windows

- Console session only (no RDP); fallback `SendInput` (without `usbip-win2` or while blocking local input in privacy mode) cannot send `Ctrl+Alt+Del` (`SendSAS` unimplemented), and local OS/browsers may also intercept it.
- **VMware Workstation text input**: when its guest console has keyboard focus, Airhand sends text supported by the active Windows keyboard layout as scan codes. Unsupported characters, line breaks and tabs are skipped as a whole; use clipboard sync for Chinese or other text the layout cannot type.
- `PortableOperatingSystem != 0` (Windows To Go flag in `HKLM\SYSTEM\CurrentControlSet\Control`) disables Media Foundation hardware encoders, causing Media Foundation-dependent GPUs (Intel, Qualcomm, NVIDIA AV1, or GPUs without native NVENC/AMF DLLs) to fall back to software OpenH264 when no native hardware encoder is available; native NVENC (NVIDIA H.264/H.265) and AMF (AMD H.264/H.265/AV1) are unaffected. Reset to `0` and reboot if not booting from USB.
- Clipboard folders enforce a 259-char relative path cap and skip links; service file-list transfers require the tray process to be running (text and bitmaps sync without it). Debug builds run in the tray (no UAC/lock-screen access).
- [Virtual display](usage.md#virtual-display) (MttVDD, needed for monitor-off fallback, physical display isolation, and custom displays) requires all-users install on x64 (SignPath Foundation cert; blocked on Windows 11 ARM64, coexists with another `Root\MttVDD` like Sunshine via an isolated device instance and temporary `VDDPATH` lease, no HDR). Toggling VDD briefly pauses video and may rearrange windows.
- [Privacy screen](usage.md#privacy-mode) needs no driver but covers only the ordinary desktop (not the lock screen or UAC secure desktop; pointer, system overlays, exclusive fullscreen apps, and other topmost windows may remain visible, and plugging monitors or switching desktops can briefly show the picture); when **Prefer USB HID keyboard and mouse** is enabled and ready, local input also works. Choose physical display isolation for stronger protection. Neither privacy method blocks local `Ctrl+Alt+Del` or lid/power sleep, nor mutes local sound; Modern Standby on battery ends display/sleep power requests 5 min after sleep timeout.
- **Airhand Plus Microphone** stays attached until session end (muted when forwarding is off), takes ~6 s on first Windows setup, and isn't auto-selected as default input.
- **Controller H.265 (HEVC) hardware decode**: the Windows desktop app runs on Edge WebView2 (likewise Edge and Firefox in web mode), whose HEVC decode path goes through Windows Media Foundation and requires the **HEVC Video Extension** (`Microsoft.HEVCVideoExtension`) to be installed before restarting; without it, H.265 is unavailable and the controller falls back to AV1 or H.264 (Chrome in web mode uses D3D11VA directly and does not need the extension).

## macOS

- **Safari microphone**: turn off echo cancellation in the web app (`echoCancellation: { exact: false }`) when using **Airhand Plus Microphone** on Safari 27.2.
- Requires manual Screen Recording & Accessibility grants (macOS 15+ periodically re-prompts); login window before sign-in isn't accessible (lock screen works).
- Sleeping Macs cannot be woken remotely; [Prevent automatic sleeping](usage.md#host-default) works on AC power only (closed-lid virtual display uses private `CGVirtualDisplay` and must exist before lid close).
- Privacy mode cannot hide the mouse/lock screen on displays without gamma tables (AirPlay/Sidecar/DisplayLink or macOS 26 on M5 Pro/Max / MacBook Neo), nor block secure-input password fields, synthetic events, or power button, and privacy itself does not mute sound.
- **Pause AirDrop (AWDL)**: root LaunchDaemon (`app.airhandplus.awdl`) requires admin auth to install/remove, cannot control a peer iPhone/iPad's AWDL, and may briefly hitch if Finder AirDrop or Universal Control keeps re-enabling AWDL.
- No AV1 hardware encode (uses HEVC); WKWebView cannot lock `⌘Tab`/`⌘Space` in fullscreen; older WKWebView lacking Opus encode/decode automatically uses bundled `libopus-wasm` fallback (mic still needs OS permission); receiving clipboard files uses **Airhand Plus → Receive files to…** (Finder paste is local).

## Linux

- On **Wayland**, host sharing uses `xdg-desktop-portal` (`ScreenCast` + `RemoteDesktop`) and `PipeWire` (`gstreamer1.0-pipewire`): a local user at the host must approve screen selection and input access in the system dialog for each connection (unattended Wayland hosts are not supported unless the desktop environment preserves portal tokens outside the session, and denied or partial RemoteDesktop grants fall back to view-only or partial input).
- Hardware encode via GStreamer (`va` / `nvcodec`) converts to NV12 on CPU first (no zero-copy); AV1 VA-API needs GStreamer 1.24+, NVENC AV1 needs 1.26+. Defaults to display-owning GPU (live-switchable via tray/`gpu`/`AIRHAND_GPU`). VA-API restarts GOP on sustained bitrate changes (max GOP 1024).
- Lock screen cannot be controlled (screensaver grabs input). Clipboard sync relies on X11/XWayland (`DISPLAY`), so pure Wayland sessions without `DISPLAY` skip clipboard sync; file paste requires FUSE (`fusermount3`, `/dev/fuse`; without it text and bitmaps still sync). Controller decoding requires GStreamer plugins (`bad` + `libav`/openh264).

## Web console

- Tab reload/close drops sessions and clears unsaved devices; Firefox lacks auto local→remote clipboard sync; file uploads use drop or paste key, and downloads >1 GiB / non-FS-API ZIP in memory. Non-fullscreen browsers intercept `Ctrl+W`, `Ctrl+T`, etc.

## Android

- **Host**: paired controllers connect silently (with notification); paired peers can only be forgotten all at once; MediaProjection requires user prompt per start (no auto-restart after kill); touch uses Accessibility (less precise in games; arrows/Tab need Android 13+); secure screens/PIN lock render black; Android 10+ blocks background clipboard read (controller→phone only); outgoing files use Android Share (no folders), incoming folders save to Downloads; audio requires Android 10+ and app permission; HEVC/AV1 require hardware codecs.
- **Controller**: 1 device at a time; no A/V sync; TVs are view-only; no background foreground service for long file downloads; HEVC/AV1 require hardware decoders (AV1 unverified on physical device).
