use std::sync::Mutex;

use airhand_dock::Dock;
use tracing::info;

static DOCK: Mutex<Option<Dock>> = Mutex::new(None);
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn get() -> airhand_dock::Result<Dock> {
    let mut dock = DOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(d) = &*dock {
        return Ok(d.clone());
    }
    match Dock::new() {
        Ok(d) => {
            info!(backend = %d.backend(), "opened the virtual device dock");
            *dock = Some(d.clone());
            drop(dock);
            clear_error();
            Ok(d)
        }
        Err(e) => {
            let msg = e.to_string();
            drop(dock);
            record_error(msg);
            Err(e)
        }
    }
}

pub(crate) fn record_error(msg: impl Into<String>) {
    let msg = msg.into();
    let changed = {
        let mut last = LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner());
        let next = Some(msg);
        let changed = *last != next;
        *last = next;
        changed
    };
    if changed {
        crate::host::drivers::schedule_refresh();
    }
}

pub(crate) fn clear_error() {
    {
        let mut last = LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner());
        *last = None;
    }
    crate::host::drivers::schedule_refresh();
}

pub(crate) fn last_error() -> Option<String> {
    LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub(crate) fn active_devices() -> u32 {
    let dock = DOCK.lock().unwrap_or_else(|e| e.into_inner()).clone();
    dock.map_or(0, |d| d.active_count() as u32)
}
