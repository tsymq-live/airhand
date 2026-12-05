//! macOS 的 WKWebView 不需要数据目录，隐私模式下不保存网页数据；不过 WebKit 和 Metal 会以 bundle ID

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tracing::{debug, warn};

const PREFIX: &str = "airhand-plus-webview-";
#[cfg(target_os = "linux")]
const PROCESS_PREFIX: &str = "airhand-plus-run-";

/// 控制台 WebView 的数据目录（Windows / Linux；macOS 的 WKWebView 不需要）。
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn new_dir() -> PathBuf {
    std::env::temp_dir().join(format!("{PREFIX}{:016x}", rand::random::<u64>()))
}

#[cfg(target_os = "linux")]
pub fn process_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        runtime_dir().join(format!("{PROCESS_PREFIX}{:016x}", rand::random::<u64>()))
    })
    .clone()
}

#[cfg(target_os = "linux")]
pub fn isolate_caches() {
    let dir = process_dir();
    let _ = std::fs::create_dir_all(&dir);
    let vars = [
        (
            "GST_REGISTRY",
            dir.join("gst-registry.bin").into_os_string(),
        ),
        ("MESA_SHADER_CACHE_DISABLE", "true".into()),
        ("__GL_SHADER_DISK_CACHE", "0".into()),
    ];
    for (k, v) in vars {
        if std::env::var_os(k).is_none() {
            // SAFETY: 在 run() 的最开始调用，此时只有主线程
            unsafe { std::env::set_var(k, v) };
        }
    }
}

#[cfg(target_os = "linux")]
fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

pub fn sweep_stale() {
    #[allow(unused_mut)]
    let mut places = vec![(std::env::temp_dir(), PREFIX)];
    #[cfg(target_os = "linux")]
    places.push((runtime_dir(), PROCESS_PREFIX));
    for (dir, prefix) in places {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in rd.flatten() {
            if entry.file_name().to_string_lossy().starts_with(prefix) {
                let path = entry.path();
                match std::fs::remove_dir_all(&path) {
                    Ok(()) => debug!("removed leftover directory {}", path.display()),
                    Err(e) => debug!("can't remove leftover directory {}: {e}", path.display()),
                }
            }
        }
    }
}

pub fn remove_with_retry(path: &PathBuf, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        match std::fs::remove_dir_all(path) {
            Ok(()) => return true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
            Err(e) => {
                if Instant::now() >= deadline {
                    warn!("can't remove temporary directory {}: {e}", path.display());
                    return false;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
        }
    }
}

pub fn remove_in_background(path: PathBuf) {
    std::thread::spawn(move || {
        remove_with_retry(&path, Duration::from_secs(30));
    });
}
