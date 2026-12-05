# airhand-dock

Virtual USB devices over USB/IP (plus Linux `uinput` fallback): emulates a wired Xbox 360 controller (`045E:028E`) and USB Audio Class 1.0 microphone (`Airhand Plus Microphone`) using native OS drivers (`usbip-win2` on Windows 10 1903+/11; `vhci-hcd` or `/dev/uinput` on Linux).

## How it works

- **Windows**: Serves devices over loopback TCP (restricted to the kernel System importer) and attaches via `usbip-win2` IOCTLs (`xusb22` / `usbaudio.sys`).
- **Linux**: Hands a socketpair directly to `vhci-hcd` via sysfs as root, or emulates `xpad` in userspace via `/dev/uinput` for gamepads (measured ~55 µs latency on `vhci-hcd`).
- **Export**: Plain USB/IP server mode for `usbip attach`.

## Usage (Rust)

```rust
use airhand_dock::{Buttons, Dock, GamepadState, Microphone, MicrophoneConfig, Xbox360};

let dock = Dock::new()?;
let pad = Xbox360::new();
pad.on_output(|out| println!("rumble {}/{} player {:?}", out.large_motor, out.small_motor, out.player()));
let _pad_guard = dock.plug(&pad)?;
pad.set_state(&GamepadState { buttons: Buttons::A | Buttons::DPAD_UP, left_trigger: 255, ..Default::default() });

let mic = Microphone::with_config(MicrophoneConfig::default().product("My Microphone").serial("MYMIC1"))?;
let _mic_guard = dock.plug(&mic)?;
```

Sidecar CLI (`airhand-dock serve` / `status` / `demo`) and C ABI (`airhand_dock.h`) are supported upstream (`sqlpxc/airhand-dock`).

## Testing

```bash
cargo test --manifest-path crates/airhand-dock/Cargo.toml
# Real kernel E2E (requires root + vhci-hcd / uinput):
cargo test --manifest-path crates/airhand-dock/Cargo.toml --test vhci_e2e -- --ignored --test-threads=1
cargo test --manifest-path crates/airhand-dock/Cargo.toml --test uinput_e2e -- --ignored --test-threads=1
```

## License

[MIT](LICENSE)
