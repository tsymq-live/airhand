# 安全

[← 返回 README](../README.zh-CN.md) · [English](security.md)

## 中转服务器和控制码

- **TLS 1.3 与证书固定**：QUIC 校验服务器 SHA-256 指纹；未固定时首次信任（`config.toml` 的 `[server_trust]`、Android 设置、`web/data/server-trust.txt`），后续变更直接拒绝。
- **防枚举与限速**：单 IPv4 / IPv6 `/64` 每 10 分钟最多 20 次失败尝试并延迟 400 ms；未就绪主机返回与不存在相同的响应。正确控制码对同一主机限 6 次/分钟（`AIRHAND_CONNECTS_PER_MINUTE`）。取回固定码需服务器签发密钥（库内存哈希）；新码分配限 30 个/10 分钟（IPv4 / `/48`，`AIRHAND_NEW_CODES_PER_IP`）。
- **重连凭证**：由“控制码签名 + 主机密钥派生 MAC”组成，支持断线重连和离线等待且不消耗猜码额度；`Release`（作废保留 7 天 `RETIRED_HOLD`，180 天清理）或 `Rekey`（断开所有控制端）后立即失效。
- **资源限制**：单 IP 并发上限 128（`AIRHAND_MAX_CONNS_PER_IP`）、受限 QUIC 转发窗口（单流 4 MiB / 连接 16 MiB）及单流 `AIRHAND_MAX_FILE_SIZE`（默认 50 MiB；属资源兜底非安全边界）。
- **本地密钥保护与权限**：Windows `config.toml` 按 SYSTEM 或用户账户 DPAPI 加密；macOS/Linux 权限 `0600`。Windows 全用户服务以 SYSTEM 运行（限定 Program Files 目录），授权控制端拥有管理员权限；被控端托盘/通知随时可见并可踢下线或换码。
- **剪贴板文件**：仅提供最近两次公告，严检路径段并拒绝越级及符号链接（`O_NOFOLLOW`）；Windows 服务通过登录用户的托盘进程读写。

## 端到端加密

会话在中转 TLS 之上叠加端到端加密（`crates/airhand-proto/src/handshake.rs`）：

- **Noise + AES-256-GCM**：控制通道经 X25519 / ChaCha20-Poly1305 / BLAKE2s Noise 握手派生分通道、分方向 AES-256-GCM 密钥，校验严格序号（控制/大块）或防重放窗口（音视频）并精确匹配 `SESSION_VERSION`，任何篡改或重放立即断开。
- **身份固定与安全码**：控制端记住被控端公钥（`host_key`），变更时中止重连并强制重新配对。首次连接可核对 6 位**安全码**。
- **配对与同账号免配对**：匿名主机绝不凭控制码放行；未配对端须通过 6 位配对码走 SPAKE2 认证（不经过服务器，错 5 次暂停直至换码，`airhand_link::host::pairing`）。绑定同账号且开启免配对的主机由信令校验身份，解绑或吊销会话时通过 `DeviceUnbound` / `RefreshAuth` 即时收回。
- **防重放**：1-RTT Noise IK 重连在解开控制端首帧加密确认（10 s 超时）前不在被控端 UI 显示且不通知。
- **元数据可见性**：中转仅知连接双方（控制码、账号 ID、IP、设备名/OS）及流量时间与帧大小，不可见明文。
- **直连**：跑完全相同的端到端密文，通过加密控制通道内交换的临时证书指纹做双向 TLS 认证（入站放行后才发候选地址，中转不可见局域网 IP）。
- **桌面与网页控制台**：桌面端经 `127.0.0.1` 随机令牌 WebSocket + Origin 校验通信；网页控制台在 `airhand-web` 处终止端到端加密。

## 账号认证与端到端加密隔离

- 控制面（**TCP 8091**）密码使用 **Argon2id** 哈希；`ahs_*` 会话令牌、`ahd_*` 绑定令牌与一次性票据均在 `airhand.db` 存 **SHA-256 哈希**；传输校验指纹/TOFU 或系统 CA。
- OAuth（Google/GitHub/微信）采用 `state` + PKCE（`S256`）及单次票据交换（`POST /api/auth/ticket/exchange`）。
- 账号登录与云同步不上传端到端私钥（`config.toml` / 移动端私有目录 / `controller-key.txt`）；游客中继限速在转发层执行，不触及明文。

## 防窥模式

- 确认握手后生效，隐藏本机桌面并默认屏蔽本机键鼠；可在**设置 → 安全设置**或 `config.toml` 配置 `privacy_mode`、`privacy_on_start` 及 Windows `privacy_saver` / `privacy_saver_usb`（禁用、手动或连接时自动开启）。
- Windows 隐私屏保（`privacy_saver = true`，Windows 10 2004 起默认）仅遮盖普通桌面（锁屏与 UAC 界面仍可能可见；强保护请选择物理屏幕隔离）。可选自定义图片由托盘 WebView 转码后经固定文件名 `airhand-privacy.png` 保存在安装目录旁（全用户安装时本机其他用户可读写更换，请勿使用敏感图片）。
- 隐私屏保下的“优先使用 USB HID 键鼠”（`privacy_saver_usb`，默认 `false`）启用后，USB HID 就绪时本机键鼠也能操作，控制端会收到提示（`screenOnly`）；需要始终阻止本机操作时请保持关闭。
- 会话正常结束或断线 30 秒后（期间本机输入则立即结束）恢复显示器或撤掉屏保；打开 `lock_on_end`（默认 `false`）时**先锁屏再恢复**。
- Windows 物理隔离使用临时 CCD 配置（不写入显示数据库）并在崩溃重启后恢复；macOS 使用进程级 gamma 表、排除采集的黑窗和 `CGEventTap`（退出即恢复；不拦截安全输入密码框及本机程序合成事件，见[已知限制](limitations.zh-CN.md#macos)）。

## 设备操作

- 在 Android 的[我的设备](android.zh-CN.md#手机远程)中，已记住对方主机公钥的控制端可发送一次性锁屏、重启、关机或 Android 电源菜单请求，无需打开终端。关闭“允许远程终端”不会撤销此项权限；如需回收请在被控端执行“忘掉已配对的控制端”，或解绑/关闭同账号免配对。
- 每次请求都需要界面单独确认，强制走携带已固定 `host_key` 的 Noise IK（绝不退回匿名或临时配对），在解开本次握手确认帧并复核授权与来访策略后仅执行一次；不会启动画面采集、键鼠注入、剪贴板、文件通道或任意命令行，也不会将仅观看会话升级为控制。

## 远程终端

- 需同等配对或同账号授权且全程端到端加密；可在托盘或 `config.toml`（`remote_terminal = false`）关闭。
- 始终以**当前登录用户**身份运行（Windows 服务下亦不提权至 SYSTEM，未登录时不可用）。
- 断线后仅原控制端公钥可在 30 分钟内接回；断开全部或关闭开关立即终止。

## 远程控制时暂停隔空投送（macOS）

- root helper `/Library/PrivilegedHelperTools/app.airhandplus.awdl`（`client/src-tauri/src/awdl/helper.c`）监听 `/var/run/app.airhandplus.awdl.sock`（最多 16 连接），仅在 Wi-Fi 远程期间关闭 `awdl0`。
- 安装时参数内嵌 base64 传给管理员脚本（不经临时文件）；可在菜单、系统登录项或[卸载](usage.zh-CN.md#卸载)移除。

## 网页控制台

- `/api/web/*` 写操作强校验同源与 `X-Airhand-Web: 1` 头防 CSRF。
- 每个浏览器通过 `HttpOnly` / `SameSite=Lax` / `Secure` Cookie（`airhand_web_sid`）在服务端内存隔离账号会话（端到端密钥 `controller-key.txt` 由实例内标签共用）。可选 `AIRHAND_WEB_PASSWORD` 提供防爆破 Basic 门禁。
