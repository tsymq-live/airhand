# 手柄和麦克风的最小内核驱动包（usbip-win2）

控制端的手柄、麦克风插到 Windows 被控端上需要用到 usbip-win2 的内核驱动（见 `src/host/gamepad.rs`、`src/host/mic/usb.rs` 与本地化的 `crates/airhand-dock/`）。

与原先直接打包 ~25 MB 官方完整 Inno Setup 安装包（里面含约 18.7 MB `vc_redist.x64.exe` 以及 GUI、SDK、PDB 调试符号）不同，这里**只提取并离线内置最小必需的 6 个微软 WHCP 已签名内核驱动文件（总计约 241 KB，压缩后约 90 KB）**；`airhand-dock` 直接通过设备接口 IOCTL 与 `usbip2_ude` 内核驱动通信，不依赖 `usbip.exe` 或 VC++ 运行库。

## 文件清单与校验（来源：`USBip-0.9.8.1-x64.exe`）

- 项目：usbip-win2，<https://github.com/vadimgrn/usbip-win2>，BSD 2-Clause 许可
- 上游发布包：`v.0.9.8.1` / `USBip-0.9.8.1-x64.exe`（SHA-256：`38cad6d4432b52d5bb9409d9ad03b72fdffc4ada4cd3a48fbeca1a2752a8518a`）
- 签名：`.cat` / `.sys` 均带 **Microsoft Windows Hardware Compatibility Publisher** 内核签名（x64，Windows 10 1903 / build 18362 及以上）。

| 文件 | 大小 | SHA-256 | 说明 |
|---|---:|---|---|
| `usbip2_filter.cat` | 11,425 B | `f259d60bdb5ad9d7a976418bfc9156b788dfcec9b67c8d05d036eb03fb18ffe1` | 上层过滤驱动签名目录 |
| `usbip2_filter.inf` | 2,051 B | `b7fe01b04793d2f83cf3407601f2c835f1a10c2618e32a52c8fdef1da6b79bff` | `USB\ROOT_HUB30` 扩展 INF |
| `usbip2_filter.sys` | 61,928 B | `b93a5fc3c23d56f9b49634742374e32f269e53f764caa2d5fcb43e3259f7eced` | USBHUB3 上层过滤内核驱动 |
| `usbip2_ude.cat` | 11,404 B | `84dd6cc5985857adf1514a9ee202210ff3ee1384c9be40fd49d6810e23e25f3a` | 虚拟主机控制器签名目录 |
| `usbip2_ude.inf` | 2,964 B | `1ae9e8dc497929de1a6be1291ae1dca6a19e7fd6c0351e8c266f65dd91f15073` | `ROOT\USBIP_WIN2\UDE` 驱动 INF |
| `usbip2_ude.sys` | 157,200 B | `abd4fc43dce40e027e4acc884cbfe92433e026206f6565c5ee5284a39441169a` | 虚拟 USB 3.x 主机控制器内核驱动 |
| `LICENSE.txt` | 1,332 B | — | BSD 2-Clause 许可证 |

## 安装与卸载方式

- **打包**：由 `client/src-tauri/tauri.windows.conf.json` 直接随 `bundle.resources` 打进安装目录的 `usbip\`，构建时**完全离线、不下载外部文件**。
- **安装**：在 `windows/hooks.nsh` 中调用 `airhand-plus.exe --install-usbip`（实现见 `src/host/usbip.rs`）：
  1. 若本机已安装官方 `usbip-win2` 或其他程序创建的 `ROOT\USBIP_WIN2\UDE` 设备，保持原样不动；
  2. 通过系统自带 `pnputil.exe /add-driver usbip2_filter.inf /install` 安装上层过滤驱动；
  3. 通过 Windows SetupAPI 创建根设备并调用 `UpdateDriverForPlugAndPlayDevicesW` 安装 `usbip2_ude.inf`；
  4. 在注册表 `HKLM\SOFTWARE\AirhandPlus\Usbip` 记下 Airhand Plus 安装的设备实例与 OEM INF。
- **卸载**：卸载 Airhand Plus 时若驱动由 Airhand Plus 安装，可勾选同时移除（调用 `airhand-plus.exe --uninstall-usbip`）；若由用户自行安装的官方 `usbip-win2`，卸载 Airhand Plus 时不会改动。
