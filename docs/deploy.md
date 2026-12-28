# Deployment: relay server and web console

## Alipay face-to-face QR payments

The account upgrade page lists enabled CNY plans with a price above zero. Checkout amounts come from the server-side plan record. Entitlements are granted only after a verified notification or server-side query; the browser return page is not proof of payment. Re-purchasing the same plan extends its active term.

The upgrade page creates face-to-face orders with `alipay.trade.precreate` and displays the returned Alipay QR code. Admins can configure the production application in **Admin → System Settings → Alipay Face-to-Face Payments**. Saved keys are masked on reads and their plaintext is never returned by the settings API. Production payments require face-to-face product access in Alipay Open Platform. The production gateway is the default. A complete environment credential set takes precedence; otherwise the admin settings are used. Sandbox credentials are not used with the production gateway.

For server deployments that inject credentials as environment variables:

| Variable | Description |
| --- | --- |
| `ALIPAY_GATEWAY` | Defaults to production: `https://openapi.alipay.com/gateway.do`; set to `https://openapi-sandbox.dl.alipaydev.com/gateway.do` only for sandbox testing |
| `ALIPAY_APP_ID` | Signed Alipay application ID |
| `ALIPAY_APP_PRIVATE_KEY` | Application RSA2 private key as Base64 DER, without PEM headers |
| `ALIPAY_PUBLIC_KEY` | Matching Alipay RSA2 public key as Base64 DER, without PEM headers |
| `ALIPAY_SELLER_ID` or `ALIPAY_SELLER_EMAIL` | Expected payee, checked against notifications and query results |
| `ALIPAY_NOTIFY_URL` | Required public HTTPS notification endpoint, usually `https://your-domain/api/account/payments/notify` |

The payment client uses Rust HTTP requests and RSA2 signing against Alipay Open Platform. Before enabling production payments, complete merchant signing and enable the face-to-face product, configure application keys, and set a public HTTPS notification URL. The server grants a plan only after signature validation and checks of the app, seller, order number, and amount. Admins can issue full refunds for paid orders; a successful refund revokes the plan if that order still directly owns the active assignment.

[← Back to README](../README.md) · [简体中文](deploy.zh-CN.md)

## Relay server

Listens on **UDP 4433** (QUIC signaling/relay) and **TCP 8091** (dual HTTP/HTTPS serving the official website at `/`, account API at `/api/*`, and `admin/` SPA at `/manage`, mapped 1:1 to host `TCP 8091` by `docker-compose.yml`). Generates self-signed cert/key and `airhand.db` in `data/` on first run — **keep `data/`** (holds cert fingerprint identity, fixed/retired control codes, and account/node tables). Open `https://<host>:8091` (or `http://`) for the website, and `/manage` (`/manage/setup`) to finish initial setup. Upgrade server, `web/`, and clients together (signaling v13 / [frame streams](architecture.md#frame-streams-and-reference-invalidation)); back up `data/` before upgrading as DB migrations prevent downgrade.

| Variable | Default | Description |
|---|---|---|
| `AIRHAND_LISTEN` | `0.0.0.0:4433` | QUIC UDP listen address |
| `AIRHAND_PORT` | `4433` | Compose published UDP port |
| `AIRHAND_HTTP_LISTEN` | `0.0.0.0:8091` | Dual HTTP/HTTPS website, control plane & admin UI (`off`/`disabled`/`none` disables) |
| `AIRHAND_HTTP_PORT` | `8091` | Compose published TCP port (update `AIRHAND_API_URL` if changed) |
| `AIRHAND_HTTP_ROOT` | auto-probed | Website & admin static root (`./admin`, `/usr/share/airhand/admin`, `admin/dist`) |
| `AIRHAND_API_URL` | empty | Public control-plane URL sent in `ServerHello` & used for OAuth callbacks |
| `AIRHAND_GITHUB_REPO` | `tsymq-live/airhand` | GitHub repository queried by `GET /api/releases/latest` for homepage client downloads (`off`/`disabled`/`none` disables upstream fetch) |
| `AIRHAND_CERT` / `AIRHAND_KEY` | `data/cert.pem`, `data/key.pem` (`/data/...` in Docker) | Auto-generated TLS cert/key |
| `AIRHAND_HTTP_CERT` / `AIRHAND_HTTP_KEY` | reuses `AIRHAND_CERT`/`KEY` | Optional separate HTTPS cert/key |
| `AIRHAND_CERT_NAMES` | `airhand,localhost` | SANs for generated cert |
| `AIRHAND_DB` | `airhand.db` next to cert | SQLite DB; startup fails if unreadable or newer schema |
| `AIRHAND_MAX_SESSIONS` | `4` | Max simultaneous controllers per host |
| `AIRHAND_MAX_CONNS_PER_IP` | `128` | Max concurrent connections per IPv4 / IPv6 `/64` |
| `AIRHAND_NEW_CODES_PER_IP` | `30` | Max fresh control codes per IPv4 / IPv6 `/48` per 10 min |
| `AIRHAND_CONNECTS_PER_MINUTE` | `6` | Max connect attempts per IPv4 / IPv6 `/64` per min to same host (`>= AIRHAND_MAX_SESSIONS`) |
| `AIRHAND_MAX_FILE_SIZE` | `50MiB` | Max clipboard paste over relay (`0`, `unlimited`, `512KiB`, `2GiB`, or bytes; direct path unlimited) |
| `RUST_LOG` | `info` | Log level |

The distroless image (`ghcr.io/tsymq-live/airhand-plus-server`, ~28 MB) runs as root so bind-mounted `data/` is always writable.

**UDP buffers**: Server requests 8 MiB socket buffers; raise host kernel caps to avoid video bursts dropping packets:

```bash
sudo sysctl -w net.core.rmem_max=8388608 net.core.wmem_max=8388608
echo -e 'net.core.rmem_max=8388608\nnet.core.wmem_max=8388608' | sudo tee /etc/sysctl.d/90-airhand-plus.conf
```

## Web console (Docker)

Runs the controller in Docker and exposes the React console on one HTTP+HTTPS port (`8090` host → `8090` container):

```bash
cd web
AIRHAND_SERVER=relay.example.com:4433 AIRHAND_SERVER_FP=<fp> docker compose up -d
# or edit .env from .env.example and run: docker compose up -d
```

Access via `http://localhost:8090` locally or `https://<host>:8090` remotely (WebCodecs requires HTTPS or localhost; self-signed cert saved in `web/data/`). Requires Chrome/Edge, Safari 16.4+, or Firefox 130+.

| Variable | Default | Description |
|---|---|---|
| `AIRHAND_SERVER` | (required) | Relay `host:port` |
| `AIRHAND_API_URL` | empty (from signaling) | Explicit control-plane base URL for proxied account/device APIs |
| `AIRHAND_SERVER_FP` | empty | Relay SHA-256 cert fingerprint; empty uses TOFU (`data/server-trust.txt`) |
| `AIRHAND_NAME` | `Airhand Plus Web` | Controller name shown in host tray |
| `AIRHAND_WEB_IDENTITY` | `controller-key.txt` (`/data/controller-key.txt`) | Shared E2EE identity (mode `0600`). Browser accounts are isolated per session cookie (`HttpOnly` + `X-Airhand-Web: 1` CSRF). E2EE terminates here ([Security](security.md#end-to-end-encryption)) |
| `AIRHAND_WEB_PASSWORD` | empty | Optional HTTP Basic gate password (any username) |
| `AIRHAND_WEB_PORT` | `8090` | Published Docker host TCP port |
| `AIRHAND_VERSION` | `latest` | Image tag ([Images and upgrades](#images-and-upgrades)) |
| `AIRHAND_WEB_CERT_NAMES` | `localhost` | SANs (comma-separated) for auto-generated HTTPS cert |
| `AIRHAND_WEB_CERT` / `AIRHAND_WEB_KEY` | `/data/cert.pem`, `/data/key.pem` | HTTPS cert/key paths |
| `RUST_LOG` | `info` | Log level |

- Each tab is a separate session; browser confirms closing active sessions and auto-reconnects on transient drops.
- Frame ACKs wait for browser receipt, so latency reflects relay-to-host + service-to-browser RTT (deploy near browsers).
- Clipboard: Chrome/Edge prompt once for `readText`; Firefox syncs remote→local only. Fullscreen Chrome/Edge lock system shortcuts (`Win`, `Alt+Tab`).
- Reverse proxy: proxy HTTP to `:8090`, forward WebSockets (`/ws`), and preserve `Host` (or `X-Forwarded-Host`). Sub-paths work.
- Image (`ghcr.io/tsymq-live/airhand-plus-web`, ~30 MB, distroless/root) needs outbound UDP (`4433`), outbound TCP (`8091` or `AIRHAND_API_URL` if accounts used), and inbound `8090/tcp`.

## Images and upgrades

Multi-arch (`linux/amd64`, `linux/arm64`) images on GHCR: `ghcr.io/tsymq-live/airhand-plus-server` (`docker-compose.yml`) and `ghcr.io/tsymq-live/airhand-plus-web` (`web/docker-compose.yml`). Tagged by full version (`0.6.0`, `0.6.0-rc.1`), minor (`0.6`), and `latest`.

- **Upgrade** (back up relay `data/` first): `docker compose pull && docker compose up -d`
- **Pin version**: set `AIRHAND_VERSION=0.6.0` in `.env` (`web/.env` for web console)
- **Build from source**: `docker compose up -d --build`
- **Direct Docker run**: `docker run -d --name airhand-plus-server --restart unless-stopped -p 4433:4433/udp -p 8091:8091/tcp -v "$PWD/data:/data" ghcr.io/tsymq-live/airhand-plus-server:latest`
