use std::io::Read;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

use tauri::{AppHandle, LogicalSize, Manager, PhysicalSize, Window};

const DEFAULT: LogicalSize<u32> = LogicalSize::new(960, 620);
static SIZE: LazyLock<Mutex<(LogicalSize<u32>, bool)>> = LazyLock::new(|| {
    let value = path()
        .and_then(|path| std::fs::File::open(path).ok())
        .and_then(|file| serde_json::from_reader(file.take(256)).ok())
        .filter(valid)
        .unwrap_or(DEFAULT);
    Mutex::new((value, false))
});

fn path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("airhand-plus").join("window-size.json"))
}

fn valid(size: &LogicalSize<u32>) -> bool {
    (760..=16384).contains(&size.width) && (520..=16384).contains(&size.height)
}

pub fn initial(app: &AppHandle) -> LogicalSize<f64> {
    let size = SIZE.lock().unwrap().0;
    if let Ok(Some(monitor)) = app.primary_monitor() {
        let work = monitor.work_area().size.to_logical::<u32>(monitor.scale_factor());
        return LogicalSize::new(
            size.width.min(work.width.max(760)) as f64,
            size.height.min(work.height.max(520)) as f64,
        );
    }
    size.cast()
}

pub fn resized(window: &Window, size: PhysicalSize<u32>) {
    if !matches!(window.is_minimized(), Ok(false))
        || !matches!(window.is_maximized(), Ok(false))
        || !matches!(window.is_fullscreen(), Ok(false))
    {
        return;
    }
    if let Ok(scale) = window.scale_factor() {
        let size = size.to_logical(scale);
        if valid(&size) {
            let mut state = SIZE.lock().unwrap();
            if state.0 != size {
                *state = (size, true);
            }
        }
    }
}

pub fn save(_: &AppHandle) {
    let mut state = SIZE.lock().unwrap();
    if state.1 && let Some(path) = path() {
        let result = serde_json::to_string(&state.0)
            .map_err(anyhow::Error::from)
            .and_then(|json| crate::config::write(&path, &json));
        match result {
            Ok(()) => state.1 = false,
            Err(error) => tracing::warn!(%error, "could not save the main window size"),
        }
    }
}
