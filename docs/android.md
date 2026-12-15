# Android (phones / tablets / TVs)

[← Back to README](../README.md) · [简体中文](android.zh-CN.md)

Single APK (`android/`, see [building](building.md#android-apk)) for phones, tablets, and TVs:

| Entry | UI | Capabilities |
|---|---|---|
| Phone / tablet launcher | 3 tabs | **Remote** (control computers/phones) & **Share** (share screen/audio; requires Accessibility for input) |
| TV launcher | TV UI (D-pad remote) | **View only** (computers/phones) |

## Phone: Remote

- **Control / View only / Terminal**: Enter 6 digits (or **Paste code**) and choose **Control**, **View only**, or **Terminal** (saved/cloud device menus also offer **View only**; **Terminal** opens a shell-only session — `claude`, `codex`, builds, see [Remote terminal](usage.md#remote-terminal)). View-only sessions label both host and controller and hide keyboard, touch/trackpad, game keys, nav bar, clipboard, file sharing, mic, privacy mode, and host speaker muting while keeping quality, displays, audio, and A/V sync. First-time peers prompt for the 6-digit pairing code unless bound to the same signed-in account with **Allow pairing-free same-account access**.
- **My devices & cloud sync**: Successful connections save locally and sync bound hosts, cloud devices, **Device Groups**, and live **Online / Offline** status when signed in. Tapping a device opens the selected mode (or pick **Control**, **View only**, or **Open terminal** from its **⋮ More** menu; tapping an offline device waits and auto-connects on return). Unauthenticated users see a guest-throttling notice when enabled by the relay.
- **Device actions**: For saved or bound hosts with a verified host key, open **⋮ More** to **lock screen, restart, or shut down** computers (`Windows`/`macOS`/`Linux`), or **lock screen** (Android 9+) / open the **power menu** on Android hosts with remote input enabled (`Restart`/`Shut down` are disabled on phones; iOS hosts do not support device actions).
  - Each action asks for explicit confirmation and checks saved `host_key` / pairing or same-account authorization over a fresh E2EE handshake; it does not open a desktop or terminal, wait on offline devices, or retry on disconnect. Accepting a request submits it to the remote OS (macOS may prompt on first use to allow Airhand Plus to control System Events).
- **Session menu** (draggable edge button that snaps left/right and shrinks to a thin edge line after a brief pause — hover to expand, or tap/drag either to open/move; optional double-tap for keyboard): shows path/codec/fps/RTT/bitrate, quick actions (keyboard, audio, rotate, disconnect), **Video & display** (stats overlay, auto-rotate, fit, quality presets/codec, multi-display switcher, privacy mode), **Audio** (sound, A/V sync via adaptive jitter buffer), **Mouse & touch**, **Keyboard & input** (extra keys row with sticky modifiers & IME bar, per-OS editable shortcuts, clipboard send/type, phone system actions), **On-screen keys** (game keys, nav bar), and **Gestures**.
- **Files**: Received files land on the clipboard (folders via notification **Save to Downloads**, or `Android/data/<app>/files/Download/Airhand Plus` on Android ≤9). Send files via system **Share → Send to the other device** ([details](usage.md#copying-and-pasting-files)).
- **Input modes** (`Automatic` uses trackpad for computers, touch for phones):
  - **Trackpad**: 1-finger slide moves local cursor, tap/double-tap clicks, hold (~0.35 s, haptic) then slide drags with left button without clicking first, hold then release / 2-finger tap right-clicks, 2-finger drag scrolls, pinch zooms (requests sharper resolution up to native after stopping), 3-finger tap toggles keyboard.
  - **Touch**: drags/taps direct on computers; full multi-touch pass-through on phones (Android 8+ targets; Android 7 single-touch).
  - **External mouse/keyboard**: direct HID mapping; hardware pointer capture on cursor lock / **Mouse lock**, adaptive/linear/smooth wheel options, and per-host **Swap Ctrl and ⌘ Command** for macOS.

### Remote terminal

- **Tabs & multiple hosts**: tap **+** to open an independent terminal (up to 8 per host). Tap a tab to switch, long-press to rename, or press `Ctrl+Tab` / `Ctrl+Shift+Tab` on a hardware keyboard. Each tab preserves its own local draft, command history, and scroll position; return home to open terminals on other computers concurrently.
- **Direct input**: tap the terminal to show the soft keyboard. Hold arrows to repeat; tap `Ctrl` or `Alt` once for the next key, twice to lock, again to release; **Fn** reveals navigation keys, shortcuts, symbols, and `F1–F12`. In short landscape windows the header hides and the keyboard toggle moves onto the key bar.
- **Local editor**: tap the pencil button to compose multi-line drafts (`Enter` inserts a newline locally). **Insert** sends as bracketed paste; **Run** appends Enter. Multi-line text or control characters show a confirmation sheet first (some programs execute on newlines). Up to 40 short single-line commands executed here are kept in session memory only (prefix with a space to skip history; direct input is never stored).
- **Copy & zoom**: swipe to scroll (or tap the bottom button), pinch to resize text, and long-press or tap **Copy** to search/filter the last 2,000 lines, select text, or copy all matching lines (`Ctrl+Shift+C` / `Ctrl+Shift+V` on a hardware keyboard). See also [Remote terminal](usage.md#remote-terminal).

### Game keys

Overlay buttons/sticks for desktop control:
- **Buttons**: keyboard keys, mouse buttons, wheel, up-to-3-key combos, **tap to toggle**, **drag to turn the view**.
- **Joysticks**: 8-way WASD/arrows with hysteresis + edge sprint key, floating center. Empty-space drag turns camera when cursor is hidden.
- **On-screen gamepad**: maps buttons/D-pad/sticks to a virtual Xbox 360 pad with rumble.
- **Layouts & editor**: Shooter, Skills (MOBA/ARPG), Arrow keys, Gamepad (Xbox) templates, plus custom layouts saved per host; dot-grid snap editor with pinch resize and undo.

### Gamepads

Connected Bluetooth/USB/built-in gamepads (plus the on-screen gamepad) plug into Windows/Linux hosts as Xbox 360 controllers with rumble ([Usage → Gamepads](usage.md#gamepads)).

## Phone: Share screen (be controlled)

Tap **Start sharing screen** (prompts for notifications, Android 10+ playback audio capture, and MediaProjection).
- Shows fixed **control code**, **pairing code** (pauses after 5 failures), connected viewer list + safety code notifications, and permission checklist (**Remote control** Accessibility service — Android 13+ sideloads need App info → ⋮ → Allow restricted settings, **Share sound**, **Notifications**, **Run in background**). Signing in automatically binds this device for same-account pairing-free access (and signing out unbinds it).
- Remote input: left click/touch → finger, wheel → swipe, right-click/Esc → Back, middle/Win → Home, `Alt+Tab` → Recents, `Ctrl+C/V/X/A` → clipboard actions.

## Phone: Settings

- **Account**: password sign-in/register, browser login ticket, OAuth (Google/GitHub/WeChat), manual sync, sign out (automatically binds this device on sign-in and unbinds on sign-out).
- **Video & display / Audio / Mouse & touch / Keyboard & input / On-screen keys**: default quality, stats overlay, auto-rotate, sound, A/V sync, input mode, wheel/scroll tuning, double-tap menu keyboard, terminal font size preview / open keyboard on entry / haptic feedback / terminal quick guide, nav bar.
- **Network & device**: server address, SHA-256 fingerprint (empty = TOFU; switching servers clears old account auth), device name, rotate control code, forget paired devices.
- **About & data**: under **Language / 语言**, choose **Follow system** (default), **English**, or **简体中文** (takes effect immediately and syncs with Android 13+ per-app language); also clear local devices, version/protocol, [updates](#updates), and **Crash log** (up to 10 Java/native/ANR exit reasons, local only, copy/shareable).

## Updates

Checks GitHub Releases (`Stable` default or `Pre-release`, max every 6 h automatically) and verifies SHA-256 before handing APK to system installer (requires matching release signature; `.debug` builds open release page). Disabled when `AIRHAND_UPDATE_REPO` is unset ([Building → Updates](building.md#updates)).

## TV

- Left: number-key / on-screen code entry. Right: recent devices + cloud **My Bound Hosts / Cloud Devices** with live status (hold OK / Menu to delete). Top-right: account badge & Settings.
- **Settings**: moving with arrow keys never pops up the keyboard. Press OK to edit the device name, or use left/right and OK on **Language / 语言** to choose Follow system, English, or 简体中文, then choose **Save** on the settings page (also includes TV account sign-in/sync and [updates](#updates); opening Settings from a new-version notice focuses the update button directly).
- Fullscreen playback with sound; **OK / Menu** opens the side menu (audio, A/V sync, displays, quality, picture size, fit/fill/stretch, stats, disconnect). **Left/Right** switches displays; **Back** confirms exit. Connected gamepads work with **Select + Start** to open the menu.
- **Picture size** defaults to **Auto crop** (detects black bars on TV, e.g. landscape video inside a portrait phone, and scales without stretching; press OK to switch to Fit, Fill, or Stretch, preserving previous choices).
- **Quality**: move up/down between rows and left/right between options, then press OK to apply and save for future sessions (preset, resolution, FPS, bitrate, adaptive bitrate, and codec, without opening a keyboard).

## Where the data is stored

All config/state (`settings.json`, `devices.json`, `account-store.json`, `host.json`, `pairing.json`, `game.json`, `crashes/`) lives in `/data/data/app.airhandplus.android/files/` (no backup/transfer; deleted on uninstall). Logs go to `logcat`.
