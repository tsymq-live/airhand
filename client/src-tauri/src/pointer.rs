use anyhow::Result;
use tauri::WebviewWindow;

#[cfg(windows)]
pub fn warp(window: &WebviewWindow, x: f64, y: f64) -> Result<()> {
    window.set_cursor_position(tauri::PhysicalPosition::new(x, y))?;
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn warp(window: &WebviewWindow, x: f64, y: f64) -> Result<()> {
    let scale = window.scale_factor()?;
    let inset = crate::fullscreen::webview_inset();
    window.set_cursor_position(tauri::LogicalPosition::new(
        x / scale + inset,
        y / scale + inset,
    ))?;
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn warp(window: &WebviewWindow, x: f64, y: f64) -> Result<()> {
    use std::cell::RefCell;

    use anyhow::{Context, bail};
    use x11rb::protocol::xproto::ConnectionExt as _;

    use crate::host::x11::X11;

    thread_local! {
        static X: RefCell<Option<X11>> = const { RefCell::new(None) };
    }

    if wayland() {
        bail!("programs can't move the pointer in a Wayland session");
    }
    let origin = window.inner_position()?;
    let at = |o: i32, v: f64| {
        i16::try_from(o.saturating_add(v.round() as i32)).context("the position is off the screen")
    };
    let (to_x, to_y) = (at(origin.x, x)?, at(origin.y, y)?);
    X.with_borrow_mut(|conn| {
        if conn.is_none() {
            *conn = Some(X11::connect()?);
        }
        let x11 = conn.as_ref().expect("connected above");
        let moved = x11
            .conn
            .warp_pointer(x11rb::NONE, x11.root(), 0, 0, 0, 0, to_x, to_y)
            .map_err(anyhow::Error::from)
            .and_then(|_| x11.sync());
        if moved.is_err() {
            *conn = None;
        }
        moved
    })
}

#[cfg(target_os = "linux")]
fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
}
