# 部署：中转服务器与网页控制台

[← 返回 README](../README.zh-CN.md) · [English](deploy.md)

## 中转服务器

监听 **UDP 4433**（QUIC 信令/中转）与 **TCP 8091**（单端口兼顾 HTTP/HTTPS，在 `/` 提供软件官网、在 `/api/*` 提供账号接口、在 `/manage` 提供 `admin/` 管理后台，Compose 默认 1:1 映射宿主机 `TCP 8091`）。首次启动会在 `data/` 下生成自签名证书与 `airhand.db`——**请保留 `data/`**（存证书指纹身份、固定/作废控制码及账号/节点表）。启动后访问 `https://<地址>:8091`（或 `http://`）查看软件官网，访问 `/manage`（`/manage/setup`）完成初始化。请同步升级服务端、`web/` 与客户端（信令 v12 / [帧流](architecture.zh-CN.md#帧流与参考帧失效)），升级前备份 `data/`（库结构升级后无法直接回退）。

| 变量 | 默认值 | 说明 |
|---|---|---|
| `AIRHAND_LISTEN` | `0.0.0.0:4433` | QUIC UDP 监听地址 |
| `AIRHAND_PORT` | `4433` | Compose 映射的 UDP 端口 |
| `AIRHAND_HTTP_LISTEN` | `0.0.0.0:8091` | HTTP/HTTPS 软件官网、控制面与管理后台监听地址（`off`/`disabled`/`none` 关闭） |
| `AIRHAND_HTTP_PORT` | `8091` | Compose 映射的 TCP 端口（更改后同步调整 `AIRHAND_API_URL`） |
| `AIRHAND_HTTP_ROOT` | 自动探测 | 官网与管理后台静态目录（`./admin`、`/usr/share/airhand/admin`、`admin/dist`） |
| `AIRHAND_API_URL` | 空 | 通过 `ServerHello` 通告的控制面公网 URL 与 OAuth 回调基址 |
| `AIRHAND_GITHUB_REPO` | `tsymq-live/airhand` | `GET /api/releases/latest` 拉取全平台安装包信息的 GitHub 仓库（设为 `off`/`disabled`/`none` 可禁用外呼） |
| `AIRHAND_CERT` / `AIRHAND_KEY` | `data/cert.pem`、`data/key.pem`（容器内 `/data/...`） | 自动生成 TLS 证书与私钥 |
| `AIRHAND_HTTP_CERT` / `AIRHAND_HTTP_KEY` | 复用 `AIRHAND_CERT`/`KEY` | 可选控制面独立 HTTPS 证书与私钥 |
| `AIRHAND_CERT_NAMES` | `airhand,localhost` | 自动生成证书的 SAN |
| `AIRHAND_DB` | 证书旁 `airhand.db` | SQLite 数据库；打不开或版本过新则拒绝启动 |
| `AIRHAND_MAX_SESSIONS` | `4` | 单台被控端最大并发控制端数 |
| `AIRHAND_MAX_CONNS_PER_IP` | `128` | 单 IPv4 / IPv6 `/64` 最大并发连接数 |
| `AIRHAND_NEW_CODES_PER_IP` | `30` | 单 IPv4 / IPv6 `/48` 每 10 分钟新控制码上限 |
| `AIRHAND_CONNECTS_PER_MINUTE` | `6` | 单 IPv4 / IPv6 `/64` 每分钟连同一主机上限（`>= AIRHAND_MAX_SESSIONS`） |
| `AIRHAND_MAX_FILE_SIZE` | `50MiB` | 经中转单次粘贴文件上限（`0`、`unlimited`、`512KiB`、`2GiB` 或字节数；直连不限） |
| `RUST_LOG` | `info` | 日志级别 |

镜像（`ghcr.io/tsymq-live/airhand-plus-server`，约 28 MB，distroless）以 root 运行，确保挂载的 `data/` 可写。

**UDP 缓冲区**：服务端申请 8 MiB 收发缓冲，需在宿主机调大内核上限以避免突发丢包：

```bash
sudo sysctl -w net.core.rmem_max=8388608 net.core.wmem_max=8388608
echo -e 'net.core.rmem_max=8388608\nnet.core.wmem_max=8388608' | sudo tee /etc/sysctl.d/90-airhand-plus.conf
```

## 网页控制台（Docker）

在容器中运行控制端并通过单端口 HTTP+HTTPS 提供浏览器控制台（宿主机 `8090` → 容器 `8090`）：

```bash
cd web
AIRHAND_SERVER=relay.example.com:4433 AIRHAND_SERVER_FP=<指纹> docker compose up -d
# 或复制 .env.example 为 .env 后执行 docker compose up -d
```

本机访问 `http://localhost:8090`，远程访问 `https://<地址>:8090`（WebCodecs 需要 HTTPS 或 localhost；自签名证书保存在 `web/data/`）。支持 Chrome/Edge、Safari 16.4+、Firefox 130+。

| 变量 | 默认值 | 说明 |
|---|---|---|
| `AIRHAND_SERVER` | （必填） | 中转地址 `host:port` |
| `AIRHAND_API_URL` | 空（从信令学习） | 代理账号/设备接口时显式指定控制面 URL |
| `AIRHAND_SERVER_FP` | 空 | 中转证书 SHA-256 指纹；留空启用首次信任（`data/server-trust.txt`） |
| `AIRHAND_NAME` | `Airhand Plus Web` | 在被控端托盘显示的名称 |
| `AIRHAND_WEB_IDENTITY` | `controller-key.txt`（`/data/controller-key.txt`） | 服务共用的端到端私钥（权限 `0600`）。各浏览器账号经 `HttpOnly` Cookie + `X-Airhand-Web: 1` CSRF 隔离。端到端加密在此终止（[安全](security.zh-CN.md#端到端加密)） |
| `AIRHAND_WEB_PASSWORD` | 空 | 可选 HTTP Basic 访问密码（用户名任意） |
| `AIRHAND_WEB_PORT` | `8090` | 宿主机映射端口 |
| `AIRHAND_VERSION` | `latest` | 镜像版本（[镜像与升级](#镜像与升级)） |
| `AIRHAND_WEB_CERT_NAMES` | `localhost` | 自动生成证书的 SAN（逗号分隔） |
| `AIRHAND_WEB_CERT` / `AIRHAND_WEB_KEY` | `/data/cert.pem`、`/data/key.pem` | HTTPS 证书路径 |
| `RUST_LOG` | `info` | 日志级别 |

- 每个标签页为独立会话，关闭前如有活跃会话会确认；网络闪断自动重连。
- 浏览器收到画面后才发 ACK，工具栏延迟含服务到浏览器一段，建议贴近浏览器部署。
- 剪贴板：Chrome/Edge 首次询问读取权限，Firefox 仅支持远端→本机。全屏时 Chrome/Edge 锁定系统快捷键（`Win`、`Alt+Tab`）。
- 反向代理：反代到 `:8090`，需转发 WebSocket（`/ws`）并保留 `Host`（或 `X-Forwarded-Host`），支持子路径。
- 镜像（`ghcr.io/tsymq-live/airhand-plus-web`，约 30 MB，distroless/root）需出站 UDP `4433`、出站 TCP（`8091` 或 `AIRHAND_API_URL`）及入站 `8090/tcp`。

## 镜像与升级

每次发布提供 `linux/amd64` 与 `linux/arm64` 镜像：`ghcr.io/tsymq-live/airhand-plus-server`（`docker-compose.yml`）与 `ghcr.io/tsymq-live/airhand-plus-web`（`web/docker-compose.yml`），含版本标签（`0.4.2`、`0.4.2-rc.1`）、次版本标签（`0.4`）和 `latest`。

- **升级**（先备份中转 `data/`）：`docker compose pull && docker compose up -d`
- **固定版本**：在 `.env`（网页控制台为 `web/.env`）写入 `AIRHAND_VERSION=0.4.2`
- **源码构建**：`docker compose up -d --build`
- **直接运行**：`docker run -d --name airhand-plus-server --restart unless-stopped -p 4433:4433/udp -p 8091:8091/tcp -v "$PWD/data:/data" ghcr.io/tsymq-live/airhand-plus-server:latest`
