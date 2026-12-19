//! 只覆盖远控窗口的 AppUserModelID，主控制台继续匹配安装程序创建的快捷方式。
use tauri::{WebviewWindow, image::Image};
use tracing::warn;
use windows::Win32::{
    Foundation::{HWND, LPARAM, PROPERTYKEY, WPARAM},
    System::{
        Com::StructuredStorage::{PROPVARIANT, PVCHF_DEFAULT, PropVariantChangeType},
        Variant::VT_LPWSTR,
    },
    UI::{
        Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow},
        WindowsAndMessaging::{ICON_BIG, ICON_SMALL, SendMessageW, WM_GETICON, WM_SETICON},
    },
};
use windows::core::GUID;

const REMOTE_ICON: &[u8] = include_bytes!("../../src/assets/remote-window.png");
const REMOTE_ID: &str = "app.airhandplus.client.Remote";
// PKEY_AppUserModel_ID (propkey.h)
const APP_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
    pid: 5,
};

/// 在首次显示前设置。主远控窗口和弹出的显示器、应用窗口共用一组。
pub(super) fn configure_remote(window: &WebviewWindow) {
    let w = window.clone();
    if let Err(e) = window.run_on_main_thread(move || {
        let Ok(hwnd) = w.hwnd() else { return };
        if let Err(e) = set_group(hwnd) {
            warn!("cannot set remote taskbar group: {e}");
        }
        if let Err(e) = Image::from_bytes(REMOTE_ICON).and_then(|icon| w.set_icon(icon)) {
            warn!("cannot set remote window icon: {e}");
            return;
        }
        // tao 的 set_window_icon 只设置 ICON_SMALL。任务栏和 Alt+Tab 还需
        // ICON_BIG，复用由 tao 持有至窗口销毁的同一个 HICON。
        unsafe {
            let icon = SendMessageW(hwnd, WM_GETICON, Some(WPARAM(ICON_SMALL as usize)), None);
            if icon.0 != 0 {
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_BIG as usize)),
                    Some(LPARAM(icon.0)),
                );
            }
        }
    }) {
        warn!("cannot configure remote taskbar: {e}");
    }
}

fn set_group(hwnd: HWND) -> windows::core::Result<()> {
    // 在窗口所属的 UI 线程使用 Shell 属性存储。PROPVARIANT::from(&str)
    // 生成 VT_BSTR，而 AppUserModelID 的规范类型为 VT_LPWSTR。
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd)?;
        let mut id = PROPVARIANT::default();
        PropVariantChangeType(
            &mut id,
            &PROPVARIANT::from(REMOTE_ID),
            PVCHF_DEFAULT,
            VT_LPWSTR,
        )?;
        store.SetValue(&APP_ID, &id)?;
    }
    Ok(())
}
