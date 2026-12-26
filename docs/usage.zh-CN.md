# 使用指南

[← 返回 README](../README.zh-CN.md) · [English](usage.md)

## 被控端（默认）

运行后在托盘/菜单栏显示图标（灰 = 离线，彩 = 已连接）。菜单含：服务器状态、固定**控制码**（重启升级不变，闲置 180 天回收）、**配对码**（首次连接需输入，同账号绑定免配对除外；错 5 次暂停）、已连控制端与**安全码**及**断开所有控制端**、**更换控制码**（同步重置配对）、**忘掉已配对的控制端**、**显示主界面**（macOS 位于菜单最顶部）、**开机/登录自动启动**、**结束远程后锁屏**（`lock_on_end`，默认关；打开后断线等 30 秒）、**允许远程终端**（`remote_terminal`，默认开）、**不自动睡眠**（macOS）、**远程控制时暂停隔空投送**（macOS）、**编码显卡**、**语言**、**卸载 Airhand Plus…**（macOS）、**退出**。

- **Linux**：托盘走 AppIndicator（原生 GNOME 需装扩展）；无库时后台无托盘运行并在 stderr 输出控制码。
- **macOS**：需授“屏幕与系统录音”和“辅助功能”（录屏授权后重开）。**登录时自动启动**在首次从应用程序目录运行时默认开启一次。**不自动睡眠**在接电源期间保活（合盖依靠镜像虚拟屏）。**暂停隔空投送**安装 root 组件 `app.airhandplus.awdl` 在 Wi-Fi 远程期间关闭 `awdl0`（或将路由器 5 GHz 设信道 149/44、2.4 GHz 设 6）。

### Linux

- **X11**：直接采集和控制显示器，无需每次连接弹窗授权。
- **Wayland**：通过 `xdg-desktop-portal`（`ScreenCast` + `RemoteDesktop`）、`PipeWire` 与 `gstreamer1.0-pipewire` 工作。控制端握手确认后，被控端本机将弹出桌面门户对话框供选择屏幕并授予键鼠控制权限（**仅观看**会话只请求录屏，不申请输入控制）。请确保已安装 `pipewire`、`gstreamer1.0-pipewire` 与对应桌面门户后端（如 `xdg-desktop-portal-gnome`、`xdg-desktop-portal-kde`）；Linux 剪贴板同步仍依赖 X11/XWayland（`DISPLAY`）。
  Linux 被控端的「设置 → 安全 → 记住 Wayland 共享授权」默认关闭。开启后，支持 ScreenCast v4 或 RemoteDesktop v2 的门户可为已配对控制端记住本机授权，观看与控制分别授权。关闭该选项会清除保存的授权。

## Windows 安装版

Windows 安装包统一以**管理员权限**为所有用户安装：
- **安装目录**：`C:\Program Files\Airhand Plus`
- **被控端**：`AirhandPlus` SYSTEM 服务（可控锁屏、登录界面与 UAC 确认框）
- **自动启动**：开机启动
- **默认免确认安装**：双击安装程序不再额外弹出欢迎页、路径选择页与驱动确认框，默认安装主程序/系统服务、虚拟显示器驱动 **MttVDD**（x64）与虚拟 USB 设备驱动 **usbip-win2**（Windows 10 1903+ x64），完成后直接展示各组件安装结果页。装有 `usbip-win2` 时 Windows 会话会接入虚拟 USB HID 键鼠并优先使用，无驱动、设备未就绪、拦截本机键鼠期间、直接发送文字及多屏绝对定位自动回退 `SendInput`（要在隐私屏保下使用 USB HID 见[防窥模式](#防窥模式)）。
- **命令行可选开关**：`/P`（被动安装；本机已有安装时自动转发为 `/S /UPDATE` 静默升级；首次安装时若未曾安装 MttVDD 则不触发其系统签名弹窗）、`/S`（静默安装，应用内自动更新默认使用 `/S /UPDATE`）、`/VDD`（`/P` 或 `/S` 时强制安装 MttVDD）、`/NOVDD`（跳过 MttVDD）、`/NOUSBIP`（跳过 `usbip-win2`；跳过后仍可用 `SendInput` 控制键鼠，仅手柄与麦克风转发不可用）。

托盘控制 `AirhandPlus` 服务；**退出**会等待服务确认停止，无法确认时会提示你。关闭开机自动启动后，只有当前会话的托盘连接时本机才可被远程访问；注销或关机（包括 Windows 快速启动）后，需要重新打开 Airhand Plus 才能连接。`config.toml` 在安装目录需管理员编辑。升级自动保留原有安装位置、`config.toml` 与托盘开启状态。

### 虚拟显示器

在桌面或 Web 会话中选择虚拟屏分辨率，点击「切换横竖屏」即可交换宽高。使用自动分辨率时，需等待被控端返回实际尺寸。交换后的尺寸超出支持范围时，按钮不可用。Windows 会尝试让每块独立虚拟屏沿用主屏的缩放比例。系统不支持逐屏缩放时，保留原有设置。

随安装包内置 **MttVDD**（x64；默认自动安装，也可事后管理员运行 `airhand-plus.exe --install-vdd`；若已装 Sunshine 等其他 `Root\MttVDD` 驱动，会创建独立设备实例复用并共存，启用时临时切换 `VDDPATH` 后自动恢复）：
- **熄屏被控**：无物理显示器时自动启用虚拟屏，物理屏恢复 2 秒或断开 30 秒后关闭。
- **物理屏幕隔离**：可选的[防窥方式](#防窥模式)，物理屏无信号并屏蔽本机键鼠（隐私屏保不需要虚拟显示器驱动）。
- 配置存 `%ProgramData%\AirhandPlus\VirtualDisplay`；笔记本合盖使用需将系统合盖设为“不采取任何操作”。

发布版禁止未安装直接运行；`npm run tauri dev` 在 `target/debug/` 下运行。

## 自动更新

正式构建从 GitHub Releases 检查更新（默认**正式版**，可选**预发布版**，每 6 小时检查，支持 `HTTPS_PROXY` 与系统代理），校验 SHA-256 后安装：Windows 静默升级、macOS 替换 `.app`（同一签名证书下直接保留原有 TCC 权限，仅在签名要求变化时清理旧权限）、Linux 调用 `pkexec apt-get install`。自建默认禁用更新（[构建 → 自动更新](building.zh-CN.md#自动更新)）。

## 配置文件

全部持久化配置均位于 `config.toml`（Windows 可选的隐私屏保图片同目录保存为 `airhand-privacy.png`）：
- **Windows**：安装目录（`Program Files\Airhand Plus` 或 `%LOCALAPPDATA%\Programs\Airhand Plus`）
- **macOS**：`~/Library/Application Support/app.airhandplus.client/config.toml`
- **Linux**：`${XDG_CONFIG_HOME:-~/.config}/airhand-plus/config.toml`

| 键 | 说明 |
|---|---|
| `server`、`server_fp` | 覆盖内置中转 `host:port` 与 SHA-256 指纹（`""` = TOFU） |
| `[server_trust]` | TOFU 记住的服务器指纹（删掉可重新信任） |
| `autostart` | Windows 自启开关 / macOS 首次登录项标记 |
| `language` | `"zh"` 或 `"en"`（缺省跟随系统） |
| `security.host_route` | `auto` · `preferDirect` · `relayOnly` |
| `privacy_mode` | 设 `false` 同时禁止手动与自动开启防窥模式（默认 `true`） |
| `privacy_saver` | Windows：设 `true` 用隐私屏保，设 `false` 用物理屏幕隔离（未设置时 Windows 10 2004+ 默认屏保、更早版本默认隔离；可在设置 → 安全设置切换，不改变 `privacy_mode` 权限） |
| `privacy_saver_usb` | Windows 隐私屏保：`true` 时优先使用 USB HID 并放开本机键鼠（默认 `false`，拦截本机键鼠；不影响物理屏幕隔离） |
| `privacy_on_start` | 设 `true` 在开始远程桌面控制时自动尝试开启防窥（默认 `false`，受 `privacy_mode = false` 约束） |
| `lock_on_end`、`remote_terminal` | 结束锁屏（默认 `false`）、允许远程终端（默认 `true`） |
| `terminal_shell` | 自定义终端 shell 命令行（Windows）或路径（macOS/Linux，重启生效） |
| `prevent_sleep`、`pause_awdl` | macOS 防休眠与暂停隔空投送开关（默认 `false`） |
| `update_channel`、`check_updates` | `"stable"`/`"prerelease"` 与自动检查开关（`true`） |
| `gpu` | `"auto"`、`"software"` 或显卡 ID（`dxgi:...`、`vaapi:...`、`nvenc:...`、`vt:...`），菜单/控制台或 `AIRHAND_GPU` 实时生效 |
| `hw_encoder`、`vaapi_device` | 旧版 Linux 配置（`gpu = "auto"` 时生效） |
| `[code]`、`[host]`、`[[paired]]` | 控制码/密钥、加密主机身份与配对状态、已配对控制端 |
| `[controller]`、`[account]`、`[[device]]` | 控制端加密密钥、账号令牌与 `[account.host_binding]`、本地设备（最多 50 台） |

**只允许观看。** 在桌面被控端「设置 → 安全」启用后，已有控制、远程应用和终端会话会断开，设备操作会被拒绝，已有观看会话保留。桌面和 Web 工具栏切换模式时会关闭当前会话并重新连接。新请求被拒绝时，旧会话已关闭。

**终端恢复。** 网络中断后保留终端标签页，同一控制端可在 30 分钟内从上次接收的位置继续。恢复失败时可先重试，再决定是否打开新终端。正常关闭标签页会结束终端。

在桌面被控端打开「设置 → 安全 → 被控端连接策略」。新接入的会话默认自动选路。优先直连会在评分时给直连路径额外减去 40 毫秒，仍计入丢包和排队延迟。仅中继会跳过该会话的直连协商，诊断状态为 `relay_only_by_host`。已连接的会话沿用原策略。

误删后自动以内存中保留的身份与设备重建默认配置；Windows 使用 SYSTEM / 账户 DPAPI 加密，macOS/Linux 权限为 `0600`。

## 卸载

停用后请删除含控制码的 `config.toml`。

### Windows

“设置 → 应用”卸载自动清理服务、自启记录、安装目录、防火墙规则与临时目录，可选勾选同时移除虚拟显示器驱动（默认停用保留）；`USBip` 可按需单独卸载。

### macOS

菜单栏点**卸载 Airhand Plus…** 按序清理未完文件接收、AWDL 组件（`/Library/PrivilegedHelperTools/app.airhandplus.awdl`、`/Library/LaunchDaemons/app.airhandplus.awdl.plist`）、Core Audio 虚拟麦、登录项、TCC 权限（`tccutil reset All app.airhandplus.client`）、`~/Library/Application Support/app.airhandplus.client`、缓存、崩溃报告、菜单栏 plist 与应用本体（受 SIP 保护的 `DARWIN_USER_TEMP_DIR` WebKit 空目录及 macOS 26+ `group.com.apple.controlcenter.plist` `trackedApplications` 需按需手动清理）。

### Linux

```bash
sudo apt remove airhand-plus
rm -rf "${XDG_CONFIG_HOME:-$HOME/.config}/airhand-plus"
# 可选残留清理：
fusermount3 -uz "$XDG_RUNTIME_DIR"/airhand-plus-clip/* 2>/dev/null; rm -rf "$XDG_RUNTIME_DIR"/airhand-plus-run-* "$XDG_RUNTIME_DIR"/airhand-plus-clip /tmp/airhand-plus-webview-*
```

### Android

直接卸载即可删除全部私有数据（[数据保存在哪里](android.zh-CN.md#数据保存在哪里)）与无障碍服务。

## 控制端

托盘 → **显示主界面**（Windows 可双击托盘）。标签页 + **多屏总览**（≥2 会话）、**新建连接**（`+` / `Ctrl+T`）、**账号与云端同步**（密码/票据/OAuth、主机绑定、分组、在线状态、游客限速提示）及**我的设备**（一键重连、离线等待自动上线）。快捷键：`Ctrl+W` 关闭、`Ctrl+Tab`/`1–9` 切换、`Ctrl+Shift+T` 恢复关闭标签；全屏隐藏标签栏、从所选屏幕边缘呼出工具栏（默认顶部，移开后收成边缘一条短线；可在**退出全屏**旁位置按钮或**设置 → 常规设置**切换顶部/底部/左侧/右侧，远程桌面、终端与独立显示器窗口共用）并锁键盘。**Windows 桌面版**可在**发送快捷键 → 系统快捷键发往远端**选**画面有焦点时（含窗口模式）**，点击画面即在窗口中接管 `Win` / `Alt+Tab`（切走焦点或长按 `Esc` 1 秒放开，仅对本次连接及其独立窗口生效）。点击服务器状态可固定或热切换 `server`/`server_fp`。

- **控制与仅观看**：输入控制码或从设备菜单连接时，可选择**控制**或**仅观看**（桌面端与网页端的新建连接支持记住默认桌面模式，不影响**终端**）。仅观看会话会在被控端与控制端同步标出**仅观看**，并屏蔽键盘、鼠标、触控、手柄、剪贴板同步/发送、文件传输、麦克风、被控端静音、防窥模式与虚拟屏请求，同时保留切换显示器、独立显示器窗口、显示缩放、系统声音与音画同步。
- **远程应用**：从桌面版或网页控制台连接时选**远程应用**（或点击已保存 Windows 设备的应用按钮、桌面会话工具栏中的窗口图标），即可在本地独立窗口中操作 Windows 上的一个已打开程序窗口；详见[远程应用](#远程应用)。
- **画质与显示**：预设从省流（`720p/24/1.2M`）到原画（`原生/60/30M`）或自定义 `15–120 fps`、`0.5–100 Mbps`、编码（`AV1 > HEVC > H.264`）、自适应码率；**显示方式**（适应窗口 / `1:1` / `150%–400%` 放大）配**自动 / 滚动条 / 边缘滚动**；**画面增强**（关/弱/中/强 WebGL2 Catmull-Rom + 亮度锐化）；控制 Mac，或 Mac 控制 Windows 桌面时，可按设备**互换 Ctrl 和 ⌘ Command**。
- **自动更新**：桌面端见[自动更新](#自动更新)；移动端见 [Android](android.zh-CN.md#更新) / [iOS](ios.zh-CN.md#更新)。

### 鼠标

按设备记忆：**自动**（平时本地绝对光标，远端隐藏光标时自动锁定发相对位移）、**桌面**（始终绝对）、**游戏**（始终锁定相对 + 远端绘光标）。长按 `Esc` 释放；`Ctrl+Alt+Shift+M` 切换游戏模式；可配置拖动窗口软件光标时是否保留本机光标。

### 多屏

可切换单屏、开启**同时显示所有显示器**（最多 4 路按真实布局拼接）或将屏幕弹出为独立窗口（工具栏仍在主窗口；全屏时同样从所选屏幕边缘呼出工具栏）。

### 复制粘贴文件

开启剪贴板同步时，桌面端（Windows、macOS、Linux/X11）之间还会自动同步截图和**复制图片**位图（无损 PNG：编码后 ≤32 MiB、单边 ≤16,384 px、RGBA ≤64 MiB，经中转同受 `AIRHAND_MAX_FILE_SIZE` 约束；在文件管理器里复制 PNG 仍按普通文件传输；网页/手机/旧端按各自文件方式接收 `clipboard.png`）。文件/文件夹按需传输（经中转受 `AIRHAND_MAX_FILE_SIZE` 限制，[直连](architecture.zh-CN.md#直连)不限）。网页端按 `Ctrl+V`/拖放发送，点击顶部提示下载（非 FS API 浏览器限 ≤1 GiB ZIP）。Android 走剪贴板/保存到下载与系统分享；Mac 使用菜单栏**接收文件到…**。详见[已知限制](limitations.zh-CN.md)。

### 被控端静音

控制台**声音 → 被控端静音**（手机/电视端在会话菜单）可静音对方默认输出而不中断声音传输；关闭本机播放或切换标签页不会恢复对方外放。默认关闭。支持 Windows 11（系统内部版本 20348+）、macOS 与 Linux 被控端（不支持仅观看及手机被控端）。最后一台关闭或断开后恢复原静音状态（断线重连会重新请求，期间可能短暂出声）。详见[已知限制](limitations.zh-CN.md#通用)。

### USB 视频

在远程桌面工具栏点击摄像机图标。两个开关默认关闭，切换到其他连接、断开或重连都不会继续共享。**在需要出现摄像头的那台电脑上**安装驱动：Windows 用安装包里的 usbip-win2；Linux 须有 `vhci-hcd`、`uvcvideo` 和 USB/IP 挂载权限，普通用户的 `uinput` 后端不支持。

- **把本机摄像头发给对方**：需要两端都支持，且不是仅观看。打开后，在对方会议软件中选择 **Airhand Camera**。有程序读取时，控制端才采集并通过加密会话转发（720p，最高 30 帧/秒）；没人读取就停止采集。桌面控制台不会另弹授权框，但操作系统仍可能要求授权。网页版需要支持摄像头和 WebCodecs 的安全环境，并由浏览器管理授权。切换为仅观看会立即关闭转发。
- **把远程画面输出为本机摄像头**：在 Windows 或 Linux 桌面控制台打开，在本机 OBS 添加「视频采集设备」，选 **Airhand Screen** 和设备默认格式。输出远程第一路原始画面，不包括工具栏、本机指针或其他窗口。分辨率按打开时的画面确定，最高 1080p60，尺寸变化会等比缩放。控制台最小化时仍会更新；只在本机传递已解码的画面，不另开网络视频流。

摄像头是系统设备，其他有权限的程序也能读取。首次创建设备可能需要数秒；同一方向一次只能由一个连接使用。USB 视频不包含音频，需要语音请单独打开麦克风。

### 麦克风

工具栏开关将本机麦克风（`getUserMedia` 降噪/回消 → 48 kHz 单声道 Opus）注入被控端 **Airhand Plus Microphone**（Windows `usbip-win2`、macOS 14.2+、Linux PipeWire），同一时刻独占一个控制端；Windows 会话期间静默保持连接。

### 防窥模式

工具栏盾牌（手机端菜单开关）隐藏远端桌面并默认屏蔽本地键鼠（可在**设置 → 安全设置**或 `config.toml` 选择**禁止使用** `privacy_mode = false`、默认**手动开启**，或**远程桌面连接时自动开启** `privacy_on_start = true`）。**Windows 被控端**可在**设置 → 安全设置 → 防窥方式**选择：**隐私屏保**（Windows 10 2004 起默认，免驱动，不改分辨率与屏幕排列，支持纯黑或 ≤32 MiB PNG/JPEG/WebP 自定义图片并同目录保存为 `airhand-privacy.png`；使用自定义虚拟屏时需先关闭；不遮挡锁屏、UAC、光标及部分置顶窗口）或**物理屏幕隔离**（较早版本默认，需全用户安装+MttVDD，切至虚拟屏使物理屏无信号，可隐藏锁屏与 UAC 但可能改变窗口布局）。选择**隐私屏保**后可额外勾选**优先使用 USB HID 键鼠**（`privacy_saver_usb = true`，需装有 `usbip-win2`）：USB 就绪后屏保仅遮挡画面、本机键鼠也能操作，并向控制端发出提示（`screenOnly`）；设备掉线、等待重连或切到安全桌面时恢复拦截并改用兼容输入。断开（或断线 30 秒，对方本地按键提前结束）时恢复显示器；打开了**结束远程后锁屏**（默认关）时先锁屏再恢复（[已知限制](limitations.zh-CN.md)）。

### 手柄

最多转发 4 个手柄（含手机[游戏按键](android.zh-CN.md#游戏按键)）为有线 Xbox 360 手柄并回传震动，支持 Windows（安装包默认附装 `usbip-win2`，可用 `/NOUSBIP` 跳过）和 Linux（`vhci-hcd` 或 `/dev/uinput` udev 规则 `KERNEL=="uinput", SUBSYSTEM=="misc", TAG+="uaccess", OPTIONS+="static_node=uinput"`），断线保活 30 秒。

### 屏幕标注

用桌面版或网页控制台连接 Windows、macOS 或 Linux（X11）桌面，点铅笔按钮 **屏幕标注**。选画笔、直线、箭头、矩形或椭圆，在画面上拖动。拖动时本地预览，松开后笔迹会出现在对方的屏幕上。画箭头时，从箭尾拖到要指的位置。

- 可以换颜色、加粗，或把标注工具栏移到屏幕另一侧。**Ctrl+Z**（Mac 上为 **⌘Z**）撤销上一笔，垃圾桶清空本次连接的标注。
- 标注时不会把拖动当作远程点击。对方仍能操作下面的窗口，标注不修改文件，也不会跟随窗口移动。多屏时每笔限于起笔的显示器，独立窗口也能标注。
- 点**结束标注**或按 **Esc** 清空标注并恢复控制。正在拖动时，第一次按 **Esc** 只取消这一笔。切换显示器、转为仅观看或断开也会清除标注。

仅观看、防窥模式、远程应用不提供标注。没有标注按钮时，请确认两端都已更新，且被控端使用的是支持标注的桌面。

### 远程应用

桌面端独立窗口会跟随远程应用最小化和恢复。手动在本地最小化的窗口不会自动恢复。

桌面版和网页控制台可以单独操作 Windows 被控端上**已经打开的一个窗口**。需要支持 Windows Graphics Capture 窗口采集的 Windows 10（1903 或更高版本）或 Windows 11，两端的 Airhand Plus 都要更新。两种安装方式都支持。请先在被控端登录 Windows 并解锁桌面；为所有用户安装时，窗口采集也以登录用户的身份运行。

1. 在连接页或新标签页选**远程应用**，输入控制码与所需配对码后点击**远程应用**（或直接使用设备列表 / 已保存 Windows 设备旁的应用窗口按钮）。已连接 Windows 桌面时，工具栏里的应用窗口图标会**另外**打开一个应用会话，原桌面连接不会自动断开。
2. 按窗口标题搜索，点击要用的窗口（只有一个结果时可按回车）。列表里没有？在远端打开程序后点**刷新**。默认在本地独立窗口里显示；也可以关闭**在新窗口中打开**，或者在弹窗被拦截时直接在标签里用。
3. 用本地标题栏移动、最小化或关闭独立窗口，拖边框等比缩放画面。关闭独立窗口只把画面放回标签；关闭标签会断开连接。**画面里的**关闭按钮会真的关闭远端窗口。要换一个窗口，回到标签点**切换应用**。也可以给同一台电脑开多个应用会话。

应用会话不先传桌面，只发送可选窗口的标题、尺寸和所选窗口的画面，其他窗口挡在它上面也不会被一起截进来。远端窗口最小化后可点**还原远程窗口**。窗口关闭、锁屏或重连后需要重新选择，不会自动改看整个桌面。独立的菜单、对话框和新窗口不属于原画面；有标题的对话框可以尝试切换过去。受录屏保护的窗口可能不可用或黑屏。

**这是显示方式，不是权限隔离。** 程序仍在远端运行，和对方共用鼠标、键盘与前台焦点。窗口不在前台时先点激活；Windows 拒绝切换时请对方把窗口放到前面。此模式禁用系统声音、音画同步、剪贴板、被控端静音、防窥模式与虚拟外设。配对仍代表信任该控制端，不能用它来限制对方只能访问某个程序。

### 远程终端

新建连接或设备列表点**终端**（Android 设备行点 **⋮ 更多 → 打开终端**）即开登录用户 Shell（Windows ConPTY 助手 / macOS & Linux 登录 Shell，可配 `terminal_shell`），不传画面、仅限已配对/同账号授权（托盘可开关**允许远程终端**）。断线保活 30 分钟（缓存 1 MiB）；`Ctrl+C` 复制选区或中断；手机端采用原生渲染，可同时连接多台电脑、每台最多 8 个独立标签（`+` 新建、长按重命名、绿点提示未读输出、外接键盘支持 `Ctrl+Tab` / `Ctrl+Shift+Tab`，在首页关闭设备卡片会结束该机全部标签），支持粘滞键栏、触摸滚动、捏合字号、复制筛选/选区面板（Android 另支持多行本机编辑器与会话命令历史）与不改远端尺寸的防重绘软键盘。

## 界面语言

支持**简体中文**与**英文**（默认跟随系统，切换后写入 `config.toml` `language`）；对端与服务端提示按本机语言展示，日志统一英文。
