//! 主控制台继续匹配安装程序的快捷方式，远控窗口使用自己的任务栏组和图标。
use tauri::WebviewWindow;
use tracing::warn;
use windows::Win32::{
    Foundation::{HWND, LPARAM, PROPERTYKEY, WPARAM},
    System::{
        Com::StructuredStorage::{PROPVARIANT, PVCHF_DEFAULT, PropVariantChangeType},
        LibraryLoader::GetModuleHandleW,
        Variant::VT_LPWSTR,
    },
    UI::{
        Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow},
        WindowsAndMessaging::{ICON_BIG, ICON_SMALL, LoadIconW, SendMessageW, WM_SETICON},
    },
};
use windows::core::{GUID, PCWSTR};

// 新标识避免复用旧版本由 Explorer 缓存的主程序图标。
const REMOTE_ID: &str = "app.airhandplus.client.RemoteControl";
// 与 build.rs 中的 ICON 和 STRINGTABLE 对应。
const ICON_ID: u16 = 32513;
const NAME_ID: u16 = 32514;

// System.AppUserModel.* (propkey.h)
const fn app_key(pid: u32) -> PROPERTYKEY {
    PROPERTYKEY {
        fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
        pid,
    }
}

const RELAUNCH_COMMAND: PROPERTYKEY = app_key(2);
const RELAUNCH_ICON: PROPERTYKEY = app_key(3);
const RELAUNCH_NAME: PROPERTYKEY = app_key(4);
const APP_ID: PROPERTYKEY = app_key(5);

pub(super) fn configure_remote(window: &WebviewWindow) {
    let w = window.clone();
    if let Err(e) = window.run_on_main_thread(move || {
        let Ok(hwnd) = w.hwnd() else { return };
        if let Err(e) = set_icons(hwnd) {
            warn!("cannot load remote window icon: {e}");
        }
        if let Err(e) = set_group(hwnd) {
            warn!("cannot set remote taskbar group: {e}");
        }
    }) {
        warn!("cannot configure remote taskbar: {e}");
    }
}

fn set_icons(hwnd: HWND) -> windows::core::Result<()> {
    // 使用 EXE 内共享的 HICON，不依赖窗口库异步更新小图标的时机。
    unsafe {
        let module = GetModuleHandleW(None)?;
        let icon = LoadIconW(Some(module.into()), PCWSTR(ICON_ID as usize as *const u16))?;
        for size in [ICON_SMALL, ICON_BIG] {
            SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(size as usize)),
                Some(LPARAM(icon.0 as isize)),
            );
        }
    }
    Ok(())
}

fn set_group(hwnd: HWND) -> anyhow::Result<()> {
    let store: IPropertyStore = unsafe { SHGetPropertyStoreForWindow(hwnd)? };
    // Explorer 在设置 AppID 时读取整组的重新启动信息。窗口的 WM_SETICON
    // 只作用于单个窗口，组图标需要指定可从磁盘读取的资源。
    if let Err(e) = set_relaunch(&store) {
        warn!("cannot set remote taskbar resources: {e}");
    }
    set_string(&store, &APP_ID, REMOTE_ID)?;
    Ok(())
}

fn set_relaunch(store: &IPropertyStore) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let path = exe.display();
    set_string(store, &RELAUNCH_COMMAND, &format!(r#""{path}""#))?;
    set_string(store, &RELAUNCH_NAME, &format!("@{path},-{NAME_ID}"))?;
    set_string(store, &RELAUNCH_ICON, &format!("{path},-{ICON_ID}"))?;
    Ok(())
}

fn set_string(store: &IPropertyStore, key: &PROPERTYKEY, value: &str) -> windows::core::Result<()> {
    // PROPVARIANT::from(&str) 生成 VT_BSTR，Shell 字符串属性要求 VT_LPWSTR。
    unsafe {
        let mut text = PROPVARIANT::default();
        PropVariantChangeType(&mut text, &PROPVARIANT::from(value), PVCHF_DEFAULT, VT_LPWSTR)?;
        store.SetValue(key, &text)
    }
}
