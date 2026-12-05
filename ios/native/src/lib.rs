use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Once};
use std::time::Duration;

use airhand_mobile::ctl::{Ctl, LinkSettings};
use airhand_mobile::files;
use airhand_mobile::host::{Host, HostConfig};
use airhand_proto::session::Codec;

pub use airhand_mobile::{hex, unhex};

static NEXT: AtomicI64 = AtomicI64::new(1);
static CTLS: LazyLock<Mutex<HashMap<i64, Arc<Ctl>>>> = LazyLock::new(Mutex::default);
static HOSTS: LazyLock<Mutex<HashMap<i64, Arc<Host>>>> = LazyLock::new(Mutex::default);

fn ctl(h: i64) -> Option<Arc<Ctl>> {
    CTLS.lock().unwrap().get(&h).cloned()
}

fn host(h: i64) -> Option<Arc<Host>> {
    HOSTS.lock().unwrap().get(&h).cloned()
}

unsafe fn read_str(s: *const c_char) -> Option<String> {
    if s.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(s) }
        .to_str()
        .ok()
        .map(str::to_owned)
}

fn out_str(s: Option<String>) -> *mut c_char {
    match s {
        Some(s) => CString::new(s.replace('\0', ""))
            .map(CString::into_raw)
            .unwrap_or(std::ptr::null_mut()),
        None => std::ptr::null_mut(),
    }
}

unsafe fn set_err(err: *mut *mut c_char, msg: String) {
    if !err.is_null() {
        unsafe { *err = out_str(Some(msg)) };
    }
}

fn timeout(ms: i32) -> Duration {
    Duration::from_millis(ms.max(0) as u64)
}

fn guard<T>(default: T, f: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(default)
}

unsafe fn bytes<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_string_free(s: *mut c_char) {
    if !s.is_null() {
        drop(unsafe { CString::from_raw(s) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_bytes_free(p: *mut u8, len: usize) {
    if !p.is_null() {
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, len)) });
    }
}

pub type LogFn = extern "C" fn(level: i32, msg: *const c_char);

static LOGGER: Mutex<Option<LogFn>> = Mutex::new(None);

struct Line {
    level: i32,
    buf: Vec<u8>,
}

impl std::io::Write for Line {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        while self.buf.last().is_some_and(|c| *c == b'\n') {
            self.buf.pop();
        }
        self.buf.retain(|c| *c != 0);
        let f = *LOGGER.lock().unwrap();
        match (f, CString::new(std::mem::take(&mut self.buf))) {
            (Some(f), Ok(msg)) => f(self.level, msg.as_ptr()),
            (None, Ok(msg)) => eprintln!("{}", msg.to_string_lossy()),
            _ => {}
        }
    }
}

struct MakeLine;

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for MakeLine {
    type Writer = Line;
    fn make_writer(&'a self) -> Line {
        Line {
            level: 3,
            buf: Vec::new(),
        }
    }
    fn make_writer_for(&'a self, meta: &tracing::Metadata<'_>) -> Line {
        let level = match *meta.level() {
            tracing::Level::ERROR => 1,
            tracing::Level::WARN => 2,
            tracing::Level::INFO => 3,
            tracing::Level::DEBUG => 4,
            tracing::Level::TRACE => 5,
        };
        Line {
            level,
            buf: Vec::new(),
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_init(filter: *const c_char, log: Option<LogFn>) {
    let filter = unsafe { read_str(filter) }.unwrap_or_else(|| "info".into());
    *LOGGER.lock().unwrap() = log;
    static ONCE: Once = Once::new();
    ONCE.call_once(move || {
        let filter = tracing_subscriber::EnvFilter::try_new(&filter)
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .with_target(true)
            .without_time()
            .with_writer(MakeLine)
            .try_init();
        std::panic::set_hook(Box::new(|info| tracing::error!("panic: {info}")));
        tracing::info!(
            version = env!("CARGO_PKG_VERSION"),
            protocol = airhand_proto::SIGNAL_VERSION,
            "airhand native library loaded"
        );
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_protocol_version() -> i32 {
    airhand_proto::SIGNAL_VERSION as i32
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_check_fingerprint(fp: *const c_char) -> *mut c_char {
    let fp = unsafe { read_str(fp) }.unwrap_or_default();
    out_str(
        airhand_link::net::parse_fingerprint(&fp)
            .err()
            .map(|e| e.to_string()),
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_account_call(json: *const c_char) -> *mut c_char {
    let req = unsafe { read_str(json) }.unwrap_or_default();
    let resp = guard(
        r#"{"err":{"code":"panic","message":"native panic"}}"#.into(),
        || airhand_mobile::account::call(&req),
    );
    out_str(Some(resp))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_ctl_start(cfg: *const c_char, err: *mut *mut c_char) -> i64 {
    let Some(cfg) = (unsafe { read_str(cfg) }) else {
        unsafe { set_err(err, "null config".into()) };
        return 0;
    };
    let cfg: LinkSettings = match serde_json::from_str(&cfg) {
        Ok(c) => c,
        Err(e) => {
            unsafe { set_err(err, format!("bad config: {e}")) };
            return 0;
        }
    };
    match guard(Err(anyhow::anyhow!("panic")), || Ctl::start(&cfg)) {
        Ok(c) => {
            let h = NEXT.fetch_add(1, Ordering::Relaxed);
            CTLS.lock().unwrap().insert(h, c);
            h
        }
        Err(e) => {
            unsafe { set_err(err, format!("{e:#}")) };
            0
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_ctl_stop(h: i64) {
    let c = CTLS.lock().unwrap().remove(&h);
    guard((), move || drop(c));
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_ctl_poll_event(h: i64, timeout_ms: i32) -> *mut c_char {
    let Some(c) = ctl(h) else {
        return std::ptr::null_mut();
    };
    out_str(guard(None, || c.poll_event(timeout(timeout_ms))))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_ctl_call(h: i64, json: *const c_char) -> *mut c_char {
    let json = unsafe { read_str(json) }.unwrap_or_default();
    let r = match ctl(h) {
        Some(c) => guard(
            r#"{"err":{"kind":"failed","detail":"panic"}}"#.to_string(),
            || c.call(&json),
        ),
        None => r#"{"err":{"kind":"notConnected"}}"#.to_string(),
    };
    out_str(Some(r))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_ctl_poll_session(
    h: i64,
    sid: u32,
    timeout_ms: i32,
    out: *mut *mut u8,
    len: *mut usize,
) -> i32 {
    let Some(c) = ctl(h) else {
        return -1;
    };
    if !c.has_session(sid) {
        return -1;
    }
    match guard(None, || c.poll_session(sid, timeout(timeout_ms))) {
        Some(b) => {
            let b = b.into_boxed_slice();
            unsafe {
                *len = b.len();
                *out = Box::into_raw(b).cast::<u8>();
            }
            1
        }
        None => 0,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_ctl_ack(h: i64, sid: u32, seq: u32) {
    if let Some(c) = ctl(h) {
        guard((), || c.ack(sid, seq));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_ctl_mic(h: i64, sid: u32, data: *const u8, len: usize) {
    let data = unsafe { bytes(data, len) };
    if let Some(c) = ctl(h) {
        guard((), || c.mic(sid, data));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_files_list(
    key: i64,
    path: *const c_char,
    recursive: bool,
) -> *mut c_char {
    let path = unsafe { read_str(path) }.unwrap_or_default();
    out_str(Some(guard(r#"{"error":"io"}"#.to_string(), || {
        files::list(key, &path, recursive)
    })))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_files_open(
    key: i64,
    path: *const c_char,
    size: i64,
    mtime: i64,
) -> i64 {
    let path = unsafe { read_str(path) }.unwrap_or_default();
    guard(0, || files::open(key, &path, size, mtime))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_files_read(file: i64, offset: i64, buf: *mut u8, len: usize) -> i64 {
    if buf.is_null() {
        return -1;
    }
    let buf = unsafe { std::slice::from_raw_parts_mut(buf, len) };
    guard(-1, || files::read(file, offset.max(0) as u64, buf))
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_files_close(file: i64) {
    guard((), || files::close(file));
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_files_ready(key: i64) {
    guard((), || files::ready(key));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_host_start(cfg: *const c_char, err: *mut *mut c_char) -> i64 {
    let Some(cfg) = (unsafe { read_str(cfg) }) else {
        unsafe { set_err(err, "null config".into()) };
        return 0;
    };
    let cfg: HostConfig = match serde_json::from_str(&cfg) {
        Ok(c) => c,
        Err(e) => {
            unsafe { set_err(err, format!("bad config: {e}")) };
            return 0;
        }
    };
    match guard(Err(anyhow::anyhow!("panic")), || Host::start(cfg)) {
        Ok(host) => {
            let h = NEXT.fetch_add(1, Ordering::Relaxed);
            HOSTS.lock().unwrap().insert(h, host);
            h
        }
        Err(e) => {
            unsafe { set_err(err, format!("{e:#}")) };
            0
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_host_stop(h: i64) {
    let host = HOSTS.lock().unwrap().remove(&h);
    guard((), move || drop(host));
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_host_poll_event(h: i64, timeout_ms: i32) -> *mut c_char {
    let Some(host) = host(h) else {
        return std::ptr::null_mut();
    };
    out_str(guard(None, || host.poll_event(timeout(timeout_ms))))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_host_call(h: i64, json: *const c_char) -> *mut c_char {
    let json = unsafe { read_str(json) }.unwrap_or_default();
    let Some(host) = host(h) else {
        return out_str(Some("no host".into()));
    };
    out_str(
        guard(Err(anyhow::anyhow!("panic")), || host.call(&json))
            .err()
            .map(|e| format!("{e:#}")),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_host_tick(h: i64) -> *mut c_char {
    let Some(host) = host(h) else {
        return std::ptr::null_mut();
    };
    out_str(guard(None, || {
        host.video_hub()
            .tick()
            .and_then(|t| serde_json::to_string(&t).ok())
    }))
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_host_wait_window(h: i64, timeout_ms: i32) -> bool {
    let Some(host) = host(h) else {
        return true;
    };
    guard(true, || host.video_hub().wait_window(timeout(timeout_ms)))
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn ah_host_video(
    h: i64,
    data: *const u8,
    len: usize,
    flags: i32,
    capture_us: i64,
    codec: i32,
    width: i32,
    height: i32,
) {
    let Some(host) = host(h) else { return };
    let data = unsafe { bytes(data, len) };
    let codec = match codec {
        1 => Codec::H265,
        2 => Codec::AV1,
        _ => Codec::H264,
    };
    guard((), || {
        host.video_hub().push(
            data,
            flags & 1 != 0,
            flags & 2 != 0,
            capture_us.max(0) as u64,
            codec,
            width.clamp(0, u16::MAX as i32) as u16,
            height.clamp(0, u16::MAX as i32) as u16,
        )
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_host_audio(h: i64, data: *const u8, len: usize, capture_us: i64) {
    let Some(host) = host(h) else { return };
    let data = unsafe { bytes(data, len) };
    guard((), || host.audio_hub().push(data, capture_us.max(0) as u64));
}
