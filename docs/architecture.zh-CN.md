# 工作原理

[← 返回 README](../README.zh-CN.md) · [English](architecture.md)

## 架构

```mermaid
flowchart LR
    host["<b>被控端</b> (Win/Mac/Linux/Android/iOS)<br>DXGI/SCK/X11/MediaProjection + GPU/OpenH264 + Opus + 输入"]
    relay["<b>airhand-server</b><br>QUIC 信令/中转 (UDP 4433) + HTTP/HTTPS 与 admin/ (TCP 8091)"]
    ctrl["<b>控制端</b> (桌面/网页/Android/iOS)<br>WebCodecs/MediaCodec/VideoToolbox + 本地光标 + 抖动缓冲"]
    host <-->|"QUIC + TLS 1.3"| relay
    relay <-->|"QUIC + TLS 1.3"| ctrl
    host -. "Noise (X25519) + AES-256-GCM" .- ctrl
    host <-. "打洞直连 QUIC" .-> ctrl
```

- **信令（v13）**：QUIC 双向流 #0 交换 `ClientHello`/`ServerHello`（可选附带 `auth_token`，下发 `api_url`、`registration_mode`、游客限速及多节点发现/票据）。`ClientMsg::Connect` 携带端到端握手初包与 `same_account` 标识经 `ServerMsg::Incoming` 零往返转交被控端；长连接推送 `DeviceStatus`、`DeviceUnbound` 并响应 `RefreshAuth`。TCP `8091` 在 `/` 托管软件官网、在 `/api/*` 提供控制面接口，并在 `/manage` 托管内嵌 `admin/` SPA（持久化于 `airhand.db`）。
- **会话通道**：单向流头 `session_id (u64 LE) | lane (u8)`：控制（`0`，常驻）、大块（`1`，常驻）、画面（`2–5`，每帧一流）、文件（`6`，每次取用一流）。中转按通道设优先级与流限额透传密文（支持游客限速）；任一端控制通道关闭即终止会话（`crates/airhand-proto/src/stream.rs`）。
- **端到端加密与数据报**：Noise 握手后全链路 AES-256-GCM 加密。控制/大块校验严格序号，音视频支持乱序与防重放窗口。QUIC 数据报（`session_id | kind | 密文`）承载音频（含前两包 RED 冗余）、Ping/Pong、ACK 与探测包（`crates/airhand-proto/src/datagram.rs`）。
- **共用核心与跨端一致性**：`airhand_link::host` 通过 `host::Platform` 统一驱动桌面/Android/iOS 被控端（`host::serve`、`Outbox`、`pairing`、`InputClock` 2 秒过期输入拦截）。桌面与网页控制台共用 WebSocket 协议（`crates/airhand-link/src/console.rs`），手机端经 `airhand-mobile`（JNI / C ABI）。`crates/airhand-link/tests/protocol.json` 跨语言校验契约。
- **鼠标模式**：**自动**（默认绝对坐标 + 零延迟本地光标，隐藏光标时自动锁定指针发相对位移；`CursorVisibility::InFrame` 保持绝对坐标）、**桌面**（始终绝对坐标）、**游戏**（始终锁定发相对位移并由被控端绘光标 `QualitySettings::draw_cursor`）。长按 `Esc` 释放；`Ctrl+Alt+Shift+M` 切换游戏模式。
- **控制码生命周期**：固定码凭服务端 HMAC 密钥取回；`Rekey` 作废旧重连凭证；`Release` 保留作废期 7 天（`RETIRED_HOLD`，180 天清理）。两段式重连凭证可区分主机 `Offline` 与 `Revoked`，避免消耗猜码额度。

### 直连

1. **候选地址与 NAT 探测**：两端主动向中心/中继反射节点发送 `ReflexPacket` 探测 NAT 映射类型（`open`、`cone`、`symmetric_seq`、`symmetric_rand`），并尝试通过 PCP/NAT-PMP/UPnP IGD 自动申请端口映射。入站放行后在加密控制通道交换最多 16 个分层优先级候选地址（`HostMsg::Direct`/`ControllerMsg::Direct`：端口映射、双栈 IPv6/IPv4 公网映射、出网本机 IP、物理/VPN/虚拟网卡及 `DirectNatInfo`）与临时证书指纹（`DirectOffer::cert`）。
2. **打洞、升级策略与认证**：两端复用连中转的 UDP socket 保活映射，持续按节奏互发带会话派生命牌的 `PunchPacket`（`Ping`/`Pong`/`AuxPing`/`Ready`），动态发现并反打 peer-reflexive（`prflx`）地址，对 `symmetric_seq` 做端口步长预测；第 2 轮起若一端为锥形/直通、另一端为对称 NAT，则升级协同多 socket Birthday 喷洒探测（`spray_ports` + `host_probe`/`controller_probe`）。控制端对同局域网候选 0 ms 立即建连、广域网候选在 180 ms 宽限或收到对端 `Ping`/`Pong`/`Ready` 后建连 `ALPN airhand-direct/2`（双向 TLS 严格校验双方临时指纹），首条连通者开启控制通道并关闭其余冗余连接；失败后监听网卡/映射拓扑变化并按 120 秒周期重试。
3. **选路**：控制消息与数据报双发并在 `crates/airhand-link/src/merge.rs` 按序号去重；大块流走中转。被控端每 250 ms 发探测（`HostDatagram::Probe`/`Echo`），直连 ≤ 中转 + 2 ms 即切换直连；仅当中转持续快 5 ms 或 10% 达 3 秒、或直连失联 >1 秒（触发 `Acks::path_changed` + 关键帧）时回切中转。被控端在接上直连与每次换路时都会经加密控制通道发送 `HostMsg::MediaPath`，让控制端的路径标签与麦克风在静止画面下也能实时同步且不被迟到帧改回。

#### Windows 物理网卡探测

对方提供公网 IPv6 地址时，Windows 控制端保留共享端口，在 16 个候选地址的上限内额外公布最多 4 个分别绑定源地址的端口。每个端口独立尝试最多 4 个不同的对端公网 IPv6 地址。日志 `independent IPv6 direct candidates` 记录本地端口和对端地址。物理网卡标记仅表示本地接口。主线路按实测得分选择，备用线路优先考虑不同的对端网络。

被控端在直连质量下降时按 1、2、5、12 秒的间隔重试，之后保持 12 秒间隔，不含探测耗时。实际间隔由被控端的版本决定。

客户端为每个中继节点分别保留 IPv4 和 IPv6 地址，过滤 `2001:2::/48` 等保留地址。若自建中继有公网 IPv6 但 DNS 没有返回可用的 AAAA 记录，可在启动客户端或服务前设置环境变量 `AIRHAND_IPV6_REFLECTORS`，用逗号分隔多个 `[IPv6]:端口`。仅填写可信、支持 Airhand `ReflexPacket` 的 UDP 节点。每轮优先使用已有节点，合计最多探测两个 IPv6 目标。即使没有 IPv6 反射节点，双方仍可交换网卡上的公网 IPv6 地址直连。

首轮直连未成功时，接下来两轮分别等待 1 秒和 3 秒，不含探测本身的时间。Windows 日志中的 `physical punch socket totals` 按本地地址和端口累计统计。对比同一套接字的两条记录可查看期间的发送成功数、有效收包数和发送失败数。发送成功仅表示操作系统接受了数据报。

### 帧流与参考帧失效

- **每帧一流**：每帧独立短 QUIC 流（每端每会话上限 `MAX_FRAME_STREAMS = 256`）并用固定 28 字节 `VideoHeader` 内联 `reference` 字段（`crates/airhand-proto/src/media.rs`），消除跨帧队头阻塞。
- **丢包恢复**：控制端仅向解码器交付参考链就绪的帧（`merge.rs`）；缺帧等待 `1.5 × RTT + 30 ms`（60–800 ms，长于 QUIC 的 `9/8 RTT` 重传）后上报 `ControllerDatagram::Lost { decoded }`。被控端重置滞留在途流，从最新已达 LTR 槽位（Windows H.264 NVIDIA/Intel 与 NVIDIA AV1，每 250 ms 标记，ffmpeg 校验逐位一致）恢复，或编关键帧（HEVC/VideoToolbox/Linux/OpenH264/Android 经 `refs::KeyframeGate` 二次确认触发）；1 秒兜底发可靠 `RequestKeyframe`。

### 多屏

最多 4 个显示器通过 `SessionLane::Video(0..3)` 独立编码、流控（`host::Flows`）与恢复。`ControllerMsg::View` 声明显示布局与每路 `StreamView::max_short`；`client/src/lib/screens.ts` 按整像素拼接；`popout.ts` / `popout.rs` 支持弹出独立窗口。桌面被控端由 `host/cursor.rs` 对跨屏光标去重。

### 远程应用

握手的 `ControllerIntro::mode` 区分桌面（省略）、终端（`true`）、应用（整数 `2`）、仅观看（整数 `3`）与一次性设备操作（`[5, action]`），确保只认识终端开关的旧被控端不会把应用请求误当成桌面请求。未实现 `Gate::application` 的平台在握手时拒绝（`Refusal::ApplicationUnavailable`）。应用会话由独立的 `host/application.rs` 处理，确认后才发送窗口标题与尺寸列表（`HostMsg::Applications`），且 `ControllerMsg::Application` 只接受本次列出的临时编号，不把系统句柄发给控制端。

Windows Graphics Capture 按窗口采集，并将纹理交给原有 D3D11 编码管线；切换窗口时先停止旧编码器再用 `Flow::next_seq` 标记新画面起点，使控制台丢弃旧窗口的在途帧。输入注入按 DWM 实时可见边界换算物理像素，并校验输入桌面、窗口身份、前台焦点与鼠标命中目标。它不是独立用户会话，详见[使用指南](usage.zh-CN.md#远程应用)。

为所有用户安装时，SYSTEM 即使在控制台会话里也可能无法激活 Windows Graphics Capture。被控端和远程终端共用 `host/user_process.rs`，以该会话登录用户的身份运行 `airhand-plus.exe --capture-window`。握手时助手只检测支持情况并退出；选择窗口后，新助手只接收这一个窗口的身份（HWND、进程和线程 ID），再次核对后采集。管道只传控制消息。被控端和助手按显卡 LUID 使用同一块显卡；被控端创建无名 D3D11 共享纹理，把 NT 句柄复制到助手进程，双方用 keyed mutex 交替读写。被控端复制到自己的帧池后再编码。助手退出或失败不会改为采集整个桌面。仅为当前用户安装时直接在本进程里检测和采集。

### 远程终端

通过 `ControllerIntro::mode` 协商（`SessionMode::Terminal`，受 `Gate::terminal` 控制），经控制通道收发 `openpty`（macOS/Linux）或以当前登录用户启动的 ConPTY 助手（Windows `airhand-plus.exe --terminal`）。输出设 128 KiB 滑动确认窗口，断线保留 30 分钟（`GRACE`）与最近 1 MiB 缓存；手机端支持同时连接多台主机、每台最多 8 个独立标签，由内置 Rust 终端模拟器 `alacritty_terminal`（`crates/airhand-mobile/src/terminal`）驱动并经 JNI / C ABI 原生绘制（Android Canvas / iOS Core Text），软键盘覆盖视图但不重设终端尺寸。

### 协议的演进

精确校验 `SIGNAL_VERSION` 与 `SESSION_VERSION`；硬件能力通过 `HostHello` / `HostMsg::Mic` 声明；CBOR 仅在整条消息、`cbor::opt` 与 `cbor::open_vec` 处跳过未知字段。被控端发出握手裁决即刻采集编码，解开控制端首帧加密确认（10 s 超时）后才在界面展示。

### 代码目录

| 目录 | 说明 |
|---|---|
| `crates/airhand-proto` | 协议消息、握手、CBOR、帧头与媒体头（纯无 IO 编解码） |
| `crates/airhand-link` | QUIC、指纹固定、E2EE（`secure`）、`paths`/`merge`/`flow`/`refs`/`files`、`controller`、`host`、`console`（关闭 `client` feature 时仅留 `wire`+`udp`） |
| `crates/airhand-mobile` | Android/iOS 共用网络与流控核心（`VideoHub`） |
| `crates/airhand-dock` | USB/IP 虚拟 Xbox 360 手柄与 UAC1 麦克风（含 Linux `uinput`） |
| `server/` | `airhand-server`（`full`/`control`/`relay`、`lock.rs` 锁序检查、SQLite `store.rs`、HTTP/管理后台接口） |
| `web/` | Axum 网页控制台服务（`HttpOnly` 会话隔离） |
| `admin/` | 内嵌 React 19 账号与管理后台 SPA |
| `client/` | React 19 前端与 Worker（`src/`）、Tauri 桌面端（`src-tauri/`） |
| `android/` | Kotlin/Compose 应用与 `native/` JNI |
| `ios/` | SwiftUI/UIKit 应用、ReplayKit 扩展与 `native/` C ABI |

### 被控端在各平台上的实现

Linux Wayland 会话通过 `xdg-desktop-portal`（`ScreenCast` + PipeWire + `gstreamer1.0-pipewire`）采集画面，键鼠注入使用 `RemoteDesktop` 门户；X11 仍走 MIT-SHM + XTEST。

| 环节 | Windows | macOS | Linux（X11 / Wayland） | Android |
|---|---|---|---|---|
| 屏幕采集 | DXGI 桌面复制 | ScreenCaptureKit | MIT-SHM + DAMAGE + RandR / 门户 + PipeWire | MediaProjection |
| 光标 / 游戏绘制 | DXGI / GPU 局部贴图 | `NSCursor` / SCK `showsCursor` | XFIXES 图像 + 轮询 / 门户 | — |
| 视频编码 | MF 硬编 + OpenH264 | VideoToolbox + OpenH264 | GStreamer VA-API/NVENC + OpenH264 | MediaCodec |
| 输入注入 | USB/IP 键鼠（`airhand-dock` HID），兜底 `SendInput` | `CGEvent` | XTEST（evdev 键码）/ RemoteDesktop 门户 | 无障碍服务 |
| 音频采集 | WASAPI 环回 | ScreenCaptureKit 混音 | PulseAudio/PipeWire 监视器 | AudioPlaybackCapture（10+） |
| 麦克风转发 | usbip-win2 虚拟麦 | Core Audio tap（14.2+） | PipeWire `Audio/Source` | — |
| 剪贴板 / 文件 | 序号 + OLE 虚拟文件（托盘） | Pasteboard + 菜单接收 | XFIXES（X11/XWayland）+ FUSE | 只写 + `ClipFilesProvider` / 分享 |

## Windows 服务

同一 `airhand-plus.exe` 按参数切换角色（`client/src-tauri/src/winsvc/`）：默认（托盘/控制台）、`--service`（`AirhandPlus` SYSTEM 守护）、`--agent`（控制台会话 SYSTEM 被控端，经 `host/desktop.rs` 切 `Winlogon` 安全桌面，并在 `dxgi/hybrid.rs` 替换 `win32u!NtGdiDdDDIGetCachedHybridQueryValue` 解决双显卡 `0x887A0004`）、`--install`、`--stop`/`--uninstall`、`--terminal`（登录用户终端助手）及 `--capture-window`（登录用户[远程应用](#远程应用)窗口采集助手；带 `probe` 参数时只检测支持情况）。托盘与服务经带权限校验的命名管道（`airhand-plus-host-<sid>`、`airhand-plus-clip-<sid>`）通信。关闭开机自动启动时，被控端会等经过校验的托盘连接，并在最后一个托盘断开后正常退出；因此 Windows 快速启动只恢复服务时不会让本机重新开放远程访问。物理控制台会话确认握手后会经 `airhand-dock`（`usbip-win2`）接入共用虚拟 USB HID 键鼠，未就绪、无驱动、拦截本机键鼠期间、Unicode 文本与多屏绝对定位则回退带标记 `SendInput`（`host/input/windows.rs`）。

### 虚拟显示器、防窥模式、不熄屏

- **防熄屏与唤醒**：Windows 持有 `PowerRequestDisplayRequired`/`SystemRequired`；macOS 持有 IOKit 电源断言（含 `PreventSystemSleep`），通过 `IOPMAssertionDeclareUserActivity` 唤醒并在 `CGSSessionScreenIsLocked` 变化时重建采集。
- **虚拟显示器**：Windows 用 `plan.rs`（`QueryDisplayConfig` + `CM_Locate_DevNodeW` 断连检测）控制 MttVDD（`ROOT\AIRHANDPLUSVIRTUALDISPLAY\0000`）补屏与自定义虚拟屏；无屏重连（`#191`）时由活跃普通桌面会话报告实际 DXGI 枚举结果，连续至少 1 秒空屏即可在 CCD 查询失败或滞后时由管理线程按冷却节流启用、接上或重启补屏设备（防窥、自定义虚拟屏与断线保留期不做此重启）。macOS 在合盖前创建镜像 `CGVirtualDisplay*`（`mac.rs`/`mac.m` 配合子进程 `ModeWatch` 校正 HiDPI）并为无屏主机补屏。
- **防窥与退出锁屏**：Windows 默认物理屏幕隔离。Windows 10 2004 起可选隐私屏保（`privacy_saver = true`，`saver.rs`/`saver/cover.rs` 每屏置顶不激活穿透窗并在显示前校验 `WDA_EXCLUDEFROMCAPTURE`，等钩子与全部窗口合成后再回报 `on`，切安全桌面暂回 `starting`，托盘解码后的 PNG 仅写固定 `airhand-privacy.png`）；物理屏幕隔离（`privacy_saver = false`）保持纯虚拟屏 `SetDisplayConfig`（从不写入 `SDC_SAVE_TO_DATABASE`，异常记录于 `HKLM\SOFTWARE\AirhandPlus\VirtualDisplay`）。两者默认都用共用低级钩子（`block.rs`）拦截本机键鼠；仅隐私屏保并勾选 `privacy_saver_usb = true` 时，才在普通桌面、有防窥会话且 USB HID 已就绪（`input::usb_ready()`）时撤掉钩子并报告 `PrivacyState::ScreenOnly`，掉线/重连/安全桌面立即恢复拦截且按下键仍按原路松开。macOS 叠加全零 gamma 表、排除采集的黑窗与 `CGEventTap`（`curtain.rs`/`curtain.m`）。会话结束或断线 30 秒（本机输入提前结束）后由 `ending.rs` **先锁屏再恢复显示器或撤掉屏保**。

## 画面

按采集时间戳节流（`pace.rs`），静止 200 ms 后最多补 8 帧残差细化。Windows 走 D3D11→NV12→MF 零拷贝；macOS 直传 `CVPixelBuffer`；Linux/软件路径使用 `fast_image_resize` + `yuvutils-rs`。码率控制（`airhand_link::flow`）限制在途字节 `码率 × (基础RTT + 50 ms)`（≤32 帧 / 4 MiB），遇 >30 ms 排队或限速丢包（含等重传时间）降码 15%，丢包 >2% 停增、>10% 再降，20 秒无 ACK 断开重连。控制端 Worker 用 WebCodecs（`optimizeForLatency`）渲染到 `desynchronized` Canvas，可选 WebGL2 Catmull-Rom + 亮度锐化（`enhance.ts`）并每 8 ms 发 10 字节二进制 ACK。不在当前视图且无可见弹窗的后台标签限制到最多 5 fps 并同比降低码率上限（最低 100 kbps），切回可见后恢复原画质；控制台最小化或网页隐藏时，无可见弹窗的会话在 `QualitySettings` 末尾附加 `video_paused`，桌面被控端释放采集与编码器、手机被控端移出共享分发，保留选屏和声音并在恢复时补关键帧。

## 声音

48 kHz 立体声 Opus（96 kbps，20 ms，静音抑制）走 QUIC 数据报，附带前 2 包 RED 冗余（16 KiB 缓冲，最多等 40 ms）与自适应抖动缓冲（约 40 ms 起，±1–2% 变速抗漂移）；仅聚焦会话采集与播放。控制台 Worker 按方向探测 WebCodecs，不支持或运行时报错时自动改用内置 `libopus-wasm`（`opus.ts`，初始化期间最多保留 100 ms 声音）。**被控端静音**独立于声音订阅持有一份主机输出静音租约（最后一份释放后恢复原状）：Windows 静音期间改用位于主音量之前的 WASAPI 进程环回（排除 Airhand Plus 进程树）；PulseAudio 按默认输出下的播放流分别监听混音；PipeWire 与 macOS 沿用原监视器 / ScreenCaptureKit。

### 麦克风

Worker（`mic.ts`、`mic-worklet.ts`、`mic-encoder.ts`）以 WebCodecs 或 `libopus-wasm` 编 48 kHz 单声道 Opus（32 kbps，开回声消除）经二进制 WS 与 RED 数据报发至被控端 `MicSink`（60 ms 缓冲 / 40 ms 设备队列），注入 `Airhand Plus Microphone`（Windows `airhand-dock` + `usbip-win2`、macOS 14.2+ `CATapMuted`、Linux PipeWire `Audio/Source`）。

## 手柄

4 ms 轮询 Gamepad API / Android / iOS 控制器（含手机屏幕手柄）并转为 XInput 状态（`InputEvent::Gamepad`，1/1024 死区，500 ms 保活）由 `airhand-dock` 虚拟为有线 Xbox 360 手柄（`usbip-win2` / `vhci-hcd` / `uinput`），断线保留 30 秒并回传 `HostMsg::Rumble`。

## 音画同步（可选，默认关闭）

利用同源采集时间戳（DXGI + WASAPI QPC）抵消两机时钟差，对齐视音频延迟（典型约 70 ms，残余误差 −3~−4 ms，音频最多等画面 300 ms）。

## 剪贴板里的文件

延迟按需传输（`airhand_proto::files`、`airhand_link::files`）：公告 `Offer`（大块流，保留最近 2 次；`Ready` 放行粘贴键）→ 分页 `List`/`Listing`（1000 项/页）→ `SessionLane::File` 上按偏移 `Fetch`（每取用独立派生 AES 密钥，2 MiB `WINDOW` 额度，4 并发取 / 8 服务 / 16 中转流，优先级 0）。受直连或服务端 `AIRHAND_MAX_FILE_SIZE`（`RELAY_LIMIT`）限制；`O_NOFOLLOW` 校验符号链接（仅 Linux FUSE 重建安全的相对链接），文件名按系统清洗（Windows 限 259 字符）。截图与复制位图通过带 `png: true` 标记的 `FileMsg::Offer` 在内存中提供无损 RGBA8 `clipboard.png`（`MAX_CLIPBOARD_PNG` = 32 MiB，单边 ≤16,384 px，RGBA ≤64 MiB），桌面端自动取回并写入系统剪贴板，网页/手机/仅支持文件的旧端按普通 `clipboard.png` 接收。各端适配：Windows 托盘 OLE 虚拟文件（`clipfiles/windows.rs`）、Linux 只读 FUSE（`$XDG_RUNTIME_DIR/airhand-plus-clip/<pid>`）、macOS 菜单接收与原子重命名、Android `ClipFilesProvider`/下载、网页下载或内存打包 ZIP（≤1 GiB）。

## 磁盘上的文件

桌面端仅持久化 `config.toml`（Windows 自定义防窥图片同目录保存为 `airhand-privacy.png`），日志写 stderr 或 `OutputDebugString`；控制台关闭时不创建 WebView（打开时使用临时隐私目录并在退出清理）；单实例依赖内核锁（互斥量/抽象 Unix 套接字/Mach 端口）；Linux 运行时文件与 FUSE 位于 `$XDG_RUNTIME_DIR`；网页控制台在 `web/data/` 存证书、内存存浏览器会话。
