pub use airhand_mobile::{account, ctl, files, hex, host, queue, rt, terminal, unhex};

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use airhand_proto::media::{self, AudioHeader, Kind};
use airhand_proto::session::Codec;
use jni::JNIEnv;
use jni::objects::{JByteArray, JByteBuffer, JClass, JIntArray, JString};
use jni::sys::{JNI_FALSE, JNI_TRUE, jboolean, jbyteArray, jint, jlong, jstring};

use ctl::Ctl;
use host::Host;

const MAX_FILE_READ: usize = 4 * 1024 * 1024;
const MAX_OFFER_FDS: usize = 65_536;

static NEXT: AtomicI64 = AtomicI64::new(1);
static CTLS: LazyLock<Mutex<HashMap<i64, Arc<Ctl>>>> = LazyLock::new(Mutex::default);
static HOSTS: LazyLock<Mutex<HashMap<i64, Arc<Host>>>> = LazyLock::new(Mutex::default);

fn ctl(h: jlong) -> Option<Arc<Ctl>> {
    CTLS.lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&h)
        .cloned()
}

fn host(h: jlong) -> Option<Arc<Host>> {
    HOSTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&h)
        .cloned()
}

fn get_string(env: &mut JNIEnv, s: &JString) -> Option<String> {
    if s.is_null() {
        return None;
    }
    env.get_string(s).ok().map(Into::into)
}

fn new_string(env: &mut JNIEnv, s: Option<String>) -> jstring {
    match s {
        Some(s) => env
            .new_string(s)
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut()),
        None => std::ptr::null_mut(),
    }
}

fn throw(env: &mut JNIEnv, msg: impl AsRef<str>) {
    let _ = env.throw_new("java/lang/IllegalArgumentException", msg.as_ref());
}

fn timeout(ms: jint) -> Duration {
    Duration::from_millis(ms.max(0) as u64)
}

fn guard<T>(default: T, f: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(default)
}

fn read_fds(env: &JNIEnv, fds: &JIntArray) -> Vec<i32> {
    if fds.is_null() {
        return Vec::new();
    }
    let Ok(len) = env.get_array_length(fds) else {
        return Vec::new();
    };
    let Ok(len) = usize::try_from(len) else {
        return Vec::new();
    };
    if len == 0 || len > MAX_OFFER_FDS {
        return Vec::new();
    }
    let mut out = vec![0i32; len];
    if env.get_int_array_region(fds, 0, &mut out).is_err() {
        return Vec::new();
    }
    out
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_init(
    mut env: JNIEnv,
    _: JClass,
    filter: JString,
) {
    guard((), || {
        let filter = get_string(&mut env, &filter).unwrap_or_else(|| "info".into());
        rt::init_logging(&filter);
        tracing::info!(
            version = env!("CARGO_PKG_VERSION"),
            protocol = airhand_proto::SIGNAL_VERSION,
            "airhand native library loaded"
        );
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_protocolVersion(
    _: JNIEnv,
    _: JClass,
) -> jint {
    guard(0, || airhand_proto::SIGNAL_VERSION as jint)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_accountCall(
    mut env: JNIEnv,
    _: JClass,
    req: JString,
) -> jstring {
    guard(std::ptr::null_mut(), || {
        let json = get_string(&mut env, &req).unwrap_or_default();
        let resp = guard(
            r#"{"err":{"code":"panic","message":"native panic"}}"#.into(),
            || account::call(&json),
        );
        new_string(&mut env, Some(resp))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_ctlStart(
    mut env: JNIEnv,
    _: JClass,
    cfg: JString,
) -> jlong {
    guard(0, || {
        let Some(cfg) = get_string(&mut env, &cfg) else {
            throw(&mut env, "null config");
            return 0;
        };
        let cfg: ctl::LinkSettings = match serde_json::from_str(&cfg) {
            Ok(c) => c,
            Err(e) => {
                throw(&mut env, format!("bad config: {e}"));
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
                throw(&mut env, format!("{e:#}"));
                0
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_ctlStop(
    _: JNIEnv,
    _: JClass,
    h: jlong,
) {
    guard((), || {
        let c = CTLS.lock().unwrap_or_else(|e| e.into_inner()).remove(&h);
        drop(c);
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_ctlPollEvent(
    mut env: JNIEnv,
    _: JClass,
    h: jlong,
    timeout_ms: jint,
) -> jstring {
    guard(std::ptr::null_mut(), || {
        let Some(c) = ctl(h) else {
            return std::ptr::null_mut();
        };
        let e = c.poll_event(timeout(timeout_ms));
        new_string(&mut env, e)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_ctlCall(
    mut env: JNIEnv,
    _: JClass,
    h: jlong,
    json: JString,
) -> jstring {
    guard(std::ptr::null_mut(), || {
        let json = get_string(&mut env, &json).unwrap_or_default();
        let r = match ctl(h) {
            Some(c) => guard(
                r#"{"err":{"kind":"failed","detail":"panic"}}"#.to_string(),
                || c.call(&json),
            ),
            None => r#"{"err":{"kind":"notConnected"}}"#.to_string(),
        };
        new_string(&mut env, Some(r))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_ctlPollSession(
    env: JNIEnv,
    _: JClass,
    h: jlong,
    sid: jint,
    timeout_ms: jint,
    video: JByteArray,
    video_size: JIntArray,
) -> jbyteArray {
    guard(std::ptr::null_mut(), || {
        let Some(c) = ctl(h) else {
            return std::ptr::null_mut();
        };
        match c.poll_session(sid as u32, timeout(timeout_ms)) {
            ctl::Pop::Item(b) => {
                if Kind::of(&b) == Some(Kind::Video)
                    && !video.is_null()
                    && !video_size.is_null()
                    && let (Ok(cap), Ok(size_len), Ok(len_i32)) = (
                        env.get_array_length(&video),
                        env.get_array_length(&video_size),
                        jint::try_from(b.len()),
                    )
                    && cap >= 0
                    && size_len > 0
                    && b.len() <= cap as usize
                {
                    // SAFETY: u8 and i8 have identical size and alignment.
                    let signed =
                        unsafe { std::slice::from_raw_parts(b.as_ptr().cast::<i8>(), b.len()) };
                    if env.set_byte_array_region(&video, 0, signed).is_ok()
                        && env.set_int_array_region(&video_size, 0, &[len_i32]).is_ok()
                    {
                        return video.into_raw();
                    }
                }
                env.byte_array_from_slice(&b)
                    .map(|a| a.into_raw())
                    .unwrap_or(std::ptr::null_mut())
            }
            ctl::Pop::Timeout => env
                .new_byte_array(0)
                .map(|a| a.into_raw())
                .unwrap_or(std::ptr::null_mut()),
            ctl::Pop::Closed => std::ptr::null_mut(),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_ctlAckStream(
    _: JNIEnv,
    _: JClass,
    h: jlong,
    sid: jint,
    stream: jint,
    seq: jint,
) {
    guard((), || {
        let Ok(stream) = u8::try_from(stream) else {
            return;
        };
        if let Some(c) = ctl(h) {
            c.ack_stream(sid as u32, stream, seq as u32);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_ctlOfferFiles(
    mut env: JNIEnv,
    _: JClass,
    h: jlong,
    sid: jint,
    meta_json: JString,
    fds: JIntArray,
) -> jstring {
    guard(std::ptr::null_mut(), || {
        let fds_vec = read_fds(&env, &fds);
        let Some(json) = get_string(&mut env, &meta_json) else {
            let _ = files::FdFiles::from_fds(Vec::new(), &fds_vec);
            return new_string(
                &mut env,
                Some(r#"{"err":{"kind":"failed","detail":"null metadata"}}"#.to_string()),
            );
        };
        let metas: Vec<files::FileMeta> = match serde_json::from_str(&json) {
            Ok(m) => m,
            Err(e) => {
                let _ = files::FdFiles::from_fds(Vec::new(), &fds_vec);
                return new_string(
                    &mut env,
                    Some(
                        serde_json::json!({
                            "err": { "kind": "failed", "detail": format!("bad metadata: {e}") }
                        })
                        .to_string(),
                    ),
                );
            }
        };
        let resp = match ctl(h) {
            Some(c) => match c.offer_files(sid as u32, metas, &fds_vec) {
                Ok(()) => serde_json::json!({ "ok": null }).to_string(),
                Err(p) => serde_json::json!({ "err": p }).to_string(),
            },
            None => {
                let _ = files::FdFiles::from_fds(Vec::new(), &fds_vec);
                r#"{"err":{"kind":"notConnected"}}"#.to_string()
            }
        };
        new_string(&mut env, Some(resp))
    })
}

/// MediaCodec 的输出缓冲区只在本次调用期间有效。Ctl::mic 会复制完整的声音包。
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_ctlMic(
    env: JNIEnv,
    _: JClass,
    h: jlong,
    sid: jint,
    buf: JByteBuffer,
    offset: jint,
    len: jint,
    seq: jint,
    start: jboolean,
    capture_us: jlong,
) {
    let Some(c) = ctl(h) else { return };
    let Some(opus) = direct_slice(&env, &buf, offset, len) else {
        return;
    };
    if opus.is_empty() || opus.len() > media::MAX_OPUS_PACKET {
        return;
    }
    guard((), || {
        let header = AudioHeader {
            seq: seq as u32,
            start: start == JNI_TRUE,
            capture_us: capture_us.max(0) as u64,
        };
        let mut packet = [0; media::MAX_AUDIO_PACKET];
        let n = media::HEADER_LEN + opus.len();
        packet[..media::HEADER_LEN].copy_from_slice(&header.encode());
        packet[media::HEADER_LEN..n].copy_from_slice(opus);
        c.mic(sid as u32, &packet[..n]);
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_screenCreate(
    _: JNIEnv,
    _: JClass,
    cols: jint,
    rows: jint,
) -> jlong {
    guard(0, || terminal::create(cols.max(0) as usize, rows.max(0) as usize))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_screenRelease(
    _: JNIEnv,
    _: JClass,
    id: jlong,
) {
    guard((), || terminal::release(id));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_screenAction(
    mut env: JNIEnv,
    _: JClass,
    id: jlong,
    json: JString,
) -> jstring {
    guard(std::ptr::null_mut(), || {
        let json = get_string(&mut env, &json).unwrap_or_default();
        new_string(&mut env, terminal::action(id, &json))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_screenFrame(
    env: JNIEnv,
    _: JClass,
    id: jlong,
    full: jboolean,
) -> jbyteArray {
    guard(None, || terminal::frame(id, full == JNI_TRUE))
        .and_then(|b| env.byte_array_from_slice(&b).ok())
        .map(|a| a.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_filesList(
    mut env: JNIEnv,
    _: JClass,
    key: jlong,
    path: JString,
    recursive: jboolean,
) -> jstring {
    guard(std::ptr::null_mut(), || {
        let path = get_string(&mut env, &path).unwrap_or_default();
        let r = guard(r#"{"error":"io"}"#.to_string(), || {
            files::list(key, &path, recursive == JNI_TRUE)
        });
        new_string(&mut env, Some(r))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_filesOpen(
    mut env: JNIEnv,
    _: JClass,
    key: jlong,
    path: JString,
    size: jlong,
    mtime: jlong,
) -> jlong {
    guard(0, || {
        let path = get_string(&mut env, &path).unwrap_or_default();
        files::open(key, &path, size, mtime)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_filesRead(
    env: JNIEnv,
    _: JClass,
    file: jlong,
    offset: jlong,
    buf: JByteArray,
    len: jint,
) -> jint {
    guard(-1, || {
        if buf.is_null() || offset < 0 || len < 0 {
            return -1;
        }
        let Ok(arr_len) = env.get_array_length(&buf) else {
            return -1;
        };
        if arr_len < 0 {
            return -1;
        }
        let want = (len as usize).min(arr_len as usize).min(MAX_FILE_READ);
        if want == 0 {
            return 0;
        }
        let mut tmp = vec![0u8; want];
        let n = files::read(file, offset as u64, &mut tmp);
        if n > 0 {
            let Ok(n_usize) = usize::try_from(n) else {
                return -1;
            };
            if n_usize > want {
                return -1;
            }
            // SAFETY: u8 and i8 have identical size and alignment, and n_usize <= tmp.len().
            let signed = unsafe { std::slice::from_raw_parts(tmp.as_ptr().cast::<i8>(), n_usize) };
            if env.set_byte_array_region(&buf, 0, signed).is_err() {
                return -1;
            }
        }
        n.clamp(i32::MIN as i64, i32::MAX as i64) as jint
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_filesClose(
    _: JNIEnv,
    _: JClass,
    file: jlong,
) {
    guard((), || files::close(file));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_filesReady(
    _: JNIEnv,
    _: JClass,
    key: jlong,
) {
    guard((), || files::ready(key));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_hostStart(
    mut env: JNIEnv,
    _: JClass,
    cfg: JString,
) -> jlong {
    guard(0, || {
        let Some(cfg) = get_string(&mut env, &cfg) else {
            throw(&mut env, "null config");
            return 0;
        };
        let cfg: host::HostConfig = match serde_json::from_str(&cfg) {
            Ok(c) => c,
            Err(e) => {
                throw(&mut env, format!("bad config: {e}"));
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
                throw(&mut env, format!("{e:#}"));
                0
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_hostStop(
    _: JNIEnv,
    _: JClass,
    h: jlong,
) {
    guard((), || {
        let host = HOSTS.lock().unwrap_or_else(|e| e.into_inner()).remove(&h);
        drop(host);
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_hostPollEvent(
    mut env: JNIEnv,
    _: JClass,
    h: jlong,
    timeout_ms: jint,
) -> jstring {
    guard(std::ptr::null_mut(), || {
        let Some(host) = host(h) else {
            return std::ptr::null_mut();
        };
        let e = host.poll_event(timeout(timeout_ms));
        new_string(&mut env, e)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_hostCall(
    mut env: JNIEnv,
    _: JClass,
    h: jlong,
    json: JString,
) {
    guard((), || {
        let json = get_string(&mut env, &json).unwrap_or_default();
        if let Some(host) = host(h)
            && let Err(e) = host.call(&json)
        {
            throw(&mut env, format!("{e:#}"));
        }
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_hostOfferFiles(
    mut env: JNIEnv,
    _: JClass,
    h: jlong,
    meta_json: JString,
    fds: JIntArray,
) {
    guard((), || {
        let fds_vec = read_fds(&env, &fds);
        let Some(json) = get_string(&mut env, &meta_json) else {
            let _ = files::FdFiles::from_fds(Vec::new(), &fds_vec);
            throw(&mut env, "null metadata");
            return;
        };
        let metas: Vec<files::FileMeta> = match serde_json::from_str(&json) {
            Ok(m) => m,
            Err(e) => {
                let _ = files::FdFiles::from_fds(Vec::new(), &fds_vec);
                throw(&mut env, format!("bad metadata: {e}"));
                return;
            }
        };
        match host(h) {
            Some(host) => host.offer_files(metas, &fds_vec),
            None => {
                let _ = files::FdFiles::from_fds(Vec::new(), &fds_vec);
            }
        }
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_hostTick(
    mut env: JNIEnv,
    _: JClass,
    h: jlong,
) -> jstring {
    guard(std::ptr::null_mut(), || {
        let Some(host) = host(h) else {
            return std::ptr::null_mut();
        };
        let t = host.video_hub().tick();
        new_string(&mut env, t.and_then(|t| serde_json::to_string(&t).ok()))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_hostWaitWindow(
    _: JNIEnv,
    _: JClass,
    h: jlong,
    timeout_ms: jint,
) -> jboolean {
    guard(JNI_TRUE, || {
        let Some(host) = host(h) else {
            return JNI_TRUE;
        };
        if host.video_hub().wait_window(timeout(timeout_ms)) {
            JNI_TRUE
        } else {
            JNI_FALSE
        }
    })
}

fn direct_slice<'a>(
    env: &'a JNIEnv,
    buf: &'a JByteBuffer,
    offset: jint,
    len: jint,
) -> Option<&'a [u8]> {
    if buf.is_null() {
        return None;
    }
    let ptr = env.get_direct_buffer_address(buf).ok()?;
    if ptr.is_null() {
        return None;
    }
    let cap = env.get_direct_buffer_capacity(buf).ok()?;
    let (offset, len) = (usize::try_from(offset).ok()?, usize::try_from(len).ok()?);
    if offset.checked_add(len)? > cap {
        return None;
    }
    if len == 0 {
        return Some(&[]);
    }
    // SAFETY: 直接缓冲区在这次 JNI 调用期间有效，非空指针和范围已经检查过
    Some(unsafe { std::slice::from_raw_parts(ptr.add(offset), len) })
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_app_airhand_android_core_Native_hostVideo(
    env: JNIEnv,
    _: JClass,
    h: jlong,
    buf: JByteBuffer,
    offset: jint,
    len: jint,
    flags: jint,
    capture_us: jlong,
    codec: jint,
    width: jint,
    height: jint,
) {
    guard((), || {
        let Some(host) = host(h) else { return };
        let Some(data) = direct_slice(&env, &buf, offset, len) else {
            tracing::warn!("hostVideo: bad buffer");
            return;
        };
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

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_hostAudio(
    env: JNIEnv,
    _: JClass,
    h: jlong,
    buf: JByteBuffer,
    offset: jint,
    len: jint,
    capture_us: jlong,
) {
    guard((), || {
        let Some(host) = host(h) else { return };
        let Some(data) = direct_slice(&env, &buf, offset, len) else {
            return;
        };
        host.audio_hub().push(data, capture_us.max(0) as u64);
    });
}

#[derive(Default)]
struct Riv {
    input: Vec<u8>,
    decoder: airhand_mobile::riv::Decoder,
}

thread_local! {
    static RIV: std::cell::RefCell<Riv> = Default::default();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_rivReset(_: JNIEnv, _: JClass) {
    RIV.with(|r| *r.borrow_mut() = Riv::default());
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_rivDecode(
    env: JNIEnv,
    _: JClass,
    data: JByteArray,
    offset: jint,
    len: jint,
    key: jboolean,
    w: jint,
    h: jint,
    mask: jint,
    update: JIntArray,
) -> jboolean {
    guard(JNI_FALSE, || {
        RIV.with(|r| {
            if offset < 0
                || len <= 0
                || len as usize > media::MAX_VIDEO_PACKET
                || offset.saturating_add(len) > env.get_array_length(&data).unwrap_or_default()
                || env.get_array_length(&update).unwrap_or_default() != 12
            {
                return JNI_FALSE;
            }
            let Riv { input, decoder } = &mut *r.borrow_mut();
            input.resize(len as usize, 0);
            // JNI jbyte has identical size and alignment to u8.
            let dst =
                unsafe { std::slice::from_raw_parts_mut(input.as_mut_ptr().cast(), input.len()) };
            if env.get_byte_array_region(data, offset, dst).is_err() {
                return JNI_FALSE;
            }
            let Ok(fields) =
                decoder.decode(key != JNI_FALSE, w as usize, h as usize, mask as u8, input)
            else {
                return JNI_FALSE;
            };
            if env.set_int_array_region(update, 0, &fields).is_ok() {
                JNI_TRUE
            } else {
                JNI_FALSE
            }
        })
    })
}

/// Only borrowed for a synchronous glTexSubImage2D on the same thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_rivPixels(
    mut env: JNIEnv,
    _: JClass,
) -> jni::sys::jobject {
    RIV.with(|r| {
        let state = r.borrow();
        let pixels = state.decoder.pixels();
        if pixels.is_empty() {
            return std::ptr::null_mut();
        }
        unsafe { env.new_direct_byte_buffer(pixels.as_ptr().cast_mut(), pixels.len()) }
            .map(|v| v.into_raw())
            .unwrap_or_default()
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_airhand_android_core_Native_hostRivScreen(
    env: JNIEnv,
    _: JClass,
    h: jlong,
    buf: JByteBuffer,
    width: jint,
    height: jint,
    capture_us: jlong,
    key: jboolean,
    only_core: jboolean,
) -> jboolean {
    let Some(host) = host(h) else {
        return JNI_FALSE;
    };
    if !(1..=4096).contains(&width) || !(1..=2304).contains(&height) {
        return JNI_FALSE;
    }
    let Some(pixels) = direct_slice(&env, &buf, 0, width * height * 4) else {
        return JNI_FALSE;
    };
    guard(JNI_FALSE, || {
        host.video_hub().screen(
            host::Pixels::Gl(pixels),
            width as u16,
            height as u16,
            capture_us.max(0) as u64,
            key != JNI_FALSE,
            only_core != JNI_FALSE,
        ) as jboolean
    })
}
