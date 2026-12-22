# 已知限制

[← 返回 README](../README.zh-CN.md) · [English](limitations.zh-CN.md)

## 通用

- **剪贴板文件**（[原理](architecture.zh-CN.md#剪贴板里的文件)）：经中转单次受 `AIRHAND_MAX_FILE_SIZE` 限制（默认 50 MiB，直连不限）。复制后改动过的文件需重新复制；仅 Linux FUSE 重建安全的相对符号链接；进度由接收方文件管理器显示。
- **声音/麦克风**：直接在被控端系统静音可能同时消音控制端，只在控制端收听请用[被控端静音](usage.zh-CN.md#被控端静音)（仅作用于默认输出：指定其他设备的应用仍可能出声、切换设备可能短暂漏音；部分 Mac 外接设备不支持系统静音；若 PipeWire 配置为连带静音监视器则会无声；强杀被控端进程需手动取消静音）。麦克风仅支持 Windows（usbip-win2）、macOS 14.2+ 与 Linux PipeWire 0.3.49+（暂不支持 Android）。
- **中转可见性与网页端**：中转仍见元数据、流量节奏与帧流大小（[安全](security.zh-CN.md#端到端加密)）；网页控制台在服务所在机器解密。首次连接未固定身份依赖 TOFU 与配对/安全码。
- **直连**：双对称 NAT（两端均随机分配端口且无公网 IPv6 或 UPnP/NAT-PMP/PCP 端口映射）或封禁 UDP 时无法打洞；非对称“锥形 ↔ 对称”NAT 已支持顺序端口预测与协同 Birthday 探测（失败后按 120 秒或网卡/公网映射变化自动重试）。直连突发中断时画面停顿约 1 秒后回落中转。直连期间控制流双发、大块流走中转。
- **帧流与长期参考帧**：需信令 v13 中转。LTR 仅支持 Windows H.264（NVIDIA/Intel）与 NVIDIA AV1；HEVC、VideoToolbox、Linux、OpenH264 与 Android 回退关键帧（[详情](architecture.zh-CN.md#帧流与参考帧失效)）。长往返高丢包链路仍需等待参考帧重传。
- **多屏**：最多 4 路（[多屏](usage.zh-CN.md#多屏)），按屏数倍增编码与带宽（超硬件并发路数回退 OpenH264）；音画同步统一推迟。Android 被控端仅 1 屏，控制端一次看 1 屏。
- **手柄**（[手柄](usage.zh-CN.md#手柄)）：仅 Windows（usbip-win2）与 Linux（`/dev/uinput` 或 root）被控端；最多 4 个 Xbox 360 手柄（不含陀螺仪/触摸板/背键/灯条）。浏览器需先按键触发识别；Linux 桌面控制台需 WebKitGTK 含 libmanette。

## Windows

- 仅控制物理控制台会话（不支持 RDP）；兼容路径 `SendInput`（未装 `usbip-win2` 或防窥正在拦截本机键鼠时）暂不支持发送 `Ctrl+Alt+Del`（需 `SendSAS`），控制端系统或浏览器亦可能先拦截该组合键。
- **VMware Workstation 输入文字**：虚拟机控制台获得键盘焦点时，Airhand 会按当前 Windows 键盘布局将可输入的文字转成扫描码；整段文字只要含布局无法输入的字符、换行或 Tab 就会跳过，请用剪贴板同步发送中文等文字。
- 注册表 `HKLM\SYSTEM\CurrentControlSet\Control` 的 `PortableOperatingSystem != 0`（Windows To Go 标记）会禁用 Media Foundation 硬编，使依赖 Media Foundation 的显卡（如 Intel、Qualcomm、NVIDIA AV1 或缺少原生 NVENC/AMF DLL 的显卡）在无可用原生硬编时回退 OpenH264；原生 NVENC（NVIDIA H.264/H.265）与 AMF（AMD H.264/H.265/AV1）不受影响，非 U 盘系统请改为 `0` 并重启。
- 剪贴板文件夹路径上限 259 字符且跳过链接；系统服务下文件列表传输依赖托盘运行（文本和位图不依赖托盘）。调试版无 SYSTEM 权限（看不到 UAC/锁屏）。
- [虚拟显示器](usage.zh-CN.md#虚拟显示器)（MttVDD，用于熄屏被控、物理屏幕隔离与自定义虚拟屏）仅 x64 全用户安装可用（SignPath 签名，ARM64 不可用；与已装的 Sunshine 等 `Root\MttVDD` 实例共存时通过独立设备实例与临时切换 `VDDPATH` 协同工作；不支持 HDR），切换时画面短暂停顿并可能影响窗口排列。
- [隐私屏保](usage.zh-CN.md#防窥模式)不需要驱动但仅遮盖普通桌面（不能遮挡锁屏、UAC 安全桌面，鼠标指针、系统浮层、独占全屏及其他置顶窗口仍可能可见，插拔显示器或切桌面瞬间可能短暂露出画面）；若勾选“优先使用 USB HID 键鼠”且 USB 就绪，本机键鼠也将可操作。强隔离请选物理屏幕隔离；两种防窥方式均挡不住本机 `Ctrl+Alt+Del`、合盖/电源键睡眠且不静音；支持现代待机的机器用电池会在睡眠超时 5 分钟后终止电源请求。
- **Airhand Plus Microphone** 在会话期间保持挂载（关转发时录静音），首次接入安装约需 6 秒，不自动设为系统默认输入。
- **控制端 H.265（HEVC）硬解**：Windows 桌面端基于 Edge WebView2（以及 Edge / Firefox 网页端），其 HEVC 解码依赖 Windows Media Foundation，需安装系统「HEVC 视频扩展」（`Microsoft.HEVCVideoExtension`）并重启应用；未安装时会提示不可用并自动回退至 AV1 或 H.264（Chrome 网页端直接走 D3D11VA，无需该扩展）。

## macOS

- **Safari 录音**：在 Safari 27.2 网页使用 **Airhand Plus Microphone** 时需关闭网页回声消除（`echoCancellation: { exact: false }`）。
- 需本机授权“屏幕与系统录音”与“辅助功能”（macOS 15+ 定期复查）；重启未登录时无法控制（锁屏可用）。
- 已睡眠 Mac 无法远程唤醒；[不自动睡眠](usage.zh-CN.md#被控端默认)仅在接电源时有效（合盖虚拟屏依赖私有 `CGVirtualDisplay`，须在合盖前建立）。
- 防窥对无 gamma 表显示器（AirPlay/随航/DisplayLink 或 M5 Pro/Max / MacBook Neo 上 macOS 26）无法遮挡指针或锁屏，且不拦截安全输入密码框、程序合成输入与电源键，防窥本身也不静音。
- **暂停隔空投送（AWDL）**：root LaunchDaemon（`app.airhandplus.awdl`）装卸需管理员密码，无法控制对端 iOS 设备 AWDL；Finder 隔空投送或通用控制反复拉起时偶有短卡顿。
- 无 AV1 硬编（改用 HEVC）；WKWebView 全屏无法锁 `⌘Tab`/`⌘空格`；旧版 WKWebView 缺少 Opus 编解码时自动改用内置 `libopus-wasm`（麦克风仍需系统授权）；接收文件需用菜单栏 **Airhand Plus → 接收文件到…**。

## Linux

- **Wayland** 桌面通过 `xdg-desktop-portal`（`ScreenCast` + `RemoteDesktop`）与 `PipeWire`（`gstreamer1.0-pipewire`）共享画面与输入：每次连接需被控端本机用户在系统弹窗中选屏并授权，未授键鼠时按仅观看或受限控制运行（不支持无人值守静默接入 Wayland，除非桌面环境本身支持跨会话持久化且无弹窗）。
- GStreamer 硬编（`va`/`nvcodec`）先在 CPU 转 NV12；AV1 VA-API 需 GStreamer 1.24+、NVENC AV1 需 1.26+。多显卡默认取输出显示器的 GPU（可通过托盘/`gpu`/`AIRHAND_GPU` 热切换）；VA-API 在码率持续变动时重启 GOP（上限 1024 帧）。
- 锁屏不可控；剪贴板同步仍依赖 X11/XWayland（`DISPLAY`），无 `DISPLAY` 的纯 Wayland 会话暂不同步剪贴板；文件接收需 FUSE（`fusermount3` + `/dev/fuse`；缺少时文本和位图仍可同步）；控制端解码依赖 GStreamer 插件（`bad` + `libav`/openh264）。

## 网页控制台

- 刷新或关闭标签会断开会话并清空未同步设备；Firefox 不支持自动读取本机剪贴板；发文件需粘贴或拖放，非支持文件夹 API 的浏览器内存打包上限 1 GiB。非全屏拦截 `Ctrl+W` 等快捷键。

## Android

- **被控端**：已配对设备无确认静默连接（仅弹通知）；配对设备只能全部清除；每次录屏需系统确认且被杀后无法自启；无障碍注入不适合高敏触控（方向键/Tab 需 Android 13+）；加密锁屏/禁止截屏页黑屏；Android 10+ 后台不可读剪贴板（仅单向同步）；发文件走系统分享（仅单文件），收文件夹存至下载目录；共享声音需 Android 10+；HEVC/AV1 需硬件编码。
- **控制端**：一次连一台；无音画同步；电视仅观看；长传文件退后台可能被系统停止；HEVC/AV1 需硬件解码（真机尚待验证）。
