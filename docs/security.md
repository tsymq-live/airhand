# Security

[← Back to README](../README.md) · [简体中文](security.zh-CN.md)

## Relay server and control codes

- **TLS 1.3 & pinning**: QUIC links verify the server's SHA-256 cert fingerprint; if unpinned, clients record TOFU (`[server_trust]` in `config.toml`, Android Settings, `web/data/server-trust.txt`) and reject subsequent changes.
- **Anti-enumeration & rate limits**: Max 20 failed connect attempts per IPv4 / IPv6 `/64` per 10 min with a 400 ms delay; unready hosts answer identically to missing codes. Valid-code connects are limited to 6/min per IP to the same host (`AIRHAND_CONNECTS_PER_MINUTE`). Reclaiming a code requires its server-issued secret (stored hashed in `airhand.db`); fresh codes are capped at 30 / 10 min per IPv4 / `/48` (`AIRHAND_NEW_CODES_PER_IP`).
- **Resume tokens**: Two-part tokens (server signature over code + HMAC with host secret) let clients reconnect or wait on offline hosts without consuming guessing limits. Revoked immediately on `Release` (retired 7 days, `RETIRED_HOLD`, purged at 180 days) or `Rekey` ("Disconnect all controllers").
- **Resource bounds**: Max 128 concurrent connections/IP (`AIRHAND_MAX_CONNS_PER_IP`), bounded relay QUIC windows (4 MiB/stream, 16 MiB/conn), and per-stream `AIRHAND_MAX_FILE_SIZE` (50 MiB default; resource cap, not a security boundary).
- **Local secret protection & privileges**: DPAPI-encrypted in `config.toml` on Windows (SYSTEM vs user account); `0600` on macOS/Linux. Windows all-users service runs as SYSTEM (installed strictly in Program Files), granting full admin control to authenticated controllers. Hosts always see connected peers in tray/notifications and can kick or rotate codes.
- **Clipboard files**: Only the latest two offered selections are served; segments disallow `..`, separators, and symlinks (`O_NOFOLLOW`). Windows SYSTEM service reads/writes files via the signed-in user's tray process.

## End-to-end encryption

Sessions layer E2EE over relay TLS (`crates/airhand-proto/src/handshake.rs`):

- **Noise + AES-256-GCM**: X25519 / ChaCha20-Poly1305 / BLAKE2s Noise handshake on the control lane derives per-lane, per-direction AES-256-GCM keys with sequential (control/bulk) or replay-windowed (video/audio) counters and exact `SESSION_VERSION` verification. Any tampering/replay drops the session.
- **Identity & safety code**: Controllers pin each host's long-term public key (`host_key`); key changes refuse auto-reconnect and require re-entering the current pairing code. First-time peers compare the 6-digit **safety code** in the UI.
- **Pairing & same-account access**: Anonymous hosts never admit by control code alone. Unpaired peers authenticate out-of-band via the 6-digit pairing code using SPAKE2 (`airhand_link::host::pairing`, locked after 5 failures until rotated). Optionally, hosts bound to an account can enable **same-account pairing-free access**, verified by the relay in signaling v11+ and immediately revocable via `DeviceUnbound` / `RefreshAuth`.
- **Replay protection**: 1-RTT Noise IK reconnects wait for the controller's first encrypted confirmation frame (10 s timeout) before showing the peer in tray/notifications.
- **Metadata visibility**: The relay sees participants (codes, bound user IDs, IPs, names/OS) and traffic timing/frame sizes, never plaintext.
- **Direct path**: Uses the exact same E2EE ciphertext over mutual TLS between ephemeral throwaway certs whose fingerprints are exchanged inside the encrypted control lane (only after admission; LAN IPs never pass through the relay).
- **Desktop & web console**: Desktop console connects over `127.0.0.1` WebSocket with a per-launch token and Origin check. Web console terminates E2EE in `airhand-web`.

## Account authentication and E2EE isolation

- Control plane (**TCP 8091**) hashes passwords with **Argon2id**, stores bearer (`ahs_*`), device binding (`ahd_*`), and exchange tickets as **SHA-256 hashes** in `airhand.db`, and uses cert pinning/TOFU or OS CA roots.
- OAuth (Google/GitHub/WeChat) uses `state` + PKCE (`S256`) and single-use `POST /api/auth/ticket/exchange`.
- Account sign-in never uploads E2EE private keys (`config.toml` / mobile private storage / `controller-key.txt`); guest relay throttling operates purely on ciphertext forwarding.

## Privacy mode

- Guards remote work by hiding the local desktop and by default blocking local input (only after handshake confirmation). Configure per host in Settings → Security (`privacy_mode`, `privacy_on_start`, and Windows `privacy_saver` / `privacy_saver_usb` in `config.toml`, including Disallow or automatic on start).
- The Windows privacy screen (`privacy_saver = true`, optional on Windows 10 2004+) covers only the ordinary desktop (lock screen and UAC prompts may remain visible; choose physical display isolation for stronger protection). Optional custom images are re-encoded in the tray WebView and stored at a fixed `airhand-privacy.png` path next to `config.toml` (readable/replaceable by local users on all-user installs — avoid sensitive images).
- “Prefer USB HID keyboard and mouse” (`privacy_saver_usb = false` by default) applies only to the privacy screen: if enabled on the host, local input works whenever USB HID is ready and controllers are warned (`screenOnly`). Leave it off when local input must remain blocked.
- Automatically ends when sessions close (or 30 s after drops; immediately on local input during drop grace), restoring monitors/covers; if `lock_on_end` is enabled (off by default) the screen is **locked first**.
- Windows isolation uses transient CCD configs (never `SDC_SAVE_TO_DATABASE`) with crash recovery; macOS uses per-process gamma tables, excluding black windows, and a `CGEventTap` (removed on exit/crash; cannot block secure-input password fields or synthetic events — see [Limitations](limitations.md#macos)).

## Device actions

- From [My devices](android.md#phone-remote) on Android, controllers with a pinned host key can issue one-shot screen lock, restart, shutdown, or Android power-menu requests without opening a terminal. Disabling "Allow remote terminal" does not revoke this permission; use "Forget paired controllers" or unbind/turn off same-account access on the host to revoke it.
- Each request requires explicit UI confirmation, strictly uses Noise IK (`Pattern::Known` with pinned `host_key` — never anonymous or pairing fallback), verifies handshake confirmation, and rechecks active authorization and incoming policy before running once. No screen capture, input, clipboard, file channel, or arbitrary shell command is started, and view-only sessions cannot upgrade to control.

## Remote terminal

- Requires the same pairing/same-account authentication as desktop sessions and runs E2EE.
- Executes as the **signed-in console user** (never SYSTEM on Windows; unavailable at login screen). Disable via tray or `remote_terminal = false` in `config.toml`.
- Resumable up to 30 min only by the original controller public key; "Disconnect all" or disabling terminates immediately.

## Pausing AirDrop during remote control (macOS)

- Root launchd helper `/Library/PrivilegedHelperTools/app.airhandplus.awdl` (`client/src-tauri/src/awdl/helper.c`) listens on `/var/run/app.airhandplus.awdl.sock` (max 16 clients) solely to bring `awdl0` down while sessions run on Wi-Fi.
- Installed via base64 arguments in the admin prompt (no world-writable staging files). Disable via menu, System Settings Login Items, or [Uninstalling](usage.md#uninstalling).

## Web console

- Browser mutations under `/api/web/*` require same-origin checks + `X-Airhand-Web: 1`.
- Each browser gets an isolated `HttpOnly`, `SameSite=Lax`, `Secure` cookie (`airhand_web_sid`) mapped in memory to its own account token (all tabs share the service `controller-key.txt` E2EE identity). Optional `AIRHAND_WEB_PASSWORD` adds a rate-limited Basic auth gate (`HttpOnly`, `SameSite=Strict`).
