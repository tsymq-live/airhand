# 构建

[← 返回 README](../README.zh-CN.md) · [English](building.md)

客户端默认内置**中转地址与证书指纹**，请先[部署中转服务器](deploy.zh-CN.md#中转服务器)。

## 桌面客户端

### 依赖

| 系统 | 需要 |
|---|---|
| 所有系统 | stable Rust（edition 2024）、Node.js 20+、CMake（编译 libopus） |
| Windows | Windows 10/11（缺失 WebView2 时安装程序自动下载） |
| macOS | macOS 13+、含 macOS 14.2+ SDK 的 Xcode 命令行工具（`xcode-select --install`）、CMake（`brew install cmake`） |
| Linux | Tauri/GTK、PulseAudio、PipeWire 与 GStreamer 开发库及插件： |

```bash
sudo apt install build-essential cmake pkg-config libssl-dev libwebkit2gtk-4.1-dev \
  libayatana-appindicator3-dev librsvg2-dev libxdo-dev libpulse-dev libpipewire-0.3-dev \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav
```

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

- `--bundles app` 仅生成本机架构 `.app`。
- 跨机分发临时签名版需先执行 `xattr -dr com.apple.quarantine "/Applications/Airhand Plus.app"`。
- 重编译会改变临时签名导致需重授权限（可在 `client/src-tauri/tauri.macos.conf.json` 配置 `signingIdentity`）。启用 Hardened Runtime（`client/src-tauri/Entitlements.plist`，含麦克风权限）。

## Android（APK）

需 JDK 17+、Android SDK 35、NDK 27、Rust Android 目标、`cargo-ndk` 及 `client/node_modules`（供终端页面使用 xterm.js）：

```bash
sdkmanager "platforms;android-35" "build-tools;35.0.0" "ndk;27.2.12479018"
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
