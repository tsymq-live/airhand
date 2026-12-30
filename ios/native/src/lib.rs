use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Once};
use std::time::Duration;

use airhand_mobile::ctl::{Ctl, LinkSettings, Pop};
use airhand_mobile::{files, terminal};
use airhand_mobile::host::{Host, HostConfig};
use airhand_proto::session::Codec;

pub use airhand_mobile::{hex, unhex};

const MAX_FILE_READ: usize = 4 * 1024 * 1024;
const MAX_OFFER_FDS: usize = 65_536;

static NEXT: AtomicI64 = AtomicI64::new(1);
static CTLS: LazyLock<Mutex<HashMap<i64, Arc<Ctl>>>> = LazyLock::new(Mutex::default);
static HOSTS: LazyLock<Mutex<HashMap<i64, Arc<Host>>>> = LazyLock::new(Mutex::default);

fn ctl(h: i64) -> Option<Arc<Ctl>> {
    CTLS.lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&h)
        .cloned()
}

fn host(h: i64) -> Option<Arc<Host>> {
    HOSTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&h)
        .cloned()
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
    if ptr.is_null() || len == 0 || len > isize::MAX as usize {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

unsafe fn read_fds(fds: *const i32, fd_count: usize) -> Vec<i32> {
    if fds.is_null() || fd_count == 0 || fd_count > MAX_OFFER_FDS {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(fds, fd_count) }.to_vec()
}

/// # Safety
///
/// `s` must be null or a pointer previously returned by this library and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_string_free(s: *mut c_char) {
    guard((), || {
        if !s.is_null() {
            drop(unsafe { CString::from_raw(s) });
        }
    });
}

/// # Safety
///
/// `p` must be null or a buffer of length `len` previously returned by `ah_ctl_poll_session` and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_bytes_free(p: *mut u8, len: usize) {
    guard((), || {
        if !p.is_null() {
            drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, len)) });
        }
    });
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
        let f = *LOGGER.lock().unwrap_or_else(|e| e.into_inner());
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

/// # Safety
///
/// `filter` must be null or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_init(filter: *const c_char, log: Option<LogFn>) {
    guard((), || {
        let filter = unsafe { read_str(filter) }.unwrap_or_else(|| "info".into());
        *LOGGER.lock().unwrap_or_else(|e| e.into_inner()) = log;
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
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_protocol_version() -> i32 {
    guard(0, || airhand_proto::SIGNAL_VERSION as i32)
}

/// # Safety
///
/// `json` must be null or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_account_call(json: *const c_char) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let req = unsafe { read_str(json) }.unwrap_or_default();
        let resp = guard(
            r#"{"err":{"code":"panic","message":"native panic"}}"#.into(),
            || airhand_mobile::account::call(&req),
        );
        out_str(Some(resp))
    })
}

/// # Safety
///
/// `cfg` must be null or a valid NUL-terminated C string, and `err` must be null or point to writable storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_ctl_start(cfg: *const c_char, err: *mut *mut c_char) -> i64 {
    guard(0, || {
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
        match Ctl::start(&cfg) {
            Ok(c) => {
                let h = NEXT.fetch_add(1, Ordering::Relaxed);
                CTLS.lock().unwrap_or_else(|e| e.into_inner()).insert(h, c);
                h
            }
            Err(e) => {
                unsafe { set_err(err, format!("{e:#}")) };
                0
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_ctl_stop(h: i64) {
    guard((), || {
        let c = CTLS.lock().unwrap_or_else(|e| e.into_inner()).remove(&h);
        drop(c);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_ctl_poll_event(h: i64, timeout_ms: i32) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let Some(c) = ctl(h) else {
            return std::ptr::null_mut();
        };
        out_str(c.poll_event(timeout(timeout_ms)))
    })
}

/// # Safety
///
/// `json` must be null or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_ctl_call(h: i64, json: *const c_char) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let json = unsafe { read_str(json) }.unwrap_or_default();
        let r = match ctl(h) {
            Some(c) => guard(
                r#"{"err":{"kind":"failed","detail":"panic"}}"#.to_string(),
                || c.call(&json),
            ),
            None => r#"{"err":{"kind":"notConnected"}}"#.to_string(),
        };
        out_str(Some(r))
    })
}

/// # Safety
///
/// `out` and `len` must be null or point to valid writable storage for the call duration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_ctl_poll_session(
    h: i64,
    sid: u32,
    timeout_ms: i32,
    out: *mut *mut u8,
    len: *mut usize,
) -> i32 {
    guard(-1, || {
        if out.is_null() || len.is_null() {
            return -1;
        }
        unsafe {
            *out = std::ptr::null_mut();
            *len = 0;
        }
        let Some(c) = ctl(h) else {
            return -1;
        };
        match c.poll_session(sid, timeout(timeout_ms)) {
            Pop::Item(b) => {
                let b = b.into_boxed_slice();
                unsafe {
                    *len = b.len();
                    *out = Box::into_raw(b).cast::<u8>();
                }
                1
            }
            Pop::Timeout => 0,
            Pop::Closed => -1,
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_ctl_ack_stream(h: i64, sid: u32, stream: u8, seq: u32) {
    guard((), || {
        if let Some(c) = ctl(h) {
            c.ack_stream(sid, stream, seq);
        }
    });
}

/// # Safety
///
/// `data` must be null or point to at least `len` readable bytes for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_ctl_mic(h: i64, sid: u32, data: *const u8, len: usize) {
    guard((), || {
        let data = unsafe { bytes(data, len) };
        if let Some(c) = ctl(h) {
            c.mic(sid, data);
        }
    });
}

/// # Safety
///
/// `meta_json` must be null or a valid NUL-terminated C string, and `fds` must be null or point to `fd_count` valid file descriptors whose ownership transfers to this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_ctl_offer_files(
    h: i64,
    sid: u32,
    meta_json: *const c_char,
    fds: *const i32,
    fd_count: usize,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let fds_vec = unsafe { read_fds(fds, fd_count) };
        let Some(json) = (unsafe { read_str(meta_json) }) else {
            let _ = files::FdFiles::from_fds(Vec::new(), &fds_vec);
            return out_str(Some(
                r#"{"err":{"kind":"failed","detail":"null metadata"}}"#.to_string(),
            ));
        };
        let metas: Vec<files::FileMeta> = match serde_json::from_str(&json) {
            Ok(m) => m,
            Err(e) => {
                let _ = files::FdFiles::from_fds(Vec::new(), &fds_vec);
                return out_str(Some(
                    serde_json::json!({
                        "err": { "kind": "failed", "detail": format!("bad metadata: {e}") }
                    })
                    .to_string(),
                ));
            }
        };
        let resp = match ctl(h) {
            Some(c) => match c.offer_files(sid, metas, &fds_vec) {
                Ok(()) => serde_json::json!({ "ok": null }).to_string(),
                Err(p) => serde_json::json!({ "err": p }).to_string(),
            },
            None => {
                let _ = files::FdFiles::from_fds(Vec::new(), &fds_vec);
                r#"{"err":{"kind":"notConnected"}}"#.to_string()
            }
        };
        out_str(Some(resp))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_screen_create(cols: i32, rows: i32) -> i64 {
    guard(0, || {
        terminal::create(cols.max(0) as usize, rows.max(0) as usize)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_screen_release(id: i64) {
    guard((), || terminal::release(id));
}

/// # Safety
/// `json` is null or a NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_screen_action(id: i64, json: *const c_char) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let json = unsafe { read_str(json) }.unwrap_or_default();
        out_str(terminal::action(id, &json))
    })
}

/// # Safety
/// `len` is writable. Release the result once with `ah_bytes_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_screen_frame(id: i64, full: bool, len: *mut usize) -> *mut u8 {
    if len.is_null() {
        return std::ptr::null_mut();
    }
    unsafe { *len = 0 };
    let Some(b) = guard(None, || terminal::frame(id, full)) else {
        return std::ptr::null_mut();
    };
    unsafe { *len = b.len() };
    Box::into_raw(b.into_boxed_slice()).cast()
}

/// # Safety
///
/// `path` must be null or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_files_list(
    key: i64,
    path: *const c_char,
    recursive: bool,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let path = unsafe { read_str(path) }.unwrap_or_default();
        out_str(Some(guard(r#"{"error":"io"}"#.to_string(), || {
            files::list(key, &path, recursive)
        })))
    })
}

/// # Safety
///
/// `path` must be null or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_files_open(
    key: i64,
    path: *const c_char,
    size: i64,
    mtime: i64,
) -> i64 {
    guard(0, || {
        let path = unsafe { read_str(path) }.unwrap_or_default();
        files::open(key, &path, size, mtime)
    })
}

/// # Safety
///
/// `buf` must be null or point to at least `len` writable bytes for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_files_read(file: i64, offset: i64, buf: *mut u8, len: usize) -> i64 {
    guard(-1, || {
        if buf.is_null() || offset < 0 {
            return -1;
        }
        let want = len.min(MAX_FILE_READ);
        if want == 0 {
            return 0;
        }
        let slice = unsafe { std::slice::from_raw_parts_mut(buf, want) };
        files::read(file, offset as u64, slice)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_files_close(file: i64) {
    guard((), || files::close(file));
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_files_ready(key: i64) {
    guard((), || files::ready(key));
}

/// # Safety
///
/// `cfg` must be null or a valid NUL-terminated C string, and `err` must be null or point to writable storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_host_start(cfg: *const c_char, err: *mut *mut c_char) -> i64 {
    guard(0, || {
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
        match Host::start(cfg) {
            Ok(host) => {
                let h = NEXT.fetch_add(1, Ordering::Relaxed);
                HOSTS
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(h, host);
                h
            }
            Err(e) => {
                unsafe { set_err(err, format!("{e:#}")) };
                0
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_host_stop(h: i64) {
    guard((), || {
        let host = HOSTS.lock().unwrap_or_else(|e| e.into_inner()).remove(&h);
        drop(host);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_host_poll_event(h: i64, timeout_ms: i32) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let Some(host) = host(h) else {
            return std::ptr::null_mut();
        };
        out_str(host.poll_event(timeout(timeout_ms)))
    })
}

/// # Safety
///
/// `json` must be null or a valid NUL-terminated C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_host_call(h: i64, json: *const c_char) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let json = unsafe { read_str(json) }.unwrap_or_default();
        let Some(host) = host(h) else {
            return out_str(Some("no host".into()));
        };
        out_str(
            guard(Err(anyhow::anyhow!("panic")), || host.call(&json))
                .err()
                .map(|e| format!("{e:#}")),
        )
    })
}

/// # Safety
///
/// `meta_json` must be null or a valid NUL-terminated C string, and `fds` must be null or point to `fd_count` valid file descriptors whose ownership transfers to this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_host_offer_files(
    h: i64,
    meta_json: *const c_char,
    fds: *const i32,
    fd_count: usize,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let fds_vec = unsafe { read_fds(fds, fd_count) };
        let Some(json) = (unsafe { read_str(meta_json) }) else {
            let _ = files::FdFiles::from_fds(Vec::new(), &fds_vec);
            return out_str(Some("null metadata".into()));
        };
        let metas: Vec<files::FileMeta> = match serde_json::from_str(&json) {
            Ok(m) => m,
            Err(e) => {
                let _ = files::FdFiles::from_fds(Vec::new(), &fds_vec);
                return out_str(Some(format!("bad metadata: {e}")));
            }
        };
        let Some(host) = host(h) else {
            let _ = files::FdFiles::from_fds(Vec::new(), &fds_vec);
            return out_str(Some("no host".into()));
        };
        host.offer_files(metas, &fds_vec);
        std::ptr::null_mut()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_host_tick(h: i64) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        let Some(host) = host(h) else {
            return std::ptr::null_mut();
        };
        out_str(
            host.video_hub()
                .tick()
                .and_then(|t| serde_json::to_string(&t).ok()),
        )
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ah_host_wait_window(h: i64, timeout_ms: i32) -> bool {
    guard(true, || {
        let Some(host) = host(h) else {
            return true;
        };
        host.video_hub().wait_window(timeout(timeout_ms))
    })
}

/// # Safety
///
/// `data` must be null or point to at least `len` readable bytes for the duration of the call.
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
    guard((), || {
        let Some(host) = host(h) else { return };
        let data = unsafe { bytes(data, len) };
        let codec = match codec {
            1 => Codec::H265,
            2 => Codec::AV1,
            _ => Codec::H264,
        };
        host.video_hub().push(
            data,
            flags & 1 != 0,
            flags & 2 != 0,
            capture_us.max(0) as u64,
            codec,
            width.clamp(0, u16::MAX as i32) as u16,
            height.clamp(0, u16::MAX as i32) as u16,
        );
    });
}

/// # Safety
///
/// `data` must be null or point to at least `len` readable bytes for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_host_audio(h: i64, data: *const u8, len: usize, capture_us: i64) {
    guard((), || {
        let Some(host) = host(h) else { return };
        let data = unsafe { bytes(data, len) };
        host.audio_hub().push(data, capture_us.max(0) as u64);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_session_and_files_read_reject_invalid_args() {
        unsafe {
            assert_eq!(
                ah_ctl_poll_session(0, 1, 0, std::ptr::null_mut(), std::ptr::null_mut()),
                -1
            );
            let mut out = std::ptr::dangling_mut::<u8>();
            let mut len = 99usize;
            assert_eq!(ah_ctl_poll_session(999_999, 1, 0, &mut out, &mut len), -1);
            assert!(out.is_null());
            assert_eq!(len, 0);

            let mut buf = [0u8; 8];
            assert_eq!(ah_files_read(1, 0, std::ptr::null_mut(), 8), -1);
            assert_eq!(ah_files_read(1, -1, buf.as_mut_ptr(), 8), -1);
            assert_eq!(ah_files_read(1, 0, buf.as_mut_ptr(), 0), 0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn offer_files_closes_fds_on_missing_handle_or_bad_json() {
        use std::io::Write;
        use std::os::fd::IntoRawFd;

        unsafe {
            let (rx1, mut tx1) = std::io::pipe().unwrap();
            let fd1 = rx1.into_raw_fd();
            let bad = CString::new("not json").unwrap();
            let res1 = ah_ctl_offer_files(999_999, 1, bad.as_ptr(), &fd1, 1);
            let err1 = CStr::from_ptr(res1).to_str().unwrap().to_owned();
            ah_string_free(res1);
            assert!(err1.contains("\"err\""));
            assert_eq!(
                tx1.write_all(b"x").unwrap_err().kind(),
                std::io::ErrorKind::BrokenPipe
            );

            let (rx2, mut tx2) = std::io::pipe().unwrap();
            let fd2 = rx2.into_raw_fd();
            let empty_meta = CString::new("[]").unwrap();
            let res2 = ah_host_offer_files(999_999, empty_meta.as_ptr(), &fd2, 1);
            assert!(!res2.is_null());
            let err2 = CStr::from_ptr(res2).to_str().unwrap().to_owned();
            ah_string_free(res2);
            assert_eq!(err2, "no host");
            assert_eq!(
                tx2.write_all(b"x").unwrap_err().kind(),
                std::io::ErrorKind::BrokenPipe
            );
        }
    }
}

use airhand_mobile::riv::Decoder as AhRiv;

#[unsafe(no_mangle)]
pub extern "C" fn ah_riv_new() -> *mut AhRiv {
    Box::into_raw(Box::default())
}

/// # Safety
/// `decoder` is null or the unique live result of ah_riv_new, used on its serial queue.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_riv_free(decoder: *mut AhRiv) {
    if !decoder.is_null() {
        drop(unsafe { Box::from_raw(decoder) });
    }
}

/// # Safety
/// `decoder` is exclusive. `packet` is readable for `len` bytes; `update`
/// holds 12 i32s and `pixels` receives a borrow until the next decode/free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_riv_decode(
    decoder: *mut AhRiv,
    packet: *const u8,
    len: usize,
    key: bool,
    w: i32,
    h: i32,
    mask: u8,
    update: *mut i32,
    pixels: *mut *const u8,
) -> bool {
    guard(false, || {
        let Some(d) = (unsafe { decoder.as_mut() }) else {
            return false;
        };
        if packet.is_null()
            || pixels.is_null()
            || update.is_null()
            || len > airhand_proto::media::MAX_VIDEO_PACKET
        {
            return false;
        }
        let Ok(fields) = d.decode(key, w as usize, h as usize, mask, unsafe {
            bytes(packet, len)
        }) else {
            return false;
        };
        let rgba = d.pixels();
        unsafe {
            std::ptr::copy_nonoverlapping(fields.as_ptr(), update, fields.len());
            pixels.write(if rgba.is_empty() {
                std::ptr::null()
            } else {
                rgba.as_ptr()
            });
        }
        true
    })
}

/// # Safety
/// `y` and `uv` are locked full-range NV12 planes, readable for height
/// and height/2 rows respectively, with the specified byte strides.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ah_host_riv_screen(
    h: i64,
    y: *const u8,
    y_stride: i32,
    uv: *const u8,
    uv_stride: i32,
    width: i32,
    height: i32,
    capture_us: i64,
    key: bool,
    only_core: bool,
) -> bool {
    let Some(host) = host(h) else { return false };
    if !(1..=4096).contains(&width)
        || !(1..=2304).contains(&height)
        || (width | height) & 1 != 0
        || y.is_null()
        || uv.is_null()
        || !(width..=65536).contains(&y_stride)
        || !(width..=65536).contains(&uv_stride)
    {
        return false;
    }
    let src = airhand_mobile::host::Pixels::Nv12 {
        y: unsafe { bytes(y, (y_stride * height) as usize) },
        y_stride: y_stride as u32,
        uv: unsafe { bytes(uv, (uv_stride * height / 2) as usize) },
        uv_stride: uv_stride as u32,
    };
    guard(false, || {
        host.video_hub().screen(
            src,
            width as u16,
            height as u16,
            capture_us.max(0) as u64,
            key,
            only_core,
        )
    })
}
