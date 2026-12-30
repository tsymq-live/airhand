# Usage guide

[← Back to README](../README.md) · [简体中文](usage.zh-CN.md)

## Host (default)

Launch Airhand Plus to show the tray/menu-bar icon (grey = offline, colored = connected). Menu items: server status, fixed **control code** (survives restarts/upgrades; retired after 180 days idle), **pairing code** (required for first-time peers unless bound to the same account with pairing-free access; pauses after 5 wrong guesses), connected controllers + **safety code** + **Disconnect all controllers**, **Change control code** (rotates pairing code & forgets peers), **Forget paired controllers**, **Show main window** (top item on macOS), **Start with Windows / Open at login**, **Lock screen when remote control ends** (`lock_on_end`, default off; waits 30 s on drop when enabled), **Allow remote terminal** (`remote_terminal`, default on), **Prevent automatic sleeping** (macOS), **Pause AirDrop during remote control** (macOS), **Encoding GPU**, **Language**, **Uninstall Airhand Plus…** (macOS), **Quit**.

- **Linux**: uses AppIndicator (GNOME needs the AppIndicator extension); falls back to headless logging if unavailable.
- **macOS**: requires **Screen & System Audio Recording** and **Accessibility** permissions (reopen after granting Screen Recording). **Open at login** enables once on first launch from `/Applications` or `~/Applications`. **Prevent automatic sleeping** keeps AC-powered Macs awake (even with lid closed, via standby virtual display) without altering system energy settings. **Pause AirDrop during remote control** installs a root helper (`app.airhandplus.awdl`) to disable `awdl0` on Wi-Fi while active (or set router 5 GHz to channel 149/44, 2.4 GHz to 6).

### Linux

- **X11**: captures and controls monitors directly without per-connection prompts.
- **Wayland**: uses `xdg-desktop-portal` (`ScreenCast` + `RemoteDesktop`) with `PipeWire` and `gstreamer1.0-pipewire`. After a controller connects, the host shows the desktop portal dialog so a local user can choose screen(s) to share and approve keyboard/mouse control (`View only` connections request capture only without input devices). Install a desktop portal backend (such as `xdg-desktop-portal-gnome` or `xdg-desktop-portal-kde`) alongside `pipewire` and `gstreamer1.0-pipewire`. Clipboard sync on Linux uses X11/XWayland (`DISPLAY`).
  In Settings → Security on the Linux host, enable **Remember Wayland sharing permissions** to let a supported portal remember local approval for a paired controller. ScreenCast v4 or RemoteDesktop v2 is required. Viewing and control have separate grants. Turning this option off clears saved approvals.

## Windows installation

The Windows installer always runs as **administrator** (`perMachine`) for all users:
- **Install dir**: `C:\Program Files\Airhand Plus`
- **Host**: `AirhandPlus` SYSTEM service (can control lock screen, sign-in screen, and UAC prompts)
- **Autostart**: at boot
- **Prompt-free default install**: interactive setup skips welcome, directory, and driver confirmation prompts, installs the app/service, **MttVDD** virtual display driver (x64), and **usbip-win2** virtual USB device driver (Windows 10 1903+ x64) by default, and finishes by displaying per-component installation results. With `usbip-win2`, Windows hosts plug a virtual USB HID keyboard/mouse on session start (preferring USB HID once ready, falling back automatically to `SendInput` when missing, not ready yet, while blocking local input, for Unicode text, or for multi-monitor absolute moves; to use USB HID with the privacy screen, see [Privacy mode](#privacy-mode)).
- **Optional switches**: `/P` (passive; forwards to `/S /UPDATE` silent upgrade when already installed, otherwise skips first-time MttVDD prompt), `/S` (silent; in-app auto-updates use `/S /UPDATE`), `/VDD` (force MttVDD under `/P`/`/S`), `/NOVDD` (skip MttVDD), `/NOUSBIP` (skip usbip-win2; ordinary keyboard/mouse control still works via `SendInput`, while gamepads and mic require the driver).

Tray controls the `AirhandPlus` service; **Quit** waits for service shutdown and warns if it cannot be confirmed. With autostart disabled, remote access is available only while the tray is connected in the current session; after sign-out or shutdown (including Windows Fast Startup), reopen Airhand Plus before connecting. `config.toml` sits in `Program Files\Airhand Plus` (edit as admin). Upgrades preserve the install directory, `config.toml`, and open tray state.

### Virtual display

In a desktop or web session, choose a virtual display resolution and use **Rotate display** to swap width and height. When using Auto, wait for the host to report its resolution. Rotation is available when the swapped dimensions fit the supported range. Windows tries to inherit the primary monitor’s scale for each independent virtual display. If Windows does not support per-display scaling, the existing scale is retained.

Bundled **MttVDD** driver (x64; installed by default during interactive setup, or later via `airhand-plus.exe --install-vdd` as admin; when another `Root\MttVDD` device such as Sunshine is present, creates an isolated device instance that reuses/coexists with it and temporarily leases `VDDPATH` on enable):
- **Monitor-off fallback**: enables virtual display when no physical monitor is connected and disables it 2 s after a monitor returns or 30 s after disconnect.
- **Physical display isolation**: optional [Privacy mode](#privacy-mode) method that blanks physical monitors and blocks local input (the privacy screen needs no virtual display driver).
- Settings live in `%ProgramData%\AirhandPlus\VirtualDisplay`. Set Windows lid action to "Do nothing" to operate closed laptops.

Release builds refuse to run uninstalled; `npm run tauri dev` runs in-process with `config.toml` in `target/debug/`.

## Updates

Release builds check GitHub Releases (`Stable` default or `Pre-release`; every 6 h automatically; respects `HTTPS_PROXY` and Windows system proxy), verify SHA-256, and install: Windows runs silent setup, macOS replaces `.app` (preserving TCC permissions when the signing certificate matches and only resetting stale grants when the signing requirement changes), Linux runs `pkexec apt-get install`. Custom builds omit update UI ([Building → Updates](building.md#updates)).

## Configuration file

All persistent settings reside in `config.toml` (Windows also stores an optional privacy screen image next to it as `airhand-privacy.png`):
- **Windows**: install directory (`Program Files\Airhand Plus` or `%LOCALAPPDATA%\Programs\Airhand Plus`)
- **macOS**: `~/Library/Application Support/app.airhandplus.client/config.toml`
- **Linux**: `${XDG_CONFIG_HOME:-~/.config}/airhand-plus/config.toml`

| Key | Description |
|---|---|
| `server`, `server_fp` | Override compiled-in relay `host:port` and SHA-256 fingerprint (`""` = TOFU) |
| `[server_trust]` | Learned TOFU relay fingerprint (delete to re-trust) |
| `autostart` | Windows autostart toggle / macOS first-run login-item marker |
| `language` | `"zh"` or `"en"` (unset follows OS) |
| `security.host_route` | `auto` · `preferDirect` · `relayOnly` |
| `privacy_mode` | `false` blocks both manual and automatic privacy mode on this host (default `true`) |
| `privacy_saver` | Windows: `true` for the privacy screen, `false` for physical display isolation (defaults to the privacy screen on Windows 10 2004+, isolation on earlier versions; Settings → Security; does not override `privacy_mode`) |
| `privacy_saver_usb` | Windows privacy screen: `true` prefers USB HID and lets local input work when ready (`false` by default, blocking local input; does not affect physical display isolation) |
| `privacy_on_start` | `true` enables privacy mode automatically when desktop control starts (default `false`; requires `privacy_mode != false`) |
| `lock_on_end`, `remote_terminal` | Host toggles (`lock_on_end` defaults to `false`, `remote_terminal` to `true`) |
| `terminal_shell` | Custom shell command (Windows) or path (macOS/Linux; restart required) |
| `prevent_sleep`, `pause_awdl` | macOS host toggles (default `false`; `pause_awdl` helper installs via menu) |
| `update_channel`, `check_updates` | `"stable"`/`"prerelease"` and auto-check toggle (`true`) |
| `gpu` | `"auto"`, `"software"`, or device ID (`dxgi:...`, `vaapi:...`, `nvenc:...`, `vt:...`), hot-applied via tray/UI or `AIRHAND_GPU` |
| `hw_encoder`, `vaapi_device` | Legacy Linux options honored when `gpu = "auto"` |
| `[code]`, `[host]`, `[[paired]]` | Fixed control code/secret, encrypted host identity/pairing state, paired controller keys |
| `[controller]`, `[account]`, `[[device]]` | Encrypted controller key, signed-in session + `[account.host_binding]`, up to 50 local saved devices |

**View-only policy.** In Settings → Security, enabling view-only access on a desktop host disconnects interactive sessions, including terminals and remote apps, and blocks device actions. Existing viewers stay connected. The desktop and web toolbar switches modes by closing the current session and connecting again. A refused request leaves the old session closed.

**Terminal recovery.** Keep the terminal tab open after a network interruption. The same controller can resume from its last received byte during the 30-minute retention period. If recovery fails, retry before opening a new shell. Closing the tab normally ends the terminal.

On the desktop host, open **Settings → Security → Host routing**. New incoming sessions use automatic routing by default. Prefer direct gives measured direct paths a 40 ms scoring advantage while retaining loss and queue penalties. Relay only skips direct negotiation for the session and reports `relay_only_by_host` in diagnostics. Existing sessions keep their policy.

Deleting `config.toml` regenerates defaults at startup/runtime while keeping in-memory identity/devices/pairings. On Windows, host secrets use SYSTEM DPAPI and user tokens/saved codes use per-user DPAPI; on macOS/Linux permissions are `0600`.

## Uninstalling

Delete `config.toml` if permanently removing Airhand Plus (it stores control codes).

### Windows

Settings → Apps → Airhand Plus → Uninstall removes service, startup entry, install dir, firewall rules, and temp dirs; optionally tick "Also remove the virtual display driver" (kept disabled by default). Remove `USBip` separately in Settings → Apps if desired.

### macOS

Click menu bar → **Uninstall Airhand Plus…** to clean pending file transfers, root AWDL helper (`/Library/PrivilegedHelperTools/app.airhandplus.awdl`, `/Library/LaunchDaemons/app.airhandplus.awdl.plist`), Core Audio tap/device, login items, TCC permissions (`tccutil reset All app.airhandplus.client`), `~/Library/Application Support/app.airhandplus.client`, caches, crash logs, menu plist, and app bundle. (SIP-protected empty WebKit dirs under `DARWIN_USER_TEMP_DIR` and macOS 26+ `group.com.apple.controlcenter.plist` `trackedApplications` cannot be auto-removed per app; manual commands follow the same order.)

### Linux

```bash
sudo apt remove airhand-plus
rm -rf "${XDG_CONFIG_HOME:-$HOME/.config}/airhand-plus"
# Optional leftover cleanup:
fusermount3 -uz "$XDG_RUNTIME_DIR"/airhand-plus-clip/* 2>/dev/null; rm -rf "$XDG_RUNTIME_DIR"/airhand-plus-run-* "$XDG_RUNTIME_DIR"/airhand-plus-clip /tmp/airhand-plus-webview-*
```

### Android

System uninstall deletes all app-private files ([Where the data is stored](android.md#where-the-data-is-stored)) and the accessibility service.

## Controller

Tray → **Show main window** (or double-click Windows tray icon). Browser-style draggable tabs + **Multi-screen overview** (≥2 sessions), **New connection** (`+` / `Ctrl+T`), **Accounts & cloud sync** (password/ticket/OAuth, host binding, groups, live status, guest throttling notice), and **My devices** (one-click reconnect, offline auto-wait). Shortcuts: `Ctrl+W` close, `Ctrl+Tab`/`1–9` switch, `Ctrl+Shift+T` reopen; fullscreen hides tab bar, reveals the sliding toolbar at your chosen edge (top by default, shrinking to a short line at the edge when moved away; configurable to top/bottom/left/right via the position button next to **Exit full screen** or **Settings → General**, shared across remote desktops, terminals, and separate display windows), and locks OS shortcuts where supported.
- **Windowed system shortcuts (Windows desktop app)**: open **Send shortcut → Send system shortcuts to remote**, pick **When the remote screen has focus**, and click the remote screen to forward `Win` / `Alt+Tab` while windowed (toolbar/other-window focus or holding `Esc` 1 s releases; per connection and its popout windows). **Server status** pill lets you inspect/pin TOFU or change `server`/`server_fp` live.
- **Control vs. View only**: Enter a control code or use a device menu to connect with full **Control** or **View only** (on desktop/web, **New connection** can remember the desktop mode preference without affecting **Terminal**). View-only sessions mark both host and controller as **View only** and block keyboard, mouse, touch, gamepad, clipboard sync/send, file transfer, microphone, remote speaker muting, privacy mode, and virtual display requests, while keeping display switching, separate display windows, view scaling, audio, and A/V sync available.
- **Remote app**: From desktop or web, choose **Remote app** when connecting (or use a saved Windows device's app action or a live Windows desktop session toolbar's window icon) to control one open window on Windows in its own local window; see [Remote app](#remote-app).

- **Quality & view**: Presets from Data saver (`720p/24/1.2M`) to Original (`native/60/30M`) or custom `15–120 fps`, `0.5–100 Mbps`, codec (`AV1 > HEVC > H.264`), adaptive bitrate; **View style** (`Fit window`, `1:1`, `150%–400%` zoom) with **Auto / Scrollbar / Edge scroll**; **Enhance** (Off/Low/Med/High WebGL2 Catmull-Rom + luma sharpening); **Swap Ctrl and ⌘ Command** per Mac host or when a Mac controls a Windows desktop.
- **Updates**: see [Updates](#updates); **Android / iOS**: see [Android](android.md#updates) / [iOS](ios.md#updates).

### Mouse

Remembered per device: **Auto** (absolute local cursor; auto-locks to relative motion when remote hides cursor), **Desktop** (always absolute), **Game** (always locked relative + host-drawn cursor). Hold `Esc` ~1 s to unlock; `Ctrl+Alt+Shift+M` toggles Game mode. **Show my cursor when the picture has one** toggles local cursor during Windows drag software cursors.

### Multiple displays

Switch displays or enable **Show all displays at once** (up to 4 independent streams arranged by remote layout) or pop individual displays into separate windows (toolbar controls stay on main window; in full screen, the popout toolbar appears at your chosen screen edge).

### Copying and pasting files

With clipboard sync on, desktop apps (Windows, macOS, Linux/X11) also sync screenshots and **Copy image** bitmaps automatically as lossless PNGs (`≤32 MiB` encoded, `≤16,384 px` per side, `≤64 MiB` RGBA; obeys `AIRHAND_MAX_FILE_SIZE` over relay; file-manager PNG copies stay ordinary files; web/mobile/file-only clients receive `clipboard.png`). Files/folders copy lazily on paste (`AIRHAND_MAX_FILE_SIZE` over relay; unlimited on [direct path](architecture.md#direct-path)). Web console uploads via `Ctrl+V`/drop and downloads via banner (folder picker on Chrome/Edge, ≤1 GiB in-memory ZIP elsewhere). Android receives via clipboard / **Save to Downloads** and sends via **Share**; macOS uses **Airhand Plus → Receive files to…**. See [Limitations](limitations.md).

### Mute host speakers

Sound menu → **Mute host speakers** (session menu on phone/TV) mutes the host's default output without turning off remote playback; turning off playback or switching tabs does not unmute it. Off by default. Supported on Windows 11 (build 20348+), macOS, and Linux hosts (not view-only or mobile hosts). Last active controller releasing or disconnecting restores the prior mute state (reconnects re-request mute; brief audio may play in between). See [Limitations](limitations.md#general).

### USB video

Click the camera on the remote desktop toolbar. Both switches are off by default and reset on switching connections, disconnect or reconnect. Install the driver **where the camera should appear**: usbip-win2 on Windows, or `vhci-hcd`, `uvcvideo` and USB/IP attach privileges on Linux. The unprivileged `uinput` backend cannot attach cameras.

- **Send this computer’s camera** requires support on both ends and control permission. Choose **Airhand Camera** in the remote app. The controller captures and sends encrypted 720p video at up to 30 fps only while an app reads it. The desktop console skips the extra permission prompt, but your operating system may still ask for access. On the web, your browser manages camera permissions and needs a secure context and WebCodecs. Switching to view-only stops forwarding.
- **Use the remote screen as a local camera** is available on Windows and Linux desktop consoles. Add a Video Capture Device in OBS and choose **Airhand Screen** with device defaults. It includes the first remote display, not the toolbar, local pointer or other windows. The initial resolution is retained (up to 1080p60); later changes are scaled to fit. Minimizing the console does not pause the output. Decoded pixels stay local, with no second network stream.

Other apps with camera access can also read these devices. Allow a few seconds for first-time setup. Each direction can be used by one connection at a time. For voice, enable the microphone separately.

### Microphone

Toolbar mic toggles forwarding (`getUserMedia` AEC/NS/AGC → 48 kHz mono Opus) to **Airhand Plus Microphone** on Windows (`usbip-win2`), macOS 14.2+, or Linux (PipeWire). Exclusive to one controller at a time; Windows keeps the virtual mic attached silently between toggles until disconnect.

### Privacy mode

Toolbar shield (mobile menu switch) hides the remote desktop locally and by default blocks remote input (Settings → Security or `config.toml` can choose **Disallow** via `privacy_mode = false`, **Turn on manually** by default, or **Turn on when remote desktop starts** via `privacy_on_start = true`). On **Windows hosts**, choose **Privacy method** in **Settings → Security**: **Privacy screen** (default on Windows 10 2004+, no driver required, keeps display layout/resolution intact with a black screen or optional ≤32 MiB PNG/JPEG/WebP image saved as `airhand-privacy.png` next to `config.toml`; disconnect custom virtual displays first; does not cover the lock screen, UAC prompts, cursor, or some topmost windows) or **Physical display isolation** (default on earlier Windows versions, requires all-users + MttVDD, blanks physical monitors cleanly including lock screen and UAC prompts, though switching may move windows). Under **Privacy screen**, you can also opt into **Prefer USB HID keyboard and mouse** (`privacy_saver_usb = true`, requires `usbip-win2`): once USB HID is ready, the screen stays covered while local input also works and controllers see a warning (`screenOnly`), falling back to local input blocking + software input if USB is lost, waiting to reconnect, or on the secure desktop. Turns off automatically on disconnect (or 30 s after drop, sooner on remote local input), locking the remote screen first only if `lock_on_end` is enabled (off by default) ([limitations](limitations.md)).

### Gamepads

Forwards up to 4 controllers (and mobile [Game keys](android.md#game-keys)) as wired Xbox 360 pads with rumble to Windows (`usbip-win2`, installed by default; skip with `/NOUSBIP`) and Linux (`vhci-hcd` or `/dev/uinput` udev rule `KERNEL=="uinput", SUBSYSTEM=="misc", TAG+="uaccess", OPTIONS+="static_node=uinput"`). Persists 30 s across drops.

### Screen annotations

From the desktop app or web console, connect to a Windows, macOS or Linux (X11) desktop. Click the pencil **Annotate screen**. Choose the pen, line, arrow, rectangle or ellipse and drag on the picture. You see a local preview as you drag. Release to show the mark on the host's screen. For arrows, drag from the tail to the point you want to highlight.

- Change the color or stroke width, or move the toolbar to the opposite edge. **Ctrl+Z** (**⌘Z** on Mac) undoes the last stroke. The trash button clears this session's marks.
- Drawing won't send clicks to the host. The person at the host can still use the windows underneath. Marks stay in place when windows move and don't modify files. Each stroke stays on the display it started on, including in separate display windows.
- Click **End annotation** or press **Esc** to clear the marks and resume control. During a drag, the first **Esc** cancels just that stroke. Switching displays, switching to view only or disconnecting also clears the marks.

Annotations aren't available in view only, privacy mode, or remote apps. If the pencil is missing, check that both ends are up to date and that the host desktop is supported.

### Remote app

On desktop, the separate window follows the remote app when it minimizes and restores. A window you minimized locally stays minimized.

From the desktop or web console, control **one already-open window** on a Windows host. Both ends need an updated Airhand Plus. The host needs Windows 10 (1903 or later) or 11 with Windows Graphics Capture support. Both installation types work. Sign in to Windows and unlock the host desktop first. Window capture runs as the signed-in user even with an all-users installation.

1. On **Connect** or **New tab**, choose **Remote app**, enter the control code and pairing code if prompted, and select **Remote app** (or click the app action on a saved Windows device). The window icon in a live Windows desktop session toolbar starts a **separate** app session, leaving that desktop connected.
2. Search by window title and click a result, or press Enter for a single match. Open an app on the host and click **Refresh** if needed. By default the app opens in a separate local window. Turn off **Open in a new window** to use the tab instead. Blocked popups also fall back to the tab.
3. Move or minimize the local window using its title bar, or resize it to scale the picture. Closing the local window returns the picture to the tab; closing the tab disconnects. The close button **inside the picture** closes the actual remote window. Use **Switch app** in the tab to choose another window, or open more app sessions for the same host.

An app session starts without streaming the desktop. It sends the list of window titles and sizes, then captures only the selected window, even if covered. You can restore a minimized remote window. Closing it, locking Windows, or reconnecting requires a fresh selection, never a fallback to the desktop. Separate menus, dialogs, and new windows aren't part of the picture; try selecting a titled dialog separately. Capture-protected windows may be unavailable or black.

**This is a viewing mode, not an access restriction.** The app still runs on the remote PC and shares its mouse, keyboard, and foreground focus. If Windows denies activation, ask the host user to bring the window forward. System audio, A/V sync, clipboard sync, host mute, privacy mode, and virtual peripherals are off for app sessions. Only pair with controllers you trust to access the whole device.

### Remote terminal

Click **Terminal** on connect or device list (or **⋮ More → Open terminal** on Android) to open a user-session shell (Windows ConPTY helper / macOS & Linux login shell; custom via `terminal_shell`) without streaming video. Paired/same-account auth only; toggle **Allow remote terminal** in tray. Survives 30-min drops (1 MiB backlog); `Ctrl+C` copies selection or sends SIGINT. Mobile clients render natively with up to 8 independent tabs per host across multiple hosts concurrently (`+` new tab, hold tab to rename, green dot for unread output, `Ctrl+Tab` / `Ctrl+Shift+Tab` on external keyboard; closing a home card ends all tabs for that host), sticky key bar, touch scroll, pinch font size, copy filter/selection sheet (Android also includes a multi-line local command editor with session history), and keyboard overlay without resizing the remote PTY.

## Wake-on-LAN

Update the server, controller and both desktop hosts. Bind both hosts to the same account and enable magic-packet wake in the target firmware and network driver. Let both hosts connect before putting the target to sleep. Keep another Windows, macOS or Linux host online on the same LAN. It can relay packets even if its own adapter cannot wake it.

Choose **Wake** next to the offline computer in **My devices**. The controller can be outside the LAN. A sent receipt confirms a local UDP port 9 broadcast. Wait for the device to come online to confirm success. Try wired Ethernet and sleep first. Shutdown support depends on hardware and power settings. Linux detection requires readable `ethtool` wake settings. Wireless isolation and broadcast filtering can block delivery.

Bound hosts report LAN identifiers derived from gateway MAC and private IPv4 subnet, plus wake-enabled adapter MACs over encrypted signaling. The server stores the last target report with the device record and removes it when the record is deleted.

## Language

Supports **English** and **Simplified Chinese** (follows OS unless overridden in tray/console and saved to `config.toml` `language`). Remote/server notices render in your local language; logs are always English.
