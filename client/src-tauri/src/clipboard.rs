//! 剪贴板双向同步（被控端与控制端共用）：文本、图片，以及复制的文件（只发清单，粘贴时才传，见 `airhand_link::files`）。

mod image;

// Windows 隐私屏保接收的也是不可信的 RGBA8 PNG，复用尺寸、分配和格式检查。
#[cfg(windows)]
pub(crate) use image::decode as decode_png;

use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use airhand_link::controller::Clip;
use airhand_link::files::RemoteOffer;
use airhand_proto::session::MAX_CLIPBOARD_TEXT;
use tokio::sync::watch;
use tracing::{debug, info, warn};

pub const POLL: Duration = airhand_link::controller::CLIPBOARD_POLL;

const READ_BACKOFF: [u64; 5] = [20, 40, 60, 100, 150];
const WRITE_BACKOFF: [u64; 7] = [20, 40, 60, 100, 150, 200, 250];

fn changes_tx() -> &'static watch::Sender<u64> {
    static TX: OnceLock<watch::Sender<u64>> = OnceLock::new();
    TX.get_or_init(|| watch::Sender::new(0))
}

fn wake_clipboard() {
    changes_tx().send_modify(|n| *n = n.wrapping_add(1));
}

pub fn sequence() -> u32 {
    #[cfg(windows)]
    unsafe {
        windows::Win32::System::DataExchange::GetClipboardSequenceNumber()
    }
    #[cfg(target_os = "linux")]
    {
        x11_watch::sequence()
    }
    #[cfg(target_os = "macos")]
    {
        objc2::rc::autoreleasepool(|_| {
            objc2_app_kit::NSPasteboard::generalPasteboard().changeCount() as u32
        })
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    0
}

fn with_clipboard<T>(
    f: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>,
) -> Result<T, arboard::Error> {
    #[cfg(target_os = "linux")]
    {
        static SHARED: std::sync::Mutex<Option<arboard::Clipboard>> = std::sync::Mutex::new(None);
        let mut g = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_none() {
            *g = Some(arboard::Clipboard::new()?);
        }
        f(g.as_mut().expect("clipboard"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        f(&mut arboard::Clipboard::new()?)
    }
}

pub fn get_text() -> Result<String, arboard::Error> {
    with_clipboard(|c| c.get_text())
}

pub fn set_text(text: &str) -> Result<(), arboard::Error> {
    with_clipboard(|c| c.set_text(text))
}

fn hash(value: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut h);
    // 0 保留为“未同步”
    h.finish() | 1
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CachedClip {
    Clip(Clip),
    EchoImage(u64),
}

fn hash_clip(c: &Clip) -> u64 {
    match c {
        Clip::Text(t) => hash(t),
        Clip::Image { pixel_hash, .. } => *pixel_hash,
        Clip::Files(paths) => hash(("files", paths)),
    }
}

fn hash_cached(c: &CachedClip) -> u64 {
    match c {
        CachedClip::Clip(clip) => hash_clip(clip),
        CachedClip::EchoImage(pixel_hash) => *pixel_hash,
    }
}

fn echo_registry() -> &'static Mutex<Vec<Weak<AtomicU64>>> {
    static REGISTRY: OnceLock<Mutex<Vec<Weak<AtomicU64>>>> = OnceLock::new();
    REGISTRY.get_or_init(Mutex::default)
}

fn register_echo(echo: &Arc<AtomicU64>) {
    let mut g = echo_registry().lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|w| w.strong_count() > 0);
    g.push(Arc::downgrade(echo));
}

fn expect_echo_in(watchers: &mut Vec<Weak<AtomicU64>>, pixel_hash: u64) -> bool {
    watchers.retain(|w| w.strong_count() > 0);
    !watchers.is_empty()
        && watchers
            .iter()
            .all(|w| w.upgrade().is_some_and(|e| e.load(Ordering::Acquire) == pixel_hash))
}

pub(super) fn all_expect_echo(pixel_hash: u64) -> bool {
    let mut g = echo_registry().lock().unwrap_or_else(|e| e.into_inner());
    expect_echo_in(&mut g, pixel_hash)
}

fn get_files() -> Result<Option<Vec<std::path::PathBuf>>, arboard::Error> {
    #[cfg(windows)]
    if crate::winsvc::is_agent()
        && let Some(files) = crate::winsvc::clip::copied_files()
    {
        return files;
    }
    local_files()
}

#[cfg(windows)]
pub fn copied_files() -> Result<Option<Vec<std::path::PathBuf>>, arboard::Error> {
    if crate::clipfiles::is_ours() {
        return Ok(None);
    }
    local_files()
}

fn local_files() -> Result<Option<Vec<std::path::PathBuf>>, arboard::Error> {
    #[cfg(windows)]
    {
        use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
        use windows::Win32::System::Ole::CF_HDROP;
        if unsafe { IsClipboardFormatAvailable(CF_HDROP.0 as u32) }.is_err() {
            return Ok(None);
        }
    }
    match with_clipboard(|c| c.get().file_list()) {
        Ok(files)
            if !files.is_empty() && !files.iter().all(|f| crate::clipfiles::is_our_path(f)) =>
        {
            Ok(Some(files))
        }
        Ok(_) | Err(arboard::Error::ContentNotAvailable) => Ok(None),
        Err(arboard::Error::ConversionFailure) => Ok(None),
        Err(e) => Err(e),
    }
}

/// 文件列表优先（即使是 PNG 文件也还是文件），再取位图，最后才取文本：有的软件给图片附带了文本网址。
fn read_content() -> Result<Option<CachedClip>, arboard::Error> {
    if let Some(files) = get_files()? {
        return Ok(Some(CachedClip::Clip(Clip::Files(files))));
    }
    match with_clipboard(|c| c.get_image()) {
        Ok(img) => {
            if let Some(encoded) = image::encode_with(&img, all_expect_echo) {
                return Ok(Some(match encoded {
                    image::EncodedImage::Clip(clip) => CachedClip::Clip(clip),
                    image::EncodedImage::EchoOnly(h) => CachedClip::EchoImage(h),
                }));
            }
            debug!(
                width = img.width,
                height = img.height,
                "skipping a clipboard image that could not be encoded within the limits"
            );
        }
        Err(arboard::Error::ContentNotAvailable | arboard::Error::ConversionFailure) => {}
        Err(e) => return Err(e),
    }
    match get_text() {
        Ok(t) => Ok(Some(CachedClip::Clip(Clip::Text(t)))),
        Err(arboard::Error::ContentNotAvailable) => Ok(None),
        Err(e) => Err(e),
    }
}

fn read_clip() -> Result<Option<CachedClip>, arboard::Error> {
    let mut backoffs = READ_BACKOFF.iter().copied();
    loop {
        if crate::clipfiles::is_ours() {
            return Ok(None);
        }
        if writer().busy() {
            return Err(arboard::Error::ClipboardOccupied);
        }
        match read_content() {
            Ok(c) => return Ok(c),
            Err(e) => match backoffs.next() {
                Some(ms) => std::thread::sleep(Duration::from_millis(ms)),
                None => return Err(e),
            },
        }
    }
}

fn read_snapshot(
    mut seq_fn: impl FnMut() -> u32,
    mut read: impl FnMut() -> Result<Option<CachedClip>, arboard::Error>,
) -> (u32, Result<Option<CachedClip>, arboard::Error>) {
    for _ in 0..3 {
        let before = seq_fn();
        let res = read();
        let after = seq_fn();
        if before == after || res.is_err() {
            return (after, res);
        }
    }
    let before = seq_fn();
    let res = read();
    let after = seq_fn();
    if before == after {
        (after, res)
    } else {
        (before, res)
    }
}

fn retry_write(cancel: &dyn Fn() -> bool, mut attempt: impl FnMut() -> bool) -> bool {
    for &wait in &WRITE_BACKOFF {
        if cancel() {
            return false;
        }
        if attempt() {
            return true;
        }
        if cancel() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(wait));
    }
    !cancel() && attempt()
}

struct ClipboardWriter {
    state: Mutex<Writes>,
    changed: watch::Sender<()>,
}

impl Default for ClipboardWriter {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            changed: watch::Sender::new(()),
        }
    }
}

#[derive(Default)]
struct Writes {
    running: bool,
    pending: Option<Update>,
}

enum Write {
    Text(String),
    Image(Box<image::Incoming>),
}

struct Update {
    value: Write,
    synced: Weak<AtomicU64>,
    echo: Weak<AtomicU64>,
    changed: watch::Receiver<()>,
}

impl Update {
    fn write(&mut self) -> Option<u64> {
        match &mut self.value {
            Write::Text(t) => {
                let cancel = || {
                    self.changed.has_changed().unwrap_or(true) || self.synced.strong_count() == 0
                };
                retry_write(&cancel, || set_text(t).is_ok()).then(|| hash(t))
            }
            Write::Image(i) => i.write(&mut self.changed, &self.synced),
        }
    }
}

impl ClipboardWriter {
    fn busy(&self) -> bool {
        self.state.lock().unwrap().running
    }

    /// 文件的放置交给平台，之前尚未写入的文本 / 图片不应在它之后覆盖剪贴板。
    fn supersede(&self) {
        let old = {
            let mut state = self.state.lock().unwrap();
            self.changed.send_replace(());
            state.pending.take()
        };
        drop(old);
    }

    /// true 表示调用方需要启动唯一的写任务。
    fn push(&self, value: Write, synced: &Arc<AtomicU64>, echo: &Arc<AtomicU64>) -> bool {
        let (first, old) = {
            let mut state = self.state.lock().unwrap();
            self.changed.send_replace(());
            let old = state.pending.replace(Update {
                value,
                synced: Arc::downgrade(synced),
                echo: Arc::downgrade(echo),
                changed: self.changed.subscribe(),
            });
            (!std::mem::replace(&mut state.running, true), old)
        };
        drop(old);
        first
    }

    fn drain(&self, mut write: impl FnMut(&mut Update) -> Option<u64>) {
        loop {
            let mut update = {
                let mut state = self.state.lock().unwrap();
                match state.pending.take() {
                    Some(update) => update,
                    None => {
                        state.running = false;
                        drop(state);
                        wake_clipboard();
                        return;
                    }
                }
            };
            if update.synced.strong_count() == 0 {
                continue;
            }
            if let Some(h) = write(&mut update) {
                if let (Some(synced), Some(echo)) = (update.synced.upgrade(), update.echo.upgrade())
                {
                    synced.store(h, Ordering::Release);
                    echo.store(h, Ordering::Release);
                }
            } else if !update.changed.has_changed().unwrap_or(true)
                && update.synced.strong_count() != 0
            {
                debug!("clipboard write skipped or failed");
            }
        }
    }
}

fn writer() -> &'static Arc<ClipboardWriter> {
    static WRITER: OnceLock<Arc<ClipboardWriter>> = OnceLock::new();
    WRITER.get_or_init(Arc::default)
}

const READ_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_READS: usize = 3;
const FAILURES_TO_WARN: u32 = 10;

#[derive(Default)]
struct ClipboardReader(Mutex<Reads>);

type ReadResult = Result<Option<Arc<CachedClip>>, arboard::Error>;

#[derive(Default)]
struct Reads {
    latest: Option<(u32, Option<Arc<CachedClip>>)>,
    pending: Option<Pending>,
    running: Arc<AtomicUsize>,
    failures: u32,
    saturated: bool,
}

struct Pending {
    seq: u32,
    started: Instant,
    rx: tokio::sync::oneshot::Receiver<(u32, ReadResult)>,
    slow: bool,
}

struct Running(Arc<AtomicUsize>);

impl Running {
    fn start(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::AcqRel);
        Self(count.clone())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl ClipboardReader {
    #[cfg_attr(not(test), allow(dead_code))]
    fn poll(
        &self,
        seq: u32,
        now: Instant,
        read: impl FnOnce() -> Result<Option<CachedClip>, arboard::Error> + Send + 'static,
    ) -> Option<Option<Arc<CachedClip>>> {
        self.poll_snapshot(seq, now, move || (seq, read()))
    }

    fn poll_snapshot(
        &self,
        seq: u32,
        now: Instant,
        read: impl FnOnce() -> (u32, Result<Option<CachedClip>, arboard::Error>) + Send + 'static,
    ) -> Option<Option<Arc<CachedClip>>> {
        use tokio::sync::oneshot::error::TryRecvError;

        let mut guard = self.0.lock().unwrap();
        let state = &mut *guard;
        if let Some(p) = &mut state.pending {
            match p.rx.try_recv() {
                Ok((read_seq, Ok(clip))) => {
                    if state.failures >= FAILURES_TO_WARN {
                        info!("reading the clipboard works again");
                    }
                    state.failures = 0;
                    state.latest = Some((read_seq, clip));
                    state.pending = None;
                }
                Ok((_, Err(e))) => {
                    state.failures += 1;
                    if state.failures == FAILURES_TO_WARN {
                        warn!("reading the clipboard keeps failing: {e}");
                    } else {
                        debug!("reading the clipboard failed: {e}");
                    }
                    state.pending = None;
                }
                Err(TryRecvError::Closed) => {
                    warn!("reading the clipboard panicked");
                    state.pending = None;
                }
                Err(TryRecvError::Empty)
                    if now.saturating_duration_since(p.started) < READ_TIMEOUT => {}
                Err(TryRecvError::Empty) if p.seq != seq => {
                    warn!(
                        seq = p.seq,
                        "reading the clipboard got no answer in {READ_TIMEOUT:?} and the content has \
                         changed since, reading the new content instead"
                    );
                    state.pending = None;
                }
                Err(TryRecvError::Empty) => {
                    if !std::mem::replace(&mut p.slow, true) {
                        warn!(
                            seq = p.seq,
                            "reading the clipboard got no answer in {READ_TIMEOUT:?}, still waiting \
                             (the program that copied it may be slow or not responding)"
                        );
                    }
                }
            }
        }
        if let Some((at, clip)) = &state.latest
            && *at == seq
        {
            return Some(clip.clone());
        }
        if state.pending.is_none() {
            if state.running.load(Ordering::Acquire) >= MAX_READS {
                if !std::mem::replace(&mut state.saturated, true) {
                    warn!(
                        "{MAX_READS} clipboard reads are stuck, waiting for one of them to return"
                    );
                }
                return None;
            }
            state.saturated = false;
            let (tx, rx) = tokio::sync::oneshot::channel();
            state.pending = Some(Pending {
                seq,
                started: now,
                rx,
                slow: false,
            });
            let running = Running::start(&state.running);
            tokio::task::spawn_blocking(move || {
                let started = Instant::now();
                let (read_seq, res) = read();
                let ok = res.is_ok();
                let clip = res.map(|clip| {
                    clip.filter(|c| match c {
                        CachedClip::Clip(Clip::Text(t)) => {
                            !t.is_empty() && t.len() <= MAX_CLIPBOARD_TEXT
                        }
                        CachedClip::Clip(Clip::Image { .. }) | CachedClip::EchoImage(_) => true,
                        CachedClip::Clip(Clip::Files(f)) => !f.is_empty(),
                    })
                    .map(Arc::new)
                });
                drop(running);
                let took = started.elapsed();
                if took >= READ_TIMEOUT {
                    info!(?took, "a slow clipboard read returned");
                }
                let _ = tx.send((read_seq, clip));
                if ok {
                    wake_clipboard();
                }
            });
        }
        None
    }
}

fn reader() -> &'static ClipboardReader {
    static READER: OnceLock<ClipboardReader> = OnceLock::new();
    READER.get_or_init(ClipboardReader::default)
}

pub struct ClipSync {
    last_seq: u32,
    synced: Arc<AtomicU64>,
    echo: Arc<AtomicU64>,
    applied: Mutex<Option<RemoteOffer>>,
}

impl ClipSync {
    pub fn new() -> Self {
        #[cfg(windows)]
        win_watch::start();
        let echo = Arc::new(AtomicU64::new(0));
        register_echo(&echo);
        Self {
            last_seq: sequence(),
            synced: Arc::new(AtomicU64::new(0)),
            echo,
            applied: Mutex::new(None),
        }
    }

    /// Treat the host clipboard that exists when a session starts as the first update.
    pub fn new_syncing_current() -> Self {
        #[cfg(windows)]
        win_watch::start();
        let echo = Arc::new(AtomicU64::new(0));
        register_echo(&echo);
        Self {
            last_seq: 0,
            synced: Arc::new(AtomicU64::new(0)),
            echo,
            applied: Mutex::new(None),
        }
    }

    #[cfg(test)]
    fn with_seq(seq: u32) -> Self {
        Self {
            last_seq: seq,
            synced: Arc::new(AtomicU64::new(0)),
            echo: Arc::new(AtomicU64::new(0)),
            applied: Mutex::new(None),
        }
    }

    pub fn changes(&self) -> watch::Receiver<u64> {
        #[cfg(windows)]
        win_watch::start();
        changes_tx().subscribe()
    }

    pub fn skip_current(&mut self) {
        self.last_seq = sequence();
    }

    /// 本机剪贴板有新内容（文本、图片或复制的文件，且不是对端刚写入的）时返回它。
    pub fn poll(&mut self) -> Option<Clip> {
        if writer().busy() {
            return None;
        }
        let seq = sequence();
        if seq == self.last_seq {
            return None;
        }
        let clip =
            reader().poll_snapshot(seq, Instant::now(), || read_snapshot(sequence, read_clip))?;
        self.poll_with(seq, writer().busy(), sequence, Some(clip))
    }

    fn poll_with(
        &mut self,
        seq: u32,
        busy: bool,
        current_seq: impl FnOnce() -> u32,
        clip: Option<Option<Arc<CachedClip>>>,
    ) -> Option<Clip> {
        if busy || seq == self.last_seq {
            return None;
        }
        let clip = clip?;
        if current_seq() != seq {
            return None;
        }
        self.last_seq = seq;
        let Some(clip) = clip else {
            self.synced.store(0, Ordering::Release);
            self.echo.store(0, Ordering::Release);
            return None;
        };
        let h = hash_cached(&clip);
        self.synced.store(h, Ordering::Release);
        if self.echo.swap(0, Ordering::AcqRel) == h {
            return None;
        }
        match &*clip {
            CachedClip::Clip(c) => Some(c.clone()),
            CachedClip::EchoImage(_) => None,
        }
    }

    /// 只有带位图标记的公告才取回像素；普通文件仍由 [`crate::clipfiles`] 放置、粘贴时才传。
    pub fn apply_files(&self, offer: RemoteOffer) {
        self.synced.store(0, Ordering::Release);
        self.echo.store(0, Ordering::Release);
        if let Some(file) = offer.image() {
            self.withdraw_mac_files();
            self.queue(Write::Image(Box::new(image::Incoming { offer, file })));
            return;
        }
        writer().supersede();
        *self.applied.lock().unwrap() = Some(offer.clone());
        crate::clipfiles::apply(offer);
    }

    pub fn apply(&self, text: String) {
        if text.len() > MAX_CLIPBOARD_TEXT {
            return;
        }
        self.withdraw_mac_files();
        if !writer().busy() && self.synced.load(Ordering::Acquire) == hash(&text) {
            return;
        }
        self.queue(Write::Text(text));
    }

    fn withdraw_mac_files(&self) {
        #[cfg(target_os = "macos")]
        if let Some(offer) = self.applied.lock().unwrap().take() {
            crate::clipfiles::withdraw(&offer);
        }
    }

    fn queue(&self, value: Write) {
        let writer = writer();
        if writer.push(value, &self.synced, &self.echo) {
            let writer = writer.clone();
            tokio::task::spawn_blocking(move || writer.drain(Update::write));
        }
    }
}

impl airhand_link::controller::ClipboardSync for ClipSync {
    fn local_disk(&self) -> Option<std::sync::Arc<dyn airhand_link::files::disk::Disk>> {
        crate::host::disk::mount(false)
    }

    fn poll(&mut self) -> Option<Clip> {
        ClipSync::poll(self)
    }

    fn apply(&self, text: String) {
        ClipSync::apply(self, text)
    }

    fn apply_files(&self, offer: RemoteOffer) {
        ClipSync::apply_files(self, offer)
    }

    fn changes(&self) -> Option<watch::Receiver<u64>> {
        Some(ClipSync::changes(self))
    }
}

impl Drop for ClipSync {
    fn drop(&mut self) {
        if let Some(offer) = self.applied.lock().unwrap().take() {
            crate::clipfiles::withdraw(&offer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn cached_text(s: &str) -> CachedClip {
        CachedClip::Clip(Clip::Text(s.into()))
    }

    #[tokio::test]
    async fn stalled_clipboard_read_is_shared_and_never_blocks_polling() {
        let reader = ClipboardReader::default();
        let now = Instant::now();
        let (started, ready) = tokio::sync::oneshot::channel();
        let (release, wait) = mpsc::channel();
        assert!(
            reader
                .poll(1, now, move || {
                    let _ = started.send(());
                    wait.recv().unwrap();
                    Ok(Some(cached_text("old")))
                })
                .is_none()
        );
        ready.await.unwrap();
        for _ in 0..100 {
            assert!(
                reader
                    .poll(2, now, || panic!("must not start another blocked read"))
                    .is_none()
            );
        }
        tokio::task::yield_now().await;
        release.send(()).unwrap();
        let text = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(text) = reader.poll(2, now, || Ok(Some(cached_text("new")))) {
                    break text;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let new = cached_text("new");
        assert_eq!(text.as_deref(), Some(&new));
        assert_eq!(
            reader
                .poll(2, now, || panic!("reuse the same sequence"))
                .unwrap()
                .as_deref(),
            Some(&new)
        );
    }

    async fn poll_until(
        reader: &ClipboardReader,
        seq: u32,
        now: Instant,
        text: &'static str,
    ) -> Option<Arc<CachedClip>> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(clip) = reader.poll(seq, now, move || Ok(Some(cached_text(text)))) {
                    break clip;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn a_slow_read_of_the_current_content_is_still_delivered() {
        let reader = ClipboardReader::default();
        let start = Instant::now();
        let (release, wait) = mpsc::channel::<()>();
        assert!(
            reader
                .poll(1, start, move || {
                    let _ = wait.recv();
                    Ok(Some(cached_text("late")))
                })
                .is_none()
        );
        for t in [READ_TIMEOUT / 2, READ_TIMEOUT, READ_TIMEOUT * 10] {
            assert!(
                reader
                    .poll(1, start + t, || panic!("keep waiting for the same content"))
                    .is_none()
            );
            assert!(reader.0.lock().unwrap().pending.is_some());
        }
        release.send(()).unwrap();
        let got = poll_until(&reader, 1, start + READ_TIMEOUT * 10, "read again").await;
        assert_eq!(got.as_deref(), Some(&cached_text("late")));
    }

    #[tokio::test]
    async fn a_stuck_read_of_replaced_content_is_left_behind() {
        let reader = ClipboardReader::default();
        let start = Instant::now();
        let (_release, wait) = mpsc::channel::<()>();
        assert!(
            reader
                .poll(1, start, move || {
                    let _ = wait.recv();
                    Ok(Some(cached_text("stuck")))
                })
                .is_none()
        );
        assert!(
            reader
                .poll(2, start + READ_TIMEOUT / 2, || panic!("still waiting"))
                .is_none()
        );
        assert_eq!(reader.0.lock().unwrap().pending.as_ref().unwrap().seq, 1);
        let got = poll_until(&reader, 2, start + READ_TIMEOUT, "new").await;
        assert_eq!(got.as_deref(), Some(&cached_text("new")));
    }

    #[tokio::test]
    async fn stuck_reads_are_capped() {
        let reader = ClipboardReader::default();
        let start = Instant::now();
        let mut releases = Vec::new();
        for seq in 0..MAX_READS as u32 {
            let (release, wait) = mpsc::channel::<()>();
            releases.push(release);
            assert!(
                reader
                    .poll(seq, start + READ_TIMEOUT * seq, move || {
                        let _ = wait.recv();
                        Ok(None)
                    })
                    .is_none()
            );
            assert_eq!(reader.0.lock().unwrap().pending.as_ref().unwrap().seq, seq);
        }
        let seq = MAX_READS as u32;
        let late = start + READ_TIMEOUT * seq;
        assert!(reader.poll(seq, late, || panic!("too many")).is_none());
        assert!(reader.0.lock().unwrap().pending.is_none());
        assert!(reader.poll(seq, late, || panic!("too many")).is_none());
        assert!(reader.0.lock().unwrap().pending.is_none());
        releases.pop().unwrap().send(()).unwrap();
        let got = poll_until(&reader, seq, late, "new").await;
        assert_eq!(got.as_deref(), Some(&cached_text("new")));
    }

    #[test]
    fn clipboard_writes_are_serial_and_keep_only_the_latest_pending_value() {
        let writer = Arc::new(ClipboardWriter::default());
        let synced = Arc::new(AtomicU64::new(0));
        let echo = Arc::new(AtomicU64::new(0));
        let text = |s: &str| Write::Text(s.to_owned());
        assert!(writer.push(text("A"), &synced, &echo));
        let (started, ready) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let w = writer.clone();
        let task = std::thread::spawn(move || {
            let mut written = Vec::new();
            w.drain(|update| {
                let Write::Text(t) = &update.value else {
                    panic!()
                };
                if t == "A" {
                    started.send(()).unwrap();
                    wait.recv().unwrap();
                }
                written.push(t.to_string());
                Some(hash(t))
            });
            written
        });
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(writer.busy());
        assert!(!writer.push(text("B"), &synced, &echo));
        assert!(!writer.push(text("C"), &synced, &echo));
        release.send(()).unwrap();
        assert_eq!(task.join().unwrap(), ["A", "C"]);
        assert_eq!(synced.load(Ordering::Acquire), hash("C"));
        assert_eq!(echo.load(Ordering::Acquire), hash("C"));
        assert!(!writer.busy());
        assert!(writer.push(text("failed"), &synced, &echo));
        writer.drain(|_| None);
        assert_eq!(synced.load(Ordering::Acquire), hash("C"));
        assert_eq!(echo.load(Ordering::Acquire), hash("C"));
        assert!(writer.push(text("cancelled"), &synced, &echo));
        drop(synced);
        writer.drain(|_| panic!("a closed session must not write queued text"));
    }

    #[test]
    fn supersede_cancels_pending_and_inflight_writes() {
        let writer = Arc::new(ClipboardWriter::default());
        let synced = Arc::new(AtomicU64::new(0));
        let echo = Arc::new(AtomicU64::new(0));
        assert!(writer.push(Write::Text("A".into()), &synced, &echo));
        let (started, ready) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let w = writer.clone();
        let task = std::thread::spawn(move || {
            let mut saw_change = false;
            w.drain(|update| {
                started.send(()).unwrap();
                wait.recv().unwrap();
                saw_change = update.changed.has_changed().unwrap_or(false);
                None
            });
            saw_change
        });
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!writer.push(Write::Text("B".into()), &synced, &echo));
        writer.supersede();
        release.send(()).unwrap();
        assert!(task.join().unwrap());
        assert!(writer.state.lock().unwrap().pending.is_none());
        assert!(!writer.busy());
    }

    #[tokio::test]
    async fn read_snapshot_and_reader_handle_mid_read_sequence_jump_and_wake() {
        let mut seqs = [10u32, 11, 11, 11].into_iter();
        let mut reads = ["stale", "fresh"].into_iter();
        let (snap_seq, snap_res) = read_snapshot(
            || seqs.next().unwrap_or(11),
            || Ok(Some(cached_text(reads.next().unwrap()))),
        );
        assert_eq!(snap_seq, 11);
        assert_eq!(snap_res.unwrap(), Some(cached_text("fresh")));

        let mut jumping = [1u32, 2, 3, 4, 5, 6, 7, 8].into_iter();
        let (torn_seq, _) = read_snapshot(
            || jumping.next().unwrap(),
            || Ok(Some(cached_text("torn"))),
        );
        assert_eq!(torn_seq, 7);

        let reader = ClipboardReader::default();
        let now = Instant::now();
        let mut wake = changes_tx().subscribe();
        assert!(
            reader
                .poll_snapshot(1, now, || (2, Ok(Some(cached_text("jumped")))))
                .is_none()
        );
        let got = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                wake.changed().await.unwrap();
                if let Some(got) = reader.poll_snapshot(2, now, || {
                    panic!("must reuse snapshot cached under post-jump seq")
                }) {
                    break got;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(got.as_deref(), Some(&cached_text("jumped")));
    }

    #[test]
    fn retry_write_succeeds_after_transient_busy_and_stops_when_cancelled() {
        let mut attempts = 0usize;
        assert!(retry_write(&|| false, || {
            attempts += 1;
            attempts >= 3
        }));
        assert_eq!(attempts, 3);

        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let mut attempts = 0usize;
        assert!(!retry_write(&|| cancelled.load(Ordering::Relaxed), || {
            attempts += 1;
            cancelled.store(true, Ordering::Relaxed);
            false
        }));
        assert_eq!(attempts, 1);
    }

    #[test]
    fn same_content_can_be_recopied_while_remote_echo_is_suppressed() {
        let mut sync = ClipSync::with_seq(1);
        let writer = ClipboardWriter::default();

        assert!(writer.push(Write::Text("hello".into()), &sync.synced, &sync.echo));
        writer.drain(|update| {
            let Write::Text(t) = &update.value else {
                panic!()
            };
            Some(hash(t))
        });
        assert_eq!(sync.synced.load(Ordering::Acquire), hash("hello"));
        assert_eq!(sync.echo.load(Ordering::Acquire), hash("hello"));

        let clip = Some(Some(Arc::new(cached_text("hello"))));
        assert_eq!(sync.poll_with(2, false, || 2, clip), None);
        assert_eq!(sync.echo.load(Ordering::Acquire), 0);

        let clip = Some(Some(Arc::new(cached_text("hello"))));
        assert_eq!(
            sync.poll_with(3, false, || 3, clip),
            Some(Clip::Text("hello".into()))
        );

        assert_eq!(sync.poll_with(4, false, || 4, Some(None)), None);
        assert_eq!(sync.synced.load(Ordering::Acquire), 0);
        assert_eq!(sync.echo.load(Ordering::Acquire), 0);

        assert!(writer.push(Write::Text("fail".into()), &sync.synced, &sync.echo));
        writer.drain(|_| None);
        assert_eq!(sync.synced.load(Ordering::Acquire), 0);
        assert_eq!(sync.echo.load(Ordering::Acquire), 0);
    }

    #[test]
    fn echo_image_suppresses_echo_once_and_allows_local_recopy() {
        let mut sync = ClipSync::with_seq(1);
        let pixel_hash = 0x1234_5678_9abc_def1u64;
        sync.synced.store(pixel_hash, Ordering::Release);
        sync.echo.store(pixel_hash, Ordering::Release);

        let echo_clip = Some(Some(Arc::new(CachedClip::EchoImage(pixel_hash))));
        assert_eq!(sync.poll_with(2, false, || 2, echo_clip), None);
        assert_eq!(sync.echo.load(Ordering::Acquire), 0);
        assert_eq!(sync.synced.load(Ordering::Acquire), pixel_hash);

        let img = Clip::Image {
            png: bytes::Bytes::from_static(b"png"),
            pixel_hash,
        };
        let recopy = Some(Some(Arc::new(CachedClip::Clip(img.clone()))));
        assert_eq!(sync.poll_with(3, false, || 3, recopy), Some(img));
    }

    #[test]
    fn multi_session_echo_registry_only_skips_when_all_live_sessions_expect_hash() {
        let mut watchers = Vec::new();
        assert!(!expect_echo_in(&mut watchers, 42));

        let a = Arc::new(AtomicU64::new(42));
        let b = Arc::new(AtomicU64::new(0));
        watchers.push(Arc::downgrade(&a));
        watchers.push(Arc::downgrade(&b));
        assert!(!expect_echo_in(&mut watchers, 42));

        b.store(42, Ordering::Release);
        assert!(expect_echo_in(&mut watchers, 42));

        drop(b);
        assert!(expect_echo_in(&mut watchers, 42));
        assert_eq!(watchers.len(), 1);

        a.store(0, Ordering::Release);
        assert!(!expect_echo_in(&mut watchers, 42));
    }
}

#[cfg(windows)]
mod win_watch {
    use std::sync::Once;

    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::DataExchange::{
        AddClipboardFormatListener, RemoveClipboardFormatListener,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        HWND_MESSAGE, MSG, RegisterClassW, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE,
        WM_CLIPBOARDUPDATE, WNDCLASSW,
    };
    use windows::core::{PCWSTR, w};

    static START: Once = Once::new();

    pub fn start() {
        START.call_once(|| {
            if let Err(e) = std::thread::Builder::new()
                .name("airhand-clipboard".into())
                .spawn(run)
            {
                tracing::warn!("can't start the Windows clipboard watcher: {e}");
            }
        });
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_CLIPBOARDUPDATE {
            super::wake_clipboard();
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    fn run() {
        unsafe {
            let hinstance = GetModuleHandleW(None)
                .ok()
                .map(|m| HINSTANCE(m.0))
                .unwrap_or_default();
            let class = w!("AirhandPlusClipboardListener");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinstance,
                lpszClassName: class,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let hwnd = match CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                PCWSTR::null(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(hinstance),
                None,
            ) {
                Ok(h) => h,
                Err(e) => {
                    tracing::warn!("can't create the Windows clipboard listener window: {e}");
                    return;
                }
            };
            if let Err(e) = AddClipboardFormatListener(hwnd) {
                tracing::warn!("can't listen for Windows clipboard updates: {e}");
                let _ = DestroyWindow(hwnd);
                return;
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = RemoveClipboardFormatListener(hwnd);
            let _ = DestroyWindow(hwnd);
        }
    }
}

#[cfg(target_os = "linux")]
mod x11_watch {
    use std::sync::Once;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
    use x11rb::protocol::xproto::ConnectionExt as _;

    static SEQ: AtomicU32 = AtomicU32::new(1);
    static START: Once = Once::new();

    pub fn sequence() -> u32 {
        START.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("airhand-clipboard".into())
                .spawn(|| {
                    let mut failures = 0u32;
                    loop {
                        if let Err(e) = watch() {
                            failures += 1;
                            if failures == 1 || failures.is_multiple_of(60) {
                                tracing::warn!("can't watch the clipboard: {e:#}");
                            }
                        }
                        SEQ.fetch_add(1, Ordering::AcqRel);
                        super::wake_clipboard();
                        std::thread::sleep(Duration::from_secs(5));
                    }
                });
        });
        SEQ.load(Ordering::Acquire)
    }

    fn watch() -> anyhow::Result<()> {
        let x = crate::host::x11::X11::connect()?;
        x.conn.xfixes_query_version(5, 0)?.reply()?;
        let atom = x.conn.intern_atom(false, b"CLIPBOARD")?.reply()?.atom;
        let mask = SelectionEventMask::SET_SELECTION_OWNER
            | SelectionEventMask::SELECTION_WINDOW_DESTROY
            | SelectionEventMask::SELECTION_CLIENT_CLOSE;
        x.conn.xfixes_select_selection_input(x.root(), atom, mask)?;
        x.conn.flush()?;
        loop {
            if let Event::XfixesSelectionNotify(_) = x.conn.wait_for_event()? {
                SEQ.fetch_add(1, Ordering::AcqRel);
                super::wake_clipboard();
            }
        }
    }
}
