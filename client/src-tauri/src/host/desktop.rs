use std::cell::RefCell;

use tracing::debug;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, DESKTOP_CREATEWINDOW,
    DESKTOP_HOOKCONTROL, DESKTOP_READOBJECTS, DESKTOP_SWITCHDESKTOP, DESKTOP_WRITEOBJECTS,
    GetThreadDesktop, GetUserObjectInformationW, HDESK, OpenInputDesktop, SetThreadDesktop,
    UOI_NAME,
};
use windows::Win32::System::Threading::GetCurrentThreadId;

struct AttachedDesktop {
    original: Option<HDESK>,
    current: Option<HDESK>,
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
        })
    };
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

pub fn on_input_desktop() -> bool {
    unsafe {
        let Ok(input) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)
        else {
            return true;
        };
        let target = name(input);
        let _ = CloseDesktop(input);
        let current = GetThreadDesktop(GetCurrentThreadId()).ok().and_then(name);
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

pub fn follow() -> bool {
    unsafe {
        let access = DESKTOP_ACCESS_FLAGS(
            DESKTOP_READOBJECTS.0
                | DESKTOP_WRITEOBJECTS.0
                | DESKTOP_HOOKCONTROL.0
                | DESKTOP_CREATEWINDOW.0
                | DESKTOP_SWITCHDESKTOP.0,
        );
        let Ok(input) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, access) else {
            return false;
        };
        let current = GetThreadDesktop(GetCurrentThreadId()).ok();
        let target = name(input);
        if target.is_some() && current.and_then(name) == target {
            let _ = CloseDesktop(input);
            return true;
        }
        if let Err(e) = SetThreadDesktop(input) {
            debug!("can't switch to the input desktop {target:?}: {e}");
            let _ = CloseDesktop(input);
            return false;
        }
        debug!("switched to the input desktop {target:?}");
        ATTACHED.with_borrow_mut(|state| {
            if state.original.is_none() {
                state.original = current;
            }
            if let Some(old) = state.current.replace(input) {
                let _ = CloseDesktop(old);
            }
        });
        true
    }
}
