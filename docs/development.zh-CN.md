# 开发

[← 返回 README](../README.zh-CN.md) · [English](development.md)

## 测试

```bash
cargo test                                         # 根目录：proto / link / mobile / server（调试版检查锁序）
cargo test -p airhand-link --no-default-features   # 单独验证服务端最小 wire/udp feature
cargo +nightly fuzz run signal                     # crates/airhand-proto/fuzz/（另有 hello、session_header）
(cd web && cargo test --locked)                    # 网页控制台
(cd admin && npm test && npm run build)            # 管理后台 SPA
(cd client && npm test)                            # 界面、抖动/音画仿真、协议、双语文案
(cd client/src-tauri && cargo test --lib)          # 编码器、Opus、像素转换、配置
(cd ios && xcodegen generate && xcodebuild -project Airhand.xcodeproj -scheme Airhand -sdk iphonesimulator -destination 'platform=iOS Simulator,name=iPhone 17' test)
(cd android && ./gradlew testDebugUnitTest -Pairhand.abis=x86_64)
```

硬件/端到端测试（`client/src-tauri/`，`--ignored --nocapture`）：
- `ltr_probe`、`loopback_captures_tone`、`plugs_one_keyboard_and_mouse_until_the_last_session_ends`、`mic_reaches_airhand_microphone`（`AIRHAND_TEST_MIC_SERIAL=...`）、`plugs_a_virtual_gamepad`、`native_mic_cleanup`、`list_displays`、`privacy_screen_is_not_captured`、`blanks_and_restores`、`gamma_is_not_captured`、`clipfiles --test-threads=1`。
- 配合本地 `airhand-server`（`AIRHAND_CERT=target/e2e/cert.pem AIRHAND_KEY=target/e2e/key.pem ./target/debug/airhand-server &`）：`e2e_roundtrip`、`e2e_reconnect`、`e2e_multi_display`、`e2e_mic`、`e2e_terminal`。
- `android/native/`：`cargo run --example probe -- <控制码> 8 --tap 0.5,0.5 --text hello --audio --pairing <配对码>`（亦可用 `--pinch --action QuickSettings`）。
- macOS 无“屏幕与系统录音”或“辅助功能”权限时相关用例自动跳过。

## 调试工具

```bash
AIRHAND_DEV_CONTROLLER=1 AIRHAND_LOG=debug npm run tauri dev   # 仅控制台模式（client/）
node scripts/measure-avsync.mjs <控制码> [配对码]              # 音画同步实测（client/）
cargo run --release --example headless_host                    # 本机无头被控端（控制端请静音，client/src-tauri/）
cargo run --release --example encode_bench                     # 编码基准（client/src-tauri/）
log stream --predicate 'subsystem == "app.airhandplus.awdl"' --level debug   # macOS AWDL 组件日志

# macOS 登录项（#194）：从“应用程序”运行打包的 Airhand Plus.app，启动完成后只留菜单栏图标。
# 空闲时不应每隔约 2 秒就出现一批读取。停在“设置 → 本机”不操作时再测一次，结果应相同。
sudo fs_usage -w -f filesys -t 30 backgroundtaskmanagementd | grep -F 'Contents/MacOS/airhand-plus'
```

在 macOS 系统设置中关掉 Airhand Plus 的“登录时打开”，切回“设置 → 本机”，确认开关随之关闭，重启后也不会自行打开。`npm run tauri dev` 不从 App 包运行，无法验证登录项。

评估流畅度与音画同步请用 `--release` 构建。

## 调试 Windows 服务

先在已解锁的普通用户桌面测试两种窗口采集路径和终端助手（PowerShell，`client/src-tauri/`）。用当前用户的令牌启动实际的助手，不注册或停止服务。采集测试只使用测试自己的窗口，检查完全遮挡、同尺寸更新、调整大小、窗口身份不符和退出：

```powershell
cargo build --bin airhand-plus
$env:AIRHAND_TEST_EXE = (Resolve-Path .\target\debug\airhand-plus.exe).Path
cargo test --lib -- window_capture_ terminal_helper_runs_a_shell --ignored --test-threads=1
```

验证实际服务时，在为所有用户安装的被控端登录 Windows，打开两个测试窗口。连接远程应用，检查选择、切换、锁屏后重新选择和断开；`--agent` 应以 SYSTEM 运行，`--capture-window` 以登录用户运行，结束采集后退出。桌面连接仍应能显示锁屏。

```powershell
# client/src-tauri/（管理员终端）
target\release\airhand-plus.exe --install     # 注册并启动服务
target\release\airhand-plus.exe --stop        # 重编译前停下服务与托盘
target\release\airhand-plus.exe --uninstall   # 卸载服务与启动项
```

日志走 `OutputDebugString`（Sysinternals DebugView 开启 Capture Global Win32）；改级别请在 `HKLM\SYSTEM\CurrentControlSet\Services\AirhandPlus\Environment`（`REG_MULTI_SZ`）加 `AIRHAND_LOG=debug` 并重启服务。

## 网页控制台

```bash
(cd client && npm run build)
(cd web && cargo run)   # 托管 ../client/dist 于 http://localhost:8090，连 127.0.0.1:4433
# 界面热更新：client/ 下 npm run dev，访问 http://localhost:1420（/ws 反代到 :8090）
```

控制台 WebSocket 协议见 `crates/airhand-link/src/console.rs`。

## Linux / WSL

`bash client/scripts/linux-test.sh` 在 Xvfb（`XDG_SESSION_TYPE=x11 WAYLAND_DISPLAY=`）上跑完所有 Linux X11 测试（需 `xvfb` 与 `x11-apps`）。在真实 Wayland 桌面下可单独跑 `#[ignore]` 门户测试（`wayland_capture` 或 `e2e_roundtrip -- --ignored`）并手动确认系统弹窗。WSL2 请将仓库同步到 Linux 原生磁盘，可用 `AIRHAND_DEV_CONTROLLER=1` 在 WSLg 开控制台或 `Xvfb :99` 跑被控端，Windows 经 WSL `eth0` IP 连接。

## 约定

### PR 标题

遵循 [Conventional Commits](https://www.conventionalcommits.org/zh-hans/)（`.github/workflows/pr-title.yml` 校验）：`type(scope): subject`（破坏性变更在 `:` 前加 `!`，祈使句小写无句号）。

- **type**：`feat`、`fix`、`perf`、`refactor`、`docs`、`test`、`build`、`ci`、`chore`、`style`、`revert`。
- **scope**：`windows`、`macos`、`linux`、`android`、`ios`、`client`、`admin`、`web`、`server`、`proto`、`link`、`mobile`、`clipboard`、`privacy`、`audio`、`video`、`input`、`update`、`deps`。

### 协议版本

`crates/airhand-proto/src/lib.rs` 精确校验，不设区间或协商位（详见[协议的演进](architecture.zh-CN.md#协议的演进)）：
- `SIGNAL_VERSION`（`13`）：客户端↔中转握手（v12 增边缘发现、测速与 Ed25519 票据；v13 切至 `airhand/2`、`ConnectOutcome` 与票据 v2）。
- `SESSION_VERSION`（`3`）：端到端会话握手（v3 切至固定 28 字节 `VideoHeader`、`airhand-direct/2` 与统一会话帧格式）。

请始终基于同一修订构建各端。中转基准：`cargo test --release -p airhand-server relay_video_bench -- --ignored --nocapture`。

### 一份协议，四份实现

`crates/airhand-proto/tests/v13.rs` 固定 v13/v3 线字节。Rust、TS、Kotlin 与 Swift 共用 camelCase JSON（`cmd` / `type` / `kind` 判别），由 `crates/airhand-link/tests/protocol.json` 与 `client/tests/protocol-contract.ts`（`satisfies`）校验；修改后执行 `AIRHAND_UPDATE_FIXTURES=1 cargo test -p airhand-link --test protocol` 更新。

### 消息是类型，不是文字

跨网络或传向 UI 的消息均用枚举，界面按用户语言渲染：
- 控制台：`client/src/locales/{zh,en}.ts`；托盘：`client/src-tauri/src/tray.rs` 的 `tr!`。
- Android：`android/app/src/main/res/values*/strings.xml` + `Messages.kt`。
- `npm test`（`i18n.test.ts`）与 `./gradlew testDebugUnitTest`（`MessagesTest`）校验 `Problem` / `NoticeView` / `SystemAction` 与占位符完整对齐；日志统一英文。

### 图标

基于 `assets/logo.png`（1024×1024 RGBA）与 `assets/icon.svg`：
- Tauri：`client/` 下 `npx tauri icon ../assets/logo.png -o src-tauri/icons`，并复制 `32x32.png` 为 `tray.png`。
- 前端：`client/public/icon.png`（192×192）、`client/src/assets/logo.png`（256×256）、`admin/public/icon.png`（192×192）。
- Android：`python3 android/scripts/gen_icons.py`。
- iOS：`ios/Airhand/Assets.xcassets/AppIcon.appiconset/AppIcon.png`（1024×1024 不透明）与 `Logo.imageset/Logo.png`（256×256 RGBA）。
