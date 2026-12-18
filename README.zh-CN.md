<p align="center"><img src="assets/icon.svg" width="80" alt="Airhand Plus"></p>

<h1 align="center">Airhand Plus</h1>

<p align="center"><b>低延迟远程桌面</b> · QUIC 传输 · 硬件编解码 · 最高 120 fps<br>Windows · macOS · Linux · Android · iOS · 浏览器<br><a href="README.md">English</a> · <b>简体中文</b></p>

---

Airhand Plus 将**被控端**与**控制端**合二为一，通过自建**中转服务器**（单机或中心 + 多边缘中继）以 6 位**控制码**或登录账号绑定主机实现连接。

> [!NOTE]
> **开发中（0.6.0）：** 中转/边缘节点、客户端与 `airhand-web` 需基于同一 **v13** 版本构建（`SIGNAL_VERSION = 13`、`SESSION_VERSION = 3`），视频每帧独占一条 QUIC 流。[协议版本](docs/development.zh-CN.md#协议版本)

## 性能

- **硬件编解码**：被控端使用 GPU 编码（Windows Media Foundation NVENC/QSV/AMF 含独立子进程探测与双向格式回退、macOS VideoToolbox、Linux GStreamer VA-API/NVENC、Android MediaCodec；软件回退 OpenH264），控制端 GPU 解码（WebCodecs / MediaCodec / VideoToolbox）；优先级 **AV1 > HEVC > H.264**，SIMD 缩放与色彩转换。
- **不堆积延迟**：在途字节上限 `≈ 码率 × (RTT + 50 ms)`，拥塞时直接跳到最新帧；码率按每次 ACK 的排队时延和带宽自适应调整。
- **直连与智能选路**：支持 NAT 打洞直连并平滑回退中转；多节点模式下客户端主动测速并凭短效 Ed25519 票据接入最低延迟边缘节点。
- **QUIC + BBR 与独立帧流**：控制、音频与画面分队列传输；丢包帧整条放弃并经长期参考帧（Windows H.264、NVIDIA AV1）或关键帧恢复，不阻塞后续帧。
- **本地指针与低带宽**：光标形状同步本地绘制、无感移动；静止桌面零帧发送；后台标签降至 5 fps 并同比调低码率上限（最低 100 kbps）。

详见[工作原理 → 画面](docs/architecture.zh-CN.md#画面)。

## 功能

- **Windows 服务与虚拟屏**：SYSTEM 服务支持 UAC/锁屏/登录界面；内置 MttVDD 支持熄屏被控、按需创建**自定义虚拟显示器**（最多 4 路，`640×480`–`7680×4320`）及一键**防窥模式**（Windows 10 2004 起默认使用免驱动不改布局的自定义图片隐私屏保并可选优先 USB HID 键鼠，也可选物理屏幕隔离；默认屏蔽本机键鼠、可选退出前自动锁屏）。
- **macOS 被控端**：ScreenCaptureKit + VideoToolbox、接电源合盖虚拟屏、可选暂停 AWDL 消除 Wi-Fi 周期卡顿、三层防窥遮挡。
- **多节点中继、账号与管理后台**：`airhand-server` 支持 `full` / `control` / 无状态 `relay` 模式；内置 HTTP/HTTPS 控制面（`TCP 8091`）在根路径 `/` 提供软件官网，并在 `/manage` 提供账号注册登录（开放/邀请/仅管理员、Google/GitHub/微信 OAuth、邮箱验证码）、主机绑定（支持同账号免配对）、云端分组、游客限速与翡翠绿主题管理后台。
- **控制台与网页控制台**：多标签与多屏总览 React 界面（`client/`），支持**仅观看**会话（不发送键鼠/剪贴板/文件操作）、独立窗口弹出、单设备偏好云同步、四级可静音提示，以及容器化**网页控制台**（`TCP 8090`，按浏览器隔离会话）。
- **远程应用**：从桌面版或网页控制台选择一个 Windows 10（1903+）/ 11 被控端上已打开的程序窗口，在本地独立窗口中操作，不传整个桌面（[详细说明](docs/usage.zh-CN.md#远程应用)）。
- **远程终端**：从电脑或手机直接打开被控端当前登录用户的命令行（`claude`、`codex` 等），不传画面、断线保留 30 分钟。
- **声音、麦克风、USB 键鼠与手柄**：48 kHz Opus 系统声音（RED 冗余 + 自适应抖动缓冲 + 可选音画同步）；控制端麦克风（`Airhand Plus Microphone`，通过 `airhand-dock`/usbip-win2、Core Audio tap 或 PipeWire）；Windows 支持经 `airhand-dock`/usbip-win2 接入虚拟 USB HID 键鼠并保留 `SendInput` 兜底；有线 Xbox 360 手柄与震动回传（含手机端屏幕手柄）。
- **安全与工具**：端到端加密（Noise + AES-256-GCM）、TLS 1.3 指纹固定/TOFU、固定控制码、防爆破限速、剪贴板文本/截图与图片双向同步及按需文件/文件夹传输、系统快捷键、自动更新、中英双语与干净卸载。

## 支持的平台

| 平台 | 被控端 | 控制端 | 说明 |
|---|:-:|:-:|---|
| Windows 10/11 | ✅ | ✅ | 为所有用户安装时作为系统服务运行 |
| macOS 13+ | ✅ | ✅ | 需“屏幕与系统录音”及“辅助功能”权限 |
| Linux | ✅ | ✅ | X11 与 [Wayland](docs/usage.zh-CN.md#linux)（默认逐次授权，可选择记住授权，键鼠需 RemoteDesktop 门户）；GStreamer VA-API/NVENC + OpenH264 |
| Android 7+ | ✅ | ✅ | 需无障碍权限注入触控；一次连接一台设备 |
| Android TV / Google TV | — | 只看画面 | 遥控器操作 |
| iOS / iPadOS 17+ | 只能被看 | ✅ | 通过 ReplayKit 屏幕广播共享 |
| 浏览器（网页控制台） | — | ✅ | Chrome/Edge、Safari 16.4+、Firefox 130+ |

详见[已知限制](docs/limitations.zh-CN.md)。

## 工作方式

```mermaid
flowchart LR
    host["被控端 (Win/Mac/Linux/Android/iOS)"]
    relay["中转与信令 (airhand-server · UDP 4433)"]
    edge["边缘节点 (--mode relay · UDP 4433)"]
    ctrl["控制端 (桌面/网页/Android/iOS)"]
    dash["软件官网、账号 API 与管理后台 (TCP 8091)"]
    host <-->|"QUIC"| relay
    relay <-->|"QUIC"| ctrl
    host <-. "QUIC + Ed25519 票据" .-> edge
    edge <-. "QUIC + Ed25519 票据" .-> ctrl
    edge -. "WSS" .- dash
    ctrl <-->|"账号/OAuth"| dash
    host -. "直连 QUIC" .- ctrl
```

两端均主动外连服务器（无需公网 IP 或开放端口）。服务器管理控制码、协调握手并透传密文（多节点时签发 Ed25519 票据给边缘节点）；会话建立后尝试打洞直连。详见[工作原理](docs/architecture.zh-CN.md)。

## 快速开始

准备：开放 **UDP 4433**（启用官网/账号/管理后台需开放 **TCP 8091**）的 Docker 宿主机；构建客户端需 Rust、Node.js 22.18+ 与 CMake（[依赖](docs/building.zh-CN.md#依赖)）。

### 1. 部署中转服务器

```bash
git clone https://github.com/tsymq-live/airhand.git && cd airhand
docker compose up -d
docker compose logs airhand-plus | grep fingerprint
```

请保留 `data/`（含证书与 `airhand.db`）。打开 `https://<服务器>:8091`（或 `http://`）查看软件官网，访问 `/manage`（`/manage/setup`）初始化管理员账号；多节点可通过 `AIRHAND_MODE=full|control|relay` 配置，详见[部署](docs/deploy.zh-CN.md#中转服务器)。

### 2. 构建客户端

```bash
cd client && npm install
export AIRHAND_SERVER=relay.example.com:4433 AIRHAND_SERVER_FP=<sha256指纹> # PowerShell: $env:AIRHAND_SERVER=...
npm run tauri build
```

产物位于 `client/src-tauri/target/release/bundle/`（Windows `nsis/AirhandPlus_<版本>_x64-setup.exe`、macOS `macos/` 与 `dmg/`、Linux `deb/`）。`AIRHAND_SERVER_FP` 留空则启用首次信任（TOFU），也可在 [`config.toml`](docs/usage.zh-CN.md#配置文件) 修改。Android 构建见[构建 → Android](docs/building.zh-CN.md#androidapk)。

### 3. 连接

1. 两端安装 Airhand Plus（采用独立 ID，可与原版 Airhand 并存）。Windows 推荐“为所有用户安装”以支持锁屏与 UAC。
2. 在被控端托盘/菜单栏查看 6 位**控制码**。
3. 在控制端打开**控制台**，输入控制码（可选**控制**或**仅观看**模式）及首次所需的 6 位**配对码**（同账号绑定主机可免配对码）。详见[使用指南](docs/usage.zh-CN.md)。

### 不装客户端：网页控制台

```bash
cd web && AIRHAND_SERVER=relay.example.com:4433 AIRHAND_SERVER_FP=<指纹> docker compose up -d
```

本机打开 `http://localhost:8090`，远程打开 `https://<地址>:8090`。详见[部署 → 网页控制台](docs/deploy.zh-CN.md#网页控制台docker)。

## 文档

| 文档 | 内容 |
|---|---|
| [使用指南](docs/usage.zh-CN.md) | 托盘与控制台、Windows 安装/虚拟屏、`config.toml`、卸载、外设、终端 |
| [部署](docs/deploy.zh-CN.md) | 中转配置（UDP 4433 / TCP 8091）、网页控制台（TCP 8090）、镜像升级 |
| [Android](docs/android.zh-CN.md) | 手机/平板/电视、手势、游戏按键、共享屏幕、存储 |
| [iOS](docs/ios.zh-CN.md) | iPhone/iPad 操作、屏幕广播扩展、构建与测试 |
| [构建](docs/building.zh-CN.md) | 各平台依赖、编译选项、签名、服务端/管理后台构建 |
| [工作原理](docs/architecture.zh-CN.md) | 协议、直连、帧流、Windows 服务、虚拟屏、音视频、文件传输 |
| [安全](docs/security.zh-CN.md) | 证书固定、防爆破、Noise/AES-256-GCM、账号隔离、防窥 |
| [已知限制](docs/limitations.zh-CN.md) | 各平台限制汇总 |
| [开发](docs/development.zh-CN.md) | 测试命令、调试工具、协议契约与项目约定 |

## 安全须知

- **传输与端到端加密**：QUIC 与 HTTPS 全程 TLS 1.3 + 指纹固定（未固定则 TOFU）；媒体、输入、剪贴板与终端均为端到端加密（Noise + AES-256-GCM），中转/边缘节点仅见元数据与密文（网页控制台在服务端解密）。
- **配对与权限**：仅凭控制码不能连接匿名主机，首次需带外配对码（连错 5 次暂停），或同账号绑定并开启免配对；Windows 系统服务具备管理员权限，被控端可随时断开连接或换码。详见[安全](docs/security.zh-CN.md)。

## 参与开发

| 目录 | 内容 |
|---|---|
| `crates/` | `airhand-proto`（协议）、`airhand-link`（链路/加密/主机/控制台）、`airhand-mobile`（手机核心）、`airhand-dock`（虚拟 USB 手柄/麦） |
| `server/` | 中转与控制面服务器（`full`/`control`/`relay`） |
| `admin/` | 官网（`/`）与账号/管理后台 SPA（`/manage`，托管于 TCP 8091） |
| `web/` | 网页控制台服务 |
| `client/` | Tauri (Rust) + React 桌面客户端 |
| `android/` | Kotlin/Compose 应用与 JNI 包装 |
| `ios/` | SwiftUI/UIKit 应用、广播扩展与 C ABI |

测试与约定见[开发](docs/development.zh-CN.md)。

## 许可证

[MIT](LICENSE)
