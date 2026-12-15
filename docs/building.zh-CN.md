# 构建

[← 返回 README](../README.zh-CN.md) · [English](building.md)

客户端默认内置**中转地址与证书指纹**，请先[部署中转服务器](deploy.zh-CN.md#中转服务器)。

## 桌面客户端

### 依赖

| 系统 | 需要 |
|---|---|
| 所有系统 | stable Rust（edition 2024）、Node.js 22.18+、CMake（编译 libopus） |
| Windows | Windows 10/11（缺失 WebView2 时安装程序自动下载） |
| macOS | macOS 13+、含 macOS 14.2+ SDK 的 Xcode 命令行工具（`xcode-select --install`）、CMake（`brew install cmake`） |
| Linux | Tauri/GTK、PulseAudio、PipeWire 与 GStreamer 开发库及插件： |

```bash
sudo apt install build-essential cmake pkg-config libssl-dev libwebkit2gtk-4.1-dev \
  libayatana-appindicator3-dev librsvg2-dev libxdo-dev libpulse-dev libpipewire-0.3-dev \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav
```

若需在 Wayland 会话作为被控端运行，还需在运行环境中安装 `pipewire`、`gstreamer1.0-pipewire`、`xdg-desktop-portal` 及对应桌面门户后端（如 `xdg-desktop-portal-gnome`、`xdg-desktop-portal-kde`）。

### 服务器地址和证书指纹

构建时通过 `AIRHAND_SERVER`（默认 `127.0.0.1:4433`）与 `AIRHAND_SERVER_FP`（64 位十六进制，允许 `:` 和空格，格式错误阻断构建）注入，或修改 `client/src-tauri/src/config.rs`。安装后 `config.toml` 中的 `server` / `server_fp` 优先（[配置文件](usage.zh-CN.md#配置文件)）。

> [!NOTE]
> `AIRHAND_SERVER_FP` 留空将启用首次信任（`[server_trust]`）；正式分发请固定指纹。

### 自动更新

构建时通过 `AIRHAND_UPDATE_REPO=owner/repo` 指定检查发布的仓库（发布工作流设为当前仓库；未设置则禁用更新，避免自建版被官方包覆盖）。格式错误阻断桌面与 Android 构建；Android 覆盖升级需同一签名密钥。

### 构建

```bash
cd client && npm install
export AIRHAND_SERVER=relay.example.com:4433 AIRHAND_SERVER_FP=<指纹>   # PowerShell: $env:...
npm run tauri build
```

产物位于 `client/src-tauri/target/release/`：
- Windows：`bundle/nsis/AirhandPlus_<版本>_x64-setup.exe`
- macOS：`bundle/macos/Airhand Plus.app`（约 8 MB）、`bundle/dmg/AirhandPlus_<版本>_<架构>.dmg`
- Linux：`airhand-plus`（约 10 MB）、`bundle/deb/AirhandPlus_<版本>_amd64.deb`

### Windows 说明

- 安装包固定以管理员权限全用户安装系统服务并默认安装虚拟设备驱动，无需前置确认即展示安装结果（[Windows 安装版](usage.zh-CN.md#windows-安装版)，脚本见 `client/src-tauri/windows/hooks.nsh`）。
- 离线打包 MttVDD（`client/src-tauri/windows/vdd/`，勿改动以保留签名）与最小签名版 usbip-win2 驱动（`client/src-tauri/windows/usbip/`；见[虚拟显示器](usage.zh-CN.md#虚拟显示器)、[手柄](usage.zh-CN.md#手柄)）。
- 发布版需安装后运行；静态链接 CRT（免 VC++ 运行库）；延迟加载 Media Foundation（Windows N 自动回退软件编码）。

### macOS 说明

- `--bundles app` 仅生成本机架构 `.app`。启用 Hardened Runtime（`client/src-tauri/Entitlements.plist`，含 `com.apple.security.device.audio-input` 麦克风权限）。
- 本地默认使用临时签名（`client/src-tauri/tauri.macos.conf.json` 中的 `signingIdentity: "-"`），重编译会改变 `cdhash` 导致需要重授权限；本地开发可通过 `APPLE_SIGNING_IDENTITY` 环境变量（或在配置里修改 `signingIdentity`）指定固定签名身份。
- 发布工作流（[`.github/workflows/release.yml`](../.github/workflows/release.yml) + [`.github/scripts/macos-signing.sh`](../.github/scripts/macos-signing.sh)）按 GitHub Secrets 自动选择三种签名模式：
  1. **Apple Developer ID + 公证**（最高优先级）：配置 `APPLE_CERTIFICATE`（`.p12` 的 base64）与 `APPLE_CERTIFICATE_PASSWORD`（可选 `APPLE_SIGNING_IDENTITY`、`APPLE_TEAM_ID`，未设则自动识别证书中的 `Developer ID Application` 与 Team ID 供 AWDL 助手校验）。若同时配置 App Store Connect API 密钥（`APPLE_API_KEY`、`APPLE_API_ISSUER`、`APPLE_API_PRIVATE_KEY`）或 Apple ID 凭据（`APPLE_ID`、`APPLE_PASSWORD`），将自动公证并装订 `.app` 与 `.dmg`，可免 `xattr` 直接打开且跨版本保留所有权限。
  2. **固定自签名代码签名证书**（免费，保留升级权限）：无 Apple 开发者账号时，配置 `MACOS_CERTIFICATE` 与 `MACOS_CERTIFICATE_PASSWORD`。用下方命令一次性生成长期证书（默认 20 年）并离线妥善备份 `.p12` 与密码（**切勿提交到 Git**；若丢失或更换证书，所有 macOS 用户需重新授权一次）：
     ```bash
     MACOS_CERTIFICATE_PASSWORD='<强密码>' bash .github/scripts/macos-signing.sh new ~/airhand-macos-signing.p12
     ```
     按脚本提示将 `.p12` 的 base64 存入 `MACOS_CERTIFICATE`、密码存入 `MACOS_CERTIFICATE_PASSWORD`。此后每次版本更新签名要求均保持为 `identifier "app.airhandplus.client" and certificate root = H"..."`，应用内自动更新与手动替换 `.app` 均自动保留权限；但因未经过 Apple 公证，首次从浏览器手动下载 `.dmg` 安装后仍需执行一次 `xattr -dr com.apple.quarantine "/Applications/Airhand Plus.app"`（应用内自动更新不带 quarantine 属性，可直接重启）。
  3. **临时签名（ad-hoc）回退**：未配置任何证书密钥时回退为 `signingIdentity: "-"`，每次重装/更新均需重新授予隐私权限，且手动下载后需执行 `xattr -dr com.apple.quarantine "/Applications/Airhand Plus.app"`。
- **从旧版临时签名迁移到证书签名**：首次切换到固定证书时，由于签名要求变化，需**最后一次**重新授权。应用内自动更新会自动执行 `tccutil reset All app.airhandplus.client` 清理旧记录；若通过 `.dmg` 手动覆盖安装后系统设置开关仍显示开启但实际无权限，可执行一次 `tccutil reset All app.airhandplus.client`（或在「系统设置 → 隐私与安全性」中用 `-` 删除旧条目）后重新授权即可，后续更新不再提示。

## Android（APK）

需 JDK 17+、Android SDK 35、NDK 27、Rust Android 目标、`cargo-ndk` 及 `client/node_modules`（供终端页面使用 xterm.js）：

```bash
sdkmanager "platforms;android-35" "build-tools;36.0.0" "ndk;27.2.12479018"
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-ndk
(cd client && npm ci --omit=dev --ignore-scripts)
cd android
export AIRHAND_SERVER=relay.example.com:4433 AIRHAND_SERVER_FP=<指纹>
./gradlew assembleRelease   # 或 assembleDebug（.debug 后缀）；-Pairhand.abis=arm64-v8a 编单架构
```

输出 `android/app/build/outputs/apk/release/AirhandPlus-<版本>-release.apk`（约 12 MB）。需设置 `ANDROID_HOME`（或 `local.properties`）。发布签名使用 `AIRHAND_KEYSTORE`、`AIRHAND_KEYSTORE_PASSWORD`、`AIRHAND_KEY_ALIAS`、`AIRHAND_KEY_PASSWORD`（未设则用调试签名）。

## 中转服务器与管理后台（`server/` + `admin/`）

```bash
(cd admin && npm ci && npm run build)
cargo build --release -p airhand-server
```

`airhand-server` 从 `AIRHAND_HTTP_ROOT` 或按序探测 `./admin`、`/usr/share/airhand/admin`、`admin/dist` 提供静态资源；根目录 `Dockerfile` 打包上述产物并暴露 `4433/udp` 与 `8091/tcp`。
