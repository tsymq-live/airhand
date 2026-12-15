# iOS / iPadOS（iPhone、iPad）

[← 返回 README](../README.zh-CN.md) · [English](ios.md)

通用 App（`ios/`），支持 iOS/iPadOS 17+，深色主题并跟随系统语言（中/英）：

| 页签 | 功能 |
|---|---|
| **远程** | 控制电脑或手机，同步绑定主机与云端分组 |
| **共享本机** | 通过 ReplayKit 广播屏幕与系统播放声音（仅观看，iOS 禁止注入触摸），支持账号绑定 |
| **设置** | 账号登录与同步、服务器、设备名称、控制码、默认画质与操作方式 |

## 远程（控制别人）

- 输入 6 位**控制码**（支持免弹窗**粘贴**）或通过 `airhandplus://connect/123456?pairing=654321` 直连，并可选择**控制**、**仅观看**或**终端**（设备长按或 `...` 菜单也提供**仅观看**；**终端**开启纯命令行会话，见[远程终端](usage.zh-CN.md#远程终端)）。仅观看会话会在被控端与控制端标出，并隐藏键盘、指针/触控输入、导航键、游戏按键、剪贴板、麦克风、文件传输、防窥与被控端静音，保留画质、显示器切换、声音与音画同步。首次连接需 6 位配对码（同账号绑定并开启免配对除外）。
- 本地与云端设备（绑定主机、分组、实时在线状态）一点即连，离线设备挂起等待上线自连；未登录时若服务端开启游客限速则显示提示与登录入口。
- **会话菜单**（右侧快捷按键或可拖动悬浮球，贴边闲置后收成一条细线——鼠标悬停展开，点按或拖动圆钮与细线皆可打开菜单或换位）：顶部显示编码、帧率、延迟、码率、直连/中转与安全码；支持键盘、声音、麦克风、操作方式、锁定鼠标、适应屏幕、旋转（iPhone）、发送文件、手势说明、回到首页、断开，以及**快捷键**、**画质**、**剪贴板**、**显示器**、**防窥模式**与**游戏按键**。
- **手势**：默认“自动”（电脑用触控板，手机用触屏）。触控板支持单指移动、点按/双击、按住约 0.35 秒（轻振）后滑动直接按住左键拖动（无需先点按）、原地长按松手/双指右键、双指惯性滚动、捏合缩放（停手自动请求 720p–4K 高清）、三指点击开关键盘。
- **键鼠与工具**：粘滞修饰键与输入法候选栏、每系统可编辑快捷键、外接键盘物理按键（`⌘Tab`/`⌘Space`/地球键受系统拦截）、iPad 全屏 `GCMouse` 指针锁定（长按 `Esc` 释放）、双向剪贴板文本与“保存到‘文件’”/“发送文件”、Opus 声音与音画同步及回声消除麦克风、防窥模式、后台挂起自动凭证重连。

### 游戏按键

与 Android 一致：按住/切换/拖动转视角按钮、8 向浮动摇杆、空白处拖转视角、**屏幕 Xbox 360 手柄**（支持 CoreHaptics/手机震动），含射击/技能/方向键/手柄/空白模板与点阵吸附编辑。

### 手柄

外接手柄（Xbox、PlayStation、Switch Pro、MFi）及屏幕手柄作为 Xbox 360 手柄接入 Windows/Linux 被控端并回传震动（[使用指南 → 手柄](usage.zh-CN.md#手柄)）。

## 共享本机（被看）

点**开始共享屏幕** → **开始直播**：
- 显示固定**控制码**、**配对码**、观看者列表（仅观看会话会标出）与**全部断开**；登录账号后自动绑定本机（凭据存 App Group 供广播扩展读取，退出登录自动解绑）并支持同账号免配对直连。
- 仅限观看与采集应用播放声（不录麦克风）；横屏自动转正，静止停编并补锐化帧；切后台持续运行。

## 更新

配置了 `AIRHAND_UPDATE_REPO` 时从 GitHub Releases 检查更新（默认**正式版**，可选**预发布版**，自动间隔 6 小时，[构建 → 自动更新](building.zh-CN.md#自动更新)）；下载将跳至发布页供重签名覆盖安装。

## 数据保存在哪里

设置、密钥、`account-session.json`、`host-binding.json` 与游戏布局存于 App Group `group.app.airhandplus.ios`（不备份，卸载删除）；接收文件在“文稿/Airhand Plus”；日志输出到 `app.airhandplus`。

## 构建

需 Mac + Xcode 27+（面向 iOS 17+）、Rust（`aarch64-apple-ios`、`aarch64-apple-ios-sim`）、XcodeGen 及 `client/node_modules`（xterm.js）：

```bash
(cd client && npm ci --omit=dev --ignore-scripts)
cd ios
AIRHAND_SERVER=relay.example.com:4433 AIRHAND_SERVER_FP=<指纹> scripts/build-ipa.sh   # 临时签名 build/Airhand.ipa
TEAM_ID=<团队ID> EXPORT_METHOD=development AIRHAND_SERVER=... AIRHAND_SERVER_FP=... scripts/build-ipa.sh
```

Xcode 开发需先 `xcodegen generate` 再打开 `ios/Airhand.xcodeproj`。重签未签名 IPA 时需保持主 App 与扩展共用同一 App Group。

### 安装

iOS 仅运行已签名应用：可使用付费开发者账号（`TEAM_ID` + `development` / `app-store-connect`）、Xcode 免费 Apple ID（7 天重装，若无 App Group 能力则仅禁用共享本机）或 Sideloadly/AltStore 重签（确保主包与扩展同组）。上架需提供测试服务器、出口加密合规说明及中国大陆 App 备案。

## 工作原理

- **共用 Rust 核心**：`crates/airhand-mobile` 经 C ABI（`ios/native/include/airhand.h`）暴露给 Swift 轮询；`RemoteSession.swift` 对齐 Android，`Shared/HostRunner.swift` 在 `AirhandBroadcast` 扩展（内存约 50 MB 上限）中通过 App Group 文件与 Darwin 通知通信。
- **音视频与输入**：`VTDecompressionSession` → `AVSampleBufferDisplayLayer`（AV1 > HEVC > H.264）；AudioToolbox Opus + `AVAudioEngine`；ReplayKit → VideoToolbox H.264/HEVC；8 ms 合并输入（`Gestures.swift`、`GCMouse`），被控端上报平台 `ios`。

## 测试

```bash
cargo test   # 仓库根目录
cd ios && xcodegen generate && xcodebuild -project Airhand.xcodeproj -scheme Airhand -sdk iphonesimulator -destination 'platform=iOS Simulator,name=iPhone 17' test
```

无真机调试：启动 `airhand-server` 与 `ios/native` 的 `cargo run --release --example fake_host`，运行 `ios/scripts/sim-run.sh -AirhandConnect <控制码> -AirhandPairing <配对码>`（支持 `-AirhandSelfTest 1`、`-AirhandHostSelfTest 1` 配合 `android/native` 的 `probe`）。

## 已知限制

仅被看（无触摸注入）；需手动开始直播；后台久置挂起（返回重连）；扩展约 50 MB 内存限制；AV1 硬解需 A17 Pro / M3+（模拟器仅 H.264）；锁定指针限 iPad 全屏；`⌘Tab`/`⌘Space` 等由系统拦截；读剪贴板弹一次允许粘贴；局域网直连需“本地网络”权限；NAT64 纯 IPv6 需用域名连接。
