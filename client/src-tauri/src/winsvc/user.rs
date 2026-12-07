use std::path::Path;

use anyhow::{Context, Result};
use tracing::{info, warn};
use windows::core::{HSTRING, w};
use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};

use super::{RUN_KEY, SERVICE_NAME};

const KEY: &str = r"Software\AirhandPlus";
const VALUE: &str = "UserInstall";

pub fn installed_here() -> bool {
    match (recorded(), std::env::current_exe()) {
        (Ok(Some(path)), Ok(me)) => super::same_file(&path, &me),
        (Ok(None), _) => false,
        (Err(e), _) => {
            warn!("can't read the per-user installation: {e:#}");
            false
        }
        (_, Err(e)) => {
            warn!("can't find this program's path: {e}");
            false
        }
    }
}

fn recorded() -> Result<Option<std::path::PathBuf>> {
    let value = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(KEY)
        .and_then(|k| k.get_value::<String, _>(VALUE));
    match value {
        Ok(path) => Ok(Some(path.into())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).context("reading the registry"),
    }
}

pub(super) fn install() -> Result<()> {
    let exe = std::env::current_exe()?;
    crate::config::ensure_file().context("can't create config.toml")?;
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(KEY)
        .context("can't create the registry key")?;
    key.set_value(VALUE, &exe.as_os_str())
        .context("can't record the installation")?;
    let autostart = crate::config::settings().autostart;
    if let Err(e) = apply_autostart(autostart) {
        warn!("can't apply the autostart setting: {e:#}");
    }
    info!(
        "Airhand Plus is installed for this user ({}, autostart {})",
        exe.display(),
        if autostart { "on" } else { "off" }
    );
    Ok(())
}

pub(super) fn unregister() -> Result<()> {
    let Some(path) = recorded()? else {
        return Ok(());
    };
    if path.exists() && !super::same_file(&path, &std::env::current_exe()?) {
        return Ok(());
    }
    apply_autostart(false)?;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = hkcu
        .open_subkey_with_flags(KEY, KEY_READ | KEY_SET_VALUE)
        .context("opening the registry key")?;
    key.delete_value(VALUE)
        .context("can't delete the recorded installation")?;
    if key.enum_keys().next().is_none() && key.enum_values().next().is_none() {
        drop(key);
        let _ = hkcu.delete_subkey(KEY);
    }
    info!("removed the per-user installation");
    Ok(())
}

pub fn choose_autostart(on: bool) -> Result<()> {
    apply_autostart(on)?;
    if on
        && let Err(e) =
            super::forget_startup_disabled(windows::Win32::System::Registry::HKEY_CURRENT_USER)
    {
        warn!("{e:#}");
    }
    Ok(())
}

/// 登录时自动启动：本用户的 `HKCU\...\Run` 里的 `AirhandPlus`。只在托盘里启动，不打开主窗口（[`crate::BACKGROUND_ARG`]）
pub fn apply_autostart(on: bool) -> Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if on {
        let exe = std::env::current_exe()?;
        let (run, _) = hkcu
            .create_subkey(RUN_KEY)
            .context("can't open the Run key")?;
        let value = format!("\"{}\" {}", exe.display(), crate::BACKGROUND_ARG);
        run.set_value(SERVICE_NAME, &value)
            .context("can't write the Run key")?;
    } else {
        let r = hkcu
            .open_subkey_with_flags(RUN_KEY, KEY_SET_VALUE)
            .and_then(|run| run.delete_value(SERVICE_NAME));
        match r {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            r => r.context("can't delete the Run key")?,
        }
    }
    Ok(())
}

pub fn step_aside() {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_ICONINFORMATION, MB_YESNO, MessageBoxW, SW_SHOWNORMAL,
    };
    if let Err(e) = apply_autostart(false) {
        warn!("can't turn off autostart: {e:#}");
    }
    let text = HSTRING::from(tr!(
        "这台电脑已经为所有用户安装了 Airhand Plus（作为系统服务运行）。仅为你安装的这一份不再运行，以免两个被控端同时运行，登录时也不再自动启动。\n\n要现在卸载仅为你安装的这一份吗？",
        "Airhand Plus is also installed for all users on this computer (as a system service). The copy installed just for you no longer runs, so that two hosts don't run at the same time, and no longer starts when you sign in.\n\nUninstall the copy installed just for you now?"
    ));
    let answer = unsafe { MessageBoxW(None, &text, w!("Airhand Plus"), MB_YESNO | MB_ICONINFORMATION) };
    if answer != IDYES {
        return;
    }
    let uninstaller = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("uninstall.exe")))
        .filter(|p| p.exists());
    match uninstaller {
        Some(path) => unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                &HSTRING::from(Path::new(&path)),
                None,
                None,
                SW_SHOWNORMAL,
            );
        },
        None => warn!("the uninstaller is missing"),
    }
}
