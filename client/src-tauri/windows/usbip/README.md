# usbip-win2 最小内核驱动包

Windows 被控端的虚拟 USB 键鼠、手柄与麦克风经此驱动接入（`src/host/input/windows.rs`、`src/host/gamepad.rs`、`src/host/mic/usb.rs`、`crates/airhand-dock/`；未装驱动或防窥期间键鼠自动走 `SendInput`）。此处离线内置来自 [usbip-win2](https://github.com/vadimgrn/usbip-win2) `v0.9.8.1`（`USBip-0.9.8.1-x64.exe`，SHA-256 `38cad6d4...a2752a8518a`、BSD-2-Clause）的 6 个 WHCP 已签名内核文件（共 ~241 KB，免 VC++ 运行库，`airhand-dock` 直接走 IOCTL）：

| 文件 | 大小 | SHA-256 | 说明 |
|---|---:|---|---|
| `usbip2_filter.cat` | 11,425 B | `f259d60bdb5ad9d7a976418bfc9156b788dfcec9b67c8d05d036eb03fb18ffe1` | 过滤驱动签名目录 |
| `usbip2_filter.inf` | 2,051 B | `b7fe01b04793d2f83cf3407601f2c835f1a10c2618e32a52c8fdef1da6b79bff` | `USB\ROOT_HUB30` INF |
| `usbip2_filter.sys` | 61,928 B | `b93a5fc3c23d56f9b49634742374e32f269e53f764caa2d5fcb43e3259f7eced` | USBHUB3 上层过滤驱动 |
| `usbip2_ude.cat` | 11,404 B | `84dd6cc5985857adf1514a9ee202210ff3ee1384c9be40fd49d6810e23e25f3a` | 虚拟控制器签名目录 |
| `usbip2_ude.inf` | 2,964 B | `1ae9e8dc497929de1a6be1291ae1dca6a19e7fd6c0351e8c266f65dd91f15073` | `ROOT\USBIP_WIN2\UDE` INF |
| `usbip2_ude.sys` | 157,200 B | `abd4fc43dce40e027e4acc884cbfe92433e026206f6565c5ee5284a39441169a` | 虚拟 USB 3.x 主机控制器 |

- **打包**：`tauri.windows.conf.json` 将本目录打进 `usbip\`（完全离线）。
- **安装/卸载**（`windows/hooks.nsh` 调用 `airhand-plus.exe --install-usbip` / `--uninstall-usbip`，见 `src/host/usbip.rs`）：若已有外部 `usbip-win2` 则跳过；否则 `pnputil` 装 filter + SetupAPI 创建根设备安装 UDE，并在 `HKLM\SOFTWARE\AirhandPlus\Usbip` 记录以便卸载清理。
