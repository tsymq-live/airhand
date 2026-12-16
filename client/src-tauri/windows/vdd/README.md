# 虚拟显示器驱动（MttVDD）

随 Windows 全用户安装包置于 `vdd\`（`windows/hooks.nsh` 调用 `--install-vdd`），供熄屏被控、按需自定义虚拟屏与物理屏幕隔离使用（`src/host/virtual_display/`；隐私屏保不需要此驱动）。来自 [Virtual Display Driver](https://github.com/VirtualDrivers/Virtual-Display-Driver) `25.7.23`（`VirtualDisplayDriver-x86.Driver.Only.zip`，SHA-256 `e2421069...44e418b3a`，MIT，SignPath 证书有效期至 2027-09-08，不支持 ARM64）。**切勿修改驱动文件**以保持 `mttvdd.cat` 签名有效（`.gitattributes` 锁定换行）：

| 文件 | SHA-256 |
|---|---|
| `MttVDD.inf` | `550d211fe481e74dfe3f9d724ed78be48b3a9113405965d683d9373e8d672f5d` |
| `mttvdd.cat` | `08a0093fc9b2e32b287a6f8a77ca4de0a31830d29fc33d2b13a918dc859468f6` |
| `MttVDD.dll` | `c9ca837f57a98fbd43bc416a7f535a95843626e7759eaf85cf0cd7ce334dbb05` |

更新时校验新发布包 SHA-256 与 `Get-AuthenticodeSignature` 后替换三文件；若 `vdd_settings.xml`、硬件 ID（`Root\MttVDD`）或 `HKLM\SOFTWARE\MikeTheTech\VirtualDisplayDriver` (`VDDPATH`) 变动，需同步修改 `src/host/virtual_display/device.rs`。
