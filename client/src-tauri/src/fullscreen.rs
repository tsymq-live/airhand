use tauri::WebviewWindow;

#[cfg(target_os = "macos")]
pub use mac::{reset, set};

pub fn is_on(window: &WebviewWindow) -> tauri::Result<bool> {
    #[cfg(target_os = "macos")]
    if mac::ACTIVE.load(std::sync::atomic::Ordering::Acquire) {
        return Ok(true);
    }
    window.is_fullscreen()
}

#[cfg(target_os = "macos")]
pub fn webview_inset() -> f64 {
    if mac::ACTIVE.load(std::sync::atomic::Ordering::Acquire) {
        mac::OVERSCAN
    } else {
        0.0
    }
}

#[cfg(not(target_os = "macos"))]
pub fn set(window: &WebviewWindow, on: bool) -> tauri::Result<()> {
    if on {
        window.set_fullscreen(true)?;
        pause_edge_resize(window, true)
    } else {
        pause_edge_resize(window, false)?;
        window.set_fullscreen(false)
    }
}

#[cfg(windows)]
fn pause_edge_resize(window: &WebviewWindow, paused: bool) -> tauri::Result<()> {
    window.set_resizable(!paused)
}

#[cfg(target_os = "linux")]
fn pause_edge_resize(window: &WebviewWindow, paused: bool) -> tauri::Result<()> {
    use glib::gobject_ffi;
    use glib::prelude::*;
    use glib::translate::IntoGlib;

    const PAUSED: &str = "airhand-edge-resize-paused";

    window.with_webview(move |wv| {
        let view = wv.inner();
        let obj = view.upcast_ref::<glib::Object>();
        // SAFETY: 只在主线程上读写自己的 key，类型始终是 bool
        let was = unsafe { obj.data::<bool>(PAUSED).is_some_and(|p| *p.as_ref()) };
        if was == paused {
            return;
        }
        unsafe {
            obj.set_data(PAUSED, paused);
            let signal = gobject_ffi::g_signal_lookup(
                c"motion-notify-event".as_ptr(),
                obj.type_().into_glib(),
            );
            if signal == 0 {
                return;
            }
            let block_or_unblock = if paused {
                gobject_ffi::g_signal_handlers_block_matched
            } else {
                gobject_ffi::g_signal_handlers_unblock_matched
            };
            use std::ptr::null_mut;
            block_or_unblock(
                obj.as_ptr().cast(),
                gobject_ffi::G_SIGNAL_MATCH_ID,
                signal,
                0,
                null_mut(),
                null_mut(),
                null_mut(),
            );
        }
    })
}

/// 之后 AppKit 不再把鼠标移动交给 WKWebView 的 tracking area，网页收不到 pointermove（只有点击能到，
///   [`OVERSCAN`]，圆角落到屏幕外面；WKWebView 在窗口里往里缩同样多，网页还是正好和屏幕一样大
#[cfg(target_os = "macos")]
mod mac {
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicBool, Ordering};

    use std::ffi::CString;

    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, Imp, Sel};
    use objc2::{ClassType, Encode, MainThreadMarker, MainThreadOnly, msg_send, sel};
    use objc2_app_kit::{
        NSApp, NSApplicationPresentationOptions as Options, NSBackingStoreType, NSColor, NSScreen,
        NSView, NSWindow, NSWindowButton, NSWindowCollectionBehavior, NSWindowOrderingMode,
        NSWindowStyleMask,
    };
    use objc2_foundation::{NSObjectProtocol, NSPoint, NSRect, NSSize};
    use tauri::{AppHandle, WebviewWindow};
    use tracing::warn;

    pub static ACTIVE: AtomicBool = AtomicBool::new(false);

    struct Saved {
        window: *const NSWindow,
        frame: NSRect,
        style: NSWindowStyleMask,
        movable: bool,
        shadow: bool,
        options: Options,
        backstop: Retained<NSWindow>,
    }

    thread_local! {
        static SAVED: RefCell<Option<Saved>> = const { RefCell::new(None) };
    }

    pub(super) const OVERSCAN: f64 = 24.0;

    const BUTTONS: [NSWindowButton; 3] = [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ];

    pub fn set(window: &WebviewWindow, on: bool) -> tauri::Result<()> {
        let w = window.clone();
        window.run_on_main_thread(move || {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let Ok(ptr) = w.ns_window() else {
                return;
            };
            // SAFETY: Tauri 给的是这个窗口的 NSWindow，在主线程上使用
            let Some(ns_window) = (unsafe { ptr.cast::<NSWindow>().as_ref() }) else {
                return;
            };
            if on {
                enter(&w, ns_window, mtm);
            } else {
                leave(&w, ns_window, mtm);
            }
        })
    }

    fn enter(w: &WebviewWindow, window: &NSWindow, mtm: MainThreadMarker) {
        if SAVED.with_borrow(Option::is_some)
            || window.styleMask().contains(NSWindowStyleMask::FullScreen)
        {
            return;
        }
        let Some(screen) = window.screen() else {
            return;
        };
        let frame = screen.frame();
        let app = NSApp(mtm);
        let backstop = backstop(frame, mtm);
        let overscanned = NSRect::new(
            NSPoint::new(frame.origin.x - OVERSCAN, frame.origin.y - OVERSCAN),
            NSSize::new(
                frame.size.width + 2.0 * OVERSCAN,
                frame.size.height + 2.0 * OVERSCAN,
            ),
        );
        allow_offscreen();
        SAVED.set(Some(Saved {
            window,
            frame: window.frame(),
            style: window.styleMask(),
            movable: window.isMovable(),
            shadow: window.hasShadow(),
            options: app.presentationOptions(),
            backstop: backstop.clone(),
        }));
        ACTIVE.store(true, Ordering::Release);

        app.setPresentationOptions(Options::HideDock | Options::HideMenuBar);
        for b in BUTTONS {
            if let Some(b) = window.standardWindowButton(b) {
                b.setHidden(true);
            }
        }
        window.setStyleMask(window.styleMask() & !NSWindowStyleMask::Resizable);
        window.setMovable(false);
        window.setHasShadow(false);
        window.setFrame_display(overscanned, true);
        inset_webview(w, OVERSCAN);
        backstop.orderWindow_relativeTo(NSWindowOrderingMode::Below, window.windowNumber());

        let top = notch_height(&screen);
        let _ = w.eval(format!(
            "document.documentElement.style.setProperty('--fullscreen-top', '{top}px')"
        ));
    }

    fn leave(w: &WebviewWindow, window: &NSWindow, mtm: MainThreadMarker) {
        if !SAVED.with_borrow(|s| s.as_ref().is_some_and(|s| std::ptr::eq(s.window, window))) {
            return;
        }
        let Some(saved) = SAVED.take() else {
            return;
        };
        ACTIVE.store(false, Ordering::Release);
        window.setStyleMask(saved.style);
        for b in BUTTONS {
            if let Some(b) = window.standardWindowButton(b) {
                b.setHidden(false);
            }
        }
        window.setMovable(saved.movable);
        window.setHasShadow(saved.shadow);
        window.setFrame_display(saved.frame, true);
        inset_webview(w, 0.0);
        saved.backstop.close();
        NSApp(mtm).setPresentationOptions(saved.options);
    }

    pub fn reset(app: &AppHandle) {
        let _ = app.run_on_main_thread(|| {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            if let Some(saved) = SAVED.take() {
                ACTIVE.store(false, Ordering::Release);
                saved.backstop.close();
                NSApp(mtm).setPresentationOptions(saved.options);
            }
        });
    }

    fn backstop(frame: NSRect, mtm: MainThreadMarker) -> Retained<NSWindow> {
        // SAFETY: 普通的无边框窗口；关掉后不自动释放，由 Retained 管理
        let w = unsafe {
            let w = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            );
            w.setReleasedWhenClosed(false);
            w
        };
        w.setBackgroundColor(Some(&NSColor::blackColor()));
        w.setIgnoresMouseEvents(true);
        w.setHasShadow(false);
        w.setExcludedFromWindowsMenu(true);
        w.setCollectionBehavior(
            NSWindowCollectionBehavior::Transient | NSWindowCollectionBehavior::IgnoresCycle,
        );
        w
    }

    fn allow_offscreen() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let Some(class) = AnyClass::get(c"TaoWindow") else {
                warn!("tao's window class not found: fullscreen keeps rounded corners");
                return;
            };
            type Constrain =
                unsafe extern "C-unwind" fn(&NSWindow, Sel, NSRect, *mut NSScreen) -> NSRect;
            let types = CString::new(format!("{0}@:{0}@", NSRect::ENCODING)).unwrap();
            // SAFETY: 参数和返回值与 NSWindow 的 constrainFrameRect:toScreen: 相同
            let added = unsafe {
                let imp = std::mem::transmute::<Constrain, Imp>(constrain);
                objc2::ffi::class_addMethod(
                    (class as *const AnyClass).cast_mut(),
                    sel!(constrainFrameRect:toScreen:),
                    imp,
                    types.as_ptr(),
                )
            };
            if !added.as_bool() {
                warn!(
                    "tao's window already constrains its frame: fullscreen keeps rounded corners"
                );
            }
        });
    }

    unsafe extern "C-unwind" fn constrain(
        this: &NSWindow,
        _cmd: Sel,
        frame: NSRect,
        screen: *mut NSScreen,
    ) -> NSRect {
        if SAVED.with_borrow(|s| s.as_ref().is_some_and(|s| std::ptr::eq(s.window, this))) {
            return frame;
        }
        // SAFETY: 原样交给 NSWindow 的实现
        unsafe {
            msg_send![super(this, NSWindow::class()), constrainFrameRect: frame, toScreen: screen.as_ref()]
        }
    }

    /// WKWebView 离窗口内容区四边的距离（它跟着窗口改大小时保持这个距离）
    fn inset_webview(w: &WebviewWindow, inset: f64) {
        let _ = w.with_webview(move |wv| {
            // SAFETY: 在主线程上；inner 是 WKWebView
            let Some(view) = (unsafe { wv.inner().cast::<NSView>().as_ref() }) else {
                return;
            };
            // SAFETY: 只是拿父视图来量大小（它是窗口的 contentView）
            let Some(parent) = (unsafe { view.superview() }) else {
                return;
            };
            let b = parent.bounds();
            view.setFrame(NSRect::new(
                NSPoint::new(b.origin.x + inset, b.origin.y + inset),
                NSSize::new(b.size.width - 2.0 * inset, b.size.height - 2.0 * inset),
            ));
        });
    }

    fn notch_height(screen: &NSScreen) -> f64 {
        if screen.respondsToSelector(sel!(safeAreaInsets)) {
            screen.safeAreaInsets().top
        } else {
            0.0
        }
    }
}
