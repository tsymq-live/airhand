use std::sync::Mutex;

use airhand_dock::Dock;
use tracing::info;

static DOCK: Mutex<Option<Dock>> = Mutex::new(None);

pub(crate) fn get() -> airhand_dock::Result<Dock> {
    let mut dock = DOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(d) = &*dock {
        return Ok(d.clone());
    }
    let d = Dock::new()?;
    info!(backend = %d.backend(), "opened the virtual device dock");
    *dock = Some(d.clone());
    Ok(d)
}
