use std::ffi::{c_char, c_void};
use std::ptr::NonNull;
use std::sync::{Once, OnceLock};
use std::time::Instant;

use airhand_proto::session::DisplayInfo;
use anyhow::{Result, anyhow};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString, CFType};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayIsMain,
    CGDisplayMirrorsDisplay, CGDisplayMode, CGError, CGGetActiveDisplayList,
    CGGetOnlineDisplayList, CGSessionCopyCurrentDictionary,
};
use objc2_core_media::{CMClock, CMTime, CMTimeFlags};

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGPreflightPostEventAccess() -> bool;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> u8;
    static kAXTrustedCheckOptionPrompt: *const c_void;
}

type IoObject = u32;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> IoObject;
    fn IORegistryEntryCreateCFProperty(
        entry: IoObject,
        key: &CFString,
        allocator: *const c_void,
        options: u32,
    ) -> Option<NonNull<CFType>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permissions {
    pub screen: bool,
    pub input: bool,
}

pub fn permissions() -> Permissions {
    Permissions {
        screen: screen_allowed(),
        input: input_allowed(),
    }
}

pub fn screen_allowed() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

pub fn input_allowed() -> bool {
    unsafe { AXIsProcessTrusted() != 0 || CGPreflightPostEventAccess() }
}

/// 启动时只自动请求一次。先请求屏幕录制，再请求辅助功能，避免两个系统提示抢在一起。
pub fn request_permissions() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| request_screen_then(request_input_if_needed));
}

/// 等 AppKit 处理完启动事件再请求。部分系统上只调 CGRequestScreenCaptureAccess
/// 并不会把 App 列在“屏幕与系统录音”里，未获授权时再用实际采集所用的 ScreenCaptureKit 请求。
fn request_screen_then(next: fn()) {
    dispatch2::DispatchQueue::main().exec_async(move || {
        if screen_allowed() || unsafe { CGRequestScreenCaptureAccess() } {
            next();
        } else {
            super::sck::request_access(next);
        }
    });
}

fn request_input_if_needed() {
    if crate::EXITING.load(std::sync::atomic::Ordering::Acquire) {
        return;
    }
    let p = permissions();
    tracing::info!(screen = p.screen, input = p.input, "macOS permissions");
    if !p.input {
        unsafe {
            let key = &*(kAXTrustedCheckOptionPrompt as *const CFString);
            let options = CFDictionary::<CFString, CFBoolean>::from_slices(
                &[key],
                &[CFBoolean::new(true)],
            );
            AXIsProcessTrustedWithOptions(
                objc2_core_foundation::CFRetained::as_ptr(&options)
                    .as_ptr()
                    .cast(),
            );
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum PrivacyPane {
    ScreenRecording,
    Accessibility,
}

pub fn open_privacy_settings(pane: PrivacyPane) {
    match pane {
        // 用户主动点了“打开设置”：如果启动时没登记上，先重试再让系统设置加载列表。
        PrivacyPane::ScreenRecording => request_screen_then(|| open_pane("Privacy_ScreenCapture")),
        PrivacyPane::Accessibility => open_pane("Privacy_Accessibility"),
    }
}

fn open_pane(anchor: &str) {
    let url = format!("x-apple.systempreferences:com.apple.preference.security?{anchor}");
    std::thread::spawn(move || {
        if let Err(e) = std::process::Command::new("/usr/bin/open")
            .arg(url)
            .status()
        {
            tracing::warn!("can't open System Settings: {e}");
        }
    });
}

#[derive(Debug)]
pub struct PermissionDenied;

impl std::fmt::Display for PermissionDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "the Screen & System Audio Recording permission isn't granted (System Settings → Privacy & Security)",
        )
    }
}

impl std::error::Error for PermissionDenied {}

pub fn check_screen_permission() -> Result<()> {
    if !screen_allowed() {
        return Err(PermissionDenied.into());
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    pub id: CGDirectDisplayID,
    pub x: f64,
    pub y: f64,
    pub points_w: f64,
    pub points_h: f64,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

impl Display {
    pub fn scale(&self) -> f64 {
        if self.points_w > 0.0 {
            self.width as f64 / self.points_w
        } else {
            1.0
        }
    }
}

pub fn online_display_ids() -> Vec<CGDirectDisplayID> {
    let mut ids = [0 as CGDirectDisplayID; 32];
    let mut n = 0u32;
    if unsafe { CGGetOnlineDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut n) }
        != CGError::Success
    {
        return Vec::new();
    }
    ids[..(n as usize).min(ids.len())].to_vec()
}

pub fn displays() -> Vec<Display> {
    let mut ids = [0 as CGDirectDisplayID; 32];
    let mut n = 0u32;
    if unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut n) }
        != CGError::Success
    {
        return Vec::new();
    }
    let mut list: Vec<Display> = ids[..(n as usize).min(ids.len())]
        .iter()
        .filter(|&&id| CGDisplayMirrorsDisplay(id) == 0)
        .map(|&id| {
            let b = CGDisplayBounds(id);
            let (pw, ph) = super::virtual_display::pixels(id)
                .map(|(w, h)| (w as usize, h as usize))
                .or_else(|| {
                    let mode = CGDisplayCopyDisplayMode(id)?;
                    Some((
                        CGDisplayMode::pixel_width(Some(&mode)),
                        CGDisplayMode::pixel_height(Some(&mode)),
                    ))
                })
                .filter(|&(w, h)| w > 0 && h > 0)
                .unwrap_or((b.size.width as usize, b.size.height as usize));
            Display {
                id,
                x: b.origin.x,
                y: b.origin.y,
                points_w: b.size.width,
                points_h: b.size.height,
                width: pw as u32,
                height: ph as u32,
                primary: CGDisplayIsMain(id),
            }
        })
        .filter(|d| d.width > 0 && d.height > 0)
        .collect();
    list.sort_by(|a, b| {
        (!a.primary, a.x, a.y)
            .partial_cmp(&(!b.primary, b.x, b.y))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    if !list.iter().any(|d| d.primary)
        && let Some(first) = list.first_mut()
    {
        first.primary = true;
    }
    list
}

pub fn display(index: u8) -> Result<Display> {
    displays()
        .into_iter()
        .nth(index as usize)
        .ok_or_else(|| anyhow!("display {index} doesn't exist"))
}

pub fn display_infos() -> Vec<DisplayInfo> {
    displays()
        .into_iter()
        .enumerate()
        .map(|(i, d)| DisplayInfo {
            index: i as u8,
            name: if d.primary {
                "Main".into()
            } else {
                format!("Display {}", d.id)
            },
            x: d.x.round() as i32,
            y: d.y.round() as i32,
            width: d.width,
            height: d.height,
            primary: d.primary,
        })
        .collect()
}

pub(super) fn power_root() -> u32 {
    static ROOT: OnceLock<IoObject> = OnceLock::new();
    *ROOT.get_or_init(|| unsafe {
        IOServiceGetMatchingService(0, IOServiceMatching(c"IOPMrootDomain".as_ptr()))
    })
}

pub fn lid_state() -> Option<bool> {
    let root = power_root();
    if root == 0 {
        return None;
    }
    let key = CFString::from_static_str("AppleClamshellState");
    let value = unsafe { IORegistryEntryCreateCFProperty(root, &key, std::ptr::null(), 0) }?;
    let value = unsafe { CFRetained::from_raw(value) };
    value.downcast_ref::<CFBoolean>().map(CFBoolean::as_bool)
}

pub fn lid_closed() -> bool {
    lid_state() == Some(true)
}

const SCREEN_IS_LOCKED: &str = "CGSSessionScreenIsLocked";

pub fn screen_locked() -> Option<bool> {
    let session = CGSessionCopyCurrentDictionary()?;
    let session: CFRetained<CFDictionary<CFString, CFType>> =
        unsafe { CFRetained::cast_unchecked(session) };
    Some(is_locked(&session))
}

fn is_locked(session: &CFDictionary<CFString, CFType>) -> bool {
    session
        .get(&CFString::from_static_str(SCREEN_IS_LOCKED))
        .and_then(|v| v.downcast_ref::<CFBoolean>().map(CFBoolean::as_bool))
        .unwrap_or(false)
}

pub fn instant_from_host_time(t: CMTime) -> Option<Instant> {
    if !t.flags.contains(CMTimeFlags::Valid) || t.timescale <= 0 {
        return None;
    }
    let now = unsafe { CMClock::host_time_clock().time() };
    let age = unsafe { now.seconds() - t.seconds() };
    crate::host::clock::ago(age)
}

pub fn raise_thread_qos() {
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_displays() {
        let list = displays();
        println!("{list:#?}");
        if let Some(first) = list.first() {
            assert!(first.primary);
            assert!(first.scale() >= 1.0);
            assert_eq!(display(0).unwrap(), *first);
        }
        assert!(display(200).is_err());
    }

    #[test]
    fn lid() {
        let state = lid_state();
        println!("lid closed: {state:?}");
        assert_eq!(lid_closed(), state == Some(true));
        let online = online_display_ids();
        for d in displays() {
            assert!(online.contains(&d.id), "{d:?}");
        }
    }

    #[test]
    fn lock_flag() {
        let key = CFString::from_static_str(SCREEN_IS_LOCKED);
        let other = CFString::from_static_str("kCGSessionOnConsoleKey");
        let yes: &CFType = CFBoolean::new(true);
        let no: &CFType = CFBoolean::new(false);
        let text = CFString::from_static_str("1");
        let dict = |k: &CFString, v: &CFType| CFDictionary::from_slices(&[k], &[v]);
        assert!(is_locked(&dict(&key, yes)));
        assert!(!is_locked(&dict(&key, no)));
        assert!(!is_locked(&dict(&other, yes)));
        assert!(!is_locked(&dict(&key, &text)));
        println!("screen locked: {:?}", screen_locked());
    }

    #[test]
    fn permission_error_is_recognized() {
        let e = anyhow::Error::from(PermissionDenied).context("opening the capture");
        assert!(crate::host::missing_permission(&e));
        assert!(!crate::host::missing_permission(&anyhow!(
            "SCStreamErrorDomain -3801"
        )));
    }

    #[test]
    fn host_time_conversion() {
        let now = unsafe { CMClock::host_time_clock().time() };
        let earlier = unsafe { CMTime::new(now.value - now.timescale as i64 / 10, now.timescale) };
        let t = instant_from_host_time(earlier).unwrap();
        let ago = t.elapsed().as_secs_f64();
        assert!((0.099..0.11).contains(&ago), "{ago}");
        let invalid = CMTime {
            flags: CMTimeFlags(0),
            ..now
        };
        assert!(instant_from_host_time(invalid).is_none());
    }
}
