use std::cell::RefCell;
use std::time::{Duration, Instant};

use tracing::{info, warn};
use windows::Win32::Foundation::{GENERIC_ALL, HANDLE};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, DESKTOP_CREATEWINDOW,
    DESKTOP_HOOKCONTROL, DESKTOP_READOBJECTS, DESKTOP_SWITCHDESKTOP, DESKTOP_WRITEOBJECTS,
    GetThreadDesktop, GetUserObjectInformationW, HDESK, OpenInputDesktop, SetThreadDesktop,
    UOI_NAME,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::core::HRESULT;

const WARN_INTERVAL: Duration = Duration::from_secs(5);
const DESKTOP_JOURNALPLAYBACK_BIT: u32 = 0x0020;
const HRESULT_ERROR_BUSY: HRESULT = HRESULT(0x8007_00AA_u32 as i32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowOutcome {
    AlreadyOn,
    Switched,
    OpenFailed,
    SetFailed { busy: bool },
}

struct AttachedDesktop {
    original: Option<HDESK>,
    current: Option<HDESK>,
    last_warn: Option<Instant>,
}

impl Drop for AttachedDesktop {
    fn drop(&mut self) {
        if let Some(orig) = self.original {
            unsafe {
                let _ = SetThreadDesktop(orig);
            }
        }
        if let Some(cur) = self.current.take() {
            unsafe {
                let _ = CloseDesktop(cur);
            }
        }
    }
}

thread_local! {
    static ATTACHED: RefCell<AttachedDesktop> = const {
        RefCell::new(AttachedDesktop {
            original: None,
            current: None,
            last_warn: None,
        })
    };
}

fn should_warn_desktop_err() -> bool {
    ATTACHED.with_borrow_mut(|state| {
        let now = Instant::now();
        match state.last_warn {
            Some(prev) if now.duration_since(prev) < WARN_INTERVAL => false,
            _ => {
                state.last_warn = Some(now);
                true
            }
        }
    })
}

fn name(desk: HDESK) -> Option<String> {
    let mut buf = [0u16; 128];
    let mut needed = 0u32;
    unsafe {
        GetUserObjectInformationW(
            HANDLE(desk.0),
            UOI_NAME,
            Some(buf.as_mut_ptr().cast()),
            (buf.len() * 2) as u32,
            Some(&mut needed),
        )
        .ok()?;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

pub fn current_name() -> Option<String> {
    unsafe { GetThreadDesktop(GetCurrentThreadId()).ok().and_then(name) }
}

pub fn on_input_desktop() -> bool {
    unsafe {
        let Ok(input) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)
        else {
            return true;
        };
        let target = name(input);
        let _ = CloseDesktop(input);
        let current = current_name();
        target.is_none() || current == target
    }
}

pub fn input_is_secure() -> bool {
    unsafe {
        let Ok(input) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)
        else {
            return true;
        };
        let target = name(input);
        let _ = CloseDesktop(input);
        target.is_some_and(|n| n.eq_ignore_ascii_case("Winlogon"))
    }
}

pub fn user_desktop() -> bool {
    unsafe {
        let Ok(input) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)
        else {
            return false;
        };
        let target = name(input);
        let _ = CloseDesktop(input);
        target
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("Default"))
            && current_name() == target
    }
}

fn open_input_desktop_for_follow() -> windows::core::Result<HDESK> {
    match unsafe {
        OpenInputDesktop(
            DESKTOP_CONTROL_FLAGS(0),
            false,
            DESKTOP_ACCESS_FLAGS(GENERIC_ALL.0),
        )
    } {
        Ok(h) => Ok(h),
        Err(first_err) => {
            let fallback = DESKTOP_ACCESS_FLAGS(
                DESKTOP_READOBJECTS.0
                    | DESKTOP_WRITEOBJECTS.0
                    | DESKTOP_HOOKCONTROL.0
                    | DESKTOP_CREATEWINDOW.0
                    | DESKTOP_SWITCHDESKTOP.0
                    | DESKTOP_JOURNALPLAYBACK_BIT,
            );
            match unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, fallback) } {
                Ok(h) => {
                    if should_warn_desktop_err() {
                        warn!(
                            "OpenInputDesktop(GENERIC_ALL) failed ({first_err}); fell back to narrowed desktop access"
                        );
                    }
                    Ok(h)
                }
                Err(_) => Err(first_err),
            }
        }
    }
}

pub fn follow_detailed() -> FollowOutcome {
    let input = match open_input_desktop_for_follow() {
        Ok(h) => h,
        Err(e) => {
            if should_warn_desktop_err() {
                warn!("OpenInputDesktop failed: {e}");
            }
            return FollowOutcome::OpenFailed;
        }
    };
    unsafe {
        let current = GetThreadDesktop(GetCurrentThreadId()).ok();
        let current_name = current.and_then(name);
        let target = name(input);
        if target.is_some() && current_name == target {
            let _ = CloseDesktop(input);
            return FollowOutcome::AlreadyOn;
        }
        if let Err(e) = SetThreadDesktop(input) {
            let busy = e.code() == HRESULT_ERROR_BUSY;
            if should_warn_desktop_err() {
                warn!(
                    from = ?current_name,
                    to = ?target,
                    busy,
                    "can't switch to the input desktop: {e}"
                );
            }
            let _ = CloseDesktop(input);
            return FollowOutcome::SetFailed { busy };
        }
        info!(from = ?current_name, to = ?target, "switched to the input desktop");
        ATTACHED.with_borrow_mut(|state| {
            if state.original.is_none() {
                state.original = current;
            }
            if let Some(old) = state.current.replace(input) {
                let _ = CloseDesktop(old);
            }
        });
        FollowOutcome::Switched
    }
}

pub fn follow() -> bool {
    matches!(
        follow_detailed(),
        FollowOutcome::AlreadyOn | FollowOutcome::Switched
    )
}
