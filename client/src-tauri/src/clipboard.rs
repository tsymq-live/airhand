use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use airhand_link::controller::Clip;
use airhand_link::files::RemoteOffer;
use airhand_proto::session::MAX_CLIPBOARD_TEXT;
use tracing::{debug, info, warn};

pub const POLL: Duration = airhand_link::controller::CLIPBOARD_POLL;

const READ_BACKOFF: [u64; 5] = [20, 40, 60, 100, 150];
const WRITE_BACKOFF: [u64; 7] = [20, 40, 60, 100, 150, 200, 250];

fn changes_tx() -> &'static tokio::sync::watch::Sender<u64> {
    static TX: OnceLock<tokio::sync::watch::Sender<u64>> = OnceLock::new();
    TX.get_or_init(|| tokio::sync::watch::Sender::new(0))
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

fn hash(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish() | 1
}

fn hash_clip(c: &Clip) -> u64 {
    match c {
        Clip::Text(t) => hash(t),
        Clip::Files(paths) => {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            "files".hash(&mut h);
            paths.hash(&mut h);
            h.finish() | 1
        }
    }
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

fn read_clip() -> Result<Option<Clip>, arboard::Error> {
    let mut backoffs = READ_BACKOFF.iter().copied();
    loop {
        if crate::clipfiles::is_ours() {
            return Ok(None);
        }
        if writer().busy() {
            return Err(arboard::Error::ClipboardOccupied);
        }
        let read = get_files().and_then(|files| match files {
            Some(files) => Ok(Some(Clip::Files(files))),
            None => match get_text() {
                Ok(t) => Ok(Some(Clip::Text(t))),
                Err(arboard::Error::ContentNotAvailable) => Ok(None),
                Err(e) => Err(e),
            },
        });
        match read {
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
    mut read: impl FnMut() -> Result<Option<Clip>, arboard::Error>,
) -> (u32, Result<Option<Clip>, arboard::Error>) {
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

fn write_text_until(t: &str, cancel: &dyn Fn() -> bool) -> bool {
    retry_write(cancel, || set_text(t).is_ok())
}

#[derive(Default)]
struct ClipboardWriter(Mutex<Writes>);

#[derive(Default)]
struct Writes {
    running: bool,
    pending: Option<Update>,
}

struct Update {
    text: String,
    synced: Weak<AtomicU64>,
    echo: Weak<AtomicU64>,
}

impl ClipboardWriter {
    fn busy(&self) -> bool {
        self.0.lock().unwrap().running
    }

    fn has_pending(&self) -> bool {
        self.0.lock().unwrap().pending.is_some()
    }

    fn push(&self, text: String, synced: &Arc<AtomicU64>, echo: &Arc<AtomicU64>) -> bool {
        let mut state = self.0.lock().unwrap();
        state.pending = Some(Update {
            text,
            synced: Arc::downgrade(synced),
            echo: Arc::downgrade(echo),
        });
        !std::mem::replace(&mut state.running, true)
    }

    fn drain(&self, mut write: impl FnMut(&str, &dyn Fn() -> bool) -> bool) {
        loop {
            let update = {
                let mut state = self.0.lock().unwrap();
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
            let cancel = || self.has_pending() || update.synced.strong_count() == 0;
            if write(&update.text, &cancel) {
                if let (Some(synced), Some(echo)) = (update.synced.upgrade(), update.echo.upgrade())
                {
                    let h = hash(&update.text);
                    synced.store(h, Ordering::Release);
                    echo.store(h, Ordering::Release);
                }
            } else if !cancel() {
                warn!("writing the clipboard failed after retries");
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

type ReadResult = Result<Option<Arc<Clip>>, arboard::Error>;

#[derive(Default)]
struct Reads {
    latest: Option<(u32, Option<Arc<Clip>>)>,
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
        read: impl FnOnce() -> Result<Option<Clip>, arboard::Error> + Send + 'static,
    ) -> Option<Option<Arc<Clip>>> {
        self.poll_snapshot(seq, now, move || (seq, read()))
    }

    fn poll_snapshot(
        &self,
        seq: u32,
        now: Instant,
        read: impl FnOnce() -> (u32, Result<Option<Clip>, arboard::Error>) + Send + 'static,
    ) -> Option<Option<Arc<Clip>>> {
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
                        Clip::Text(t) => !t.is_empty() && t.len() <= MAX_CLIPBOARD_TEXT,
                        Clip::Files(f) => !f.is_empty(),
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
        Self {
            last_seq: sequence(),
            synced: Arc::new(AtomicU64::new(0)),
            echo: Arc::new(AtomicU64::new(0)),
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

    pub fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        #[cfg(windows)]
        win_watch::start();
        changes_tx().subscribe()
    }

    pub fn skip_current(&mut self) {
        self.last_seq = sequence();
    }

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
        clip: Option<Option<Arc<Clip>>>,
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
        let h = hash_clip(&clip);
        self.synced.store(h, Ordering::Release);
        if self.echo.swap(0, Ordering::AcqRel) == h {
            return None;
        }
        Some((*clip).clone())
    }

    pub fn apply_files(&self, offer: RemoteOffer) {
        self.synced.store(0, Ordering::Release);
        self.echo.store(0, Ordering::Release);
        *self.applied.lock().unwrap() = Some(offer.clone());
        crate::clipfiles::apply(offer);
    }

    pub fn apply(&self, text: String) {
        if text.len() > MAX_CLIPBOARD_TEXT {
            return;
        }
        #[cfg(target_os = "macos")]
        if let Some(offer) = self.applied.lock().unwrap().take() {
            crate::clipfiles::withdraw(&offer);
        }
        let writer = writer();
        if !writer.busy() && self.synced.load(Ordering::Acquire) == hash(&text) {
            return;
        }
        if writer.push(text, &self.synced, &self.echo) {
            let writer = writer.clone();
            tokio::task::spawn_blocking(move || writer.drain(write_text_until));
        }
    }
}

impl airhand_link::controller::ClipboardSync for ClipSync {
    fn poll(&mut self) -> Option<Clip> {
        ClipSync::poll(self)
    }

    fn apply(&self, text: String) {
        ClipSync::apply(self, text)
    }

    fn apply_files(&self, offer: RemoteOffer) {
        ClipSync::apply_files(self, offer)
    }

    fn changes(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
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
                    Ok(Some(Clip::Text("old".into())))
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
                if let Some(text) = reader.poll(2, now, || Ok(Some(Clip::Text("new".into())))) {
                    break text;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let new = Clip::Text("new".into());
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
    ) -> Option<Arc<Clip>> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(clip) = reader.poll(seq, now, move || Ok(Some(Clip::Text(text.into()))))
                {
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
                    Ok(Some(Clip::Text("late".into())))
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
        assert_eq!(got.as_deref(), Some(&Clip::Text("late".into())));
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
                    Ok(Some(Clip::Text("stuck".into())))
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
        assert_eq!(got.as_deref(), Some(&Clip::Text("new".into())));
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
        assert_eq!(got.as_deref(), Some(&Clip::Text("new".into())));
    }

    #[test]
    fn clipboard_writes_are_serial_and_keep_only_the_latest_pending_value() {
        let writer = Arc::new(ClipboardWriter::default());
        let synced = Arc::new(AtomicU64::new(0));
        let echo = Arc::new(AtomicU64::new(0));
        assert!(writer.push("A".into(), &synced, &echo));
        let (started, ready) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let w = writer.clone();
        let task = std::thread::spawn(move || {
            let mut written = Vec::new();
            w.drain(|text, _cancel| {
                if text == "A" {
                    started.send(()).unwrap();
                    wait.recv().unwrap();
                }
                written.push(text.to_string());
                true
            });
            written
        });
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(writer.busy());
        assert!(!writer.push("B".into(), &synced, &echo));
        assert!(!writer.push("C".into(), &synced, &echo));
        release.send(()).unwrap();
        assert_eq!(task.join().unwrap(), ["A", "C"]);
        assert_eq!(synced.load(Ordering::Acquire), hash("C"));
        assert_eq!(echo.load(Ordering::Acquire), hash("C"));
        assert!(!writer.busy());
        assert!(writer.push("failed".into(), &synced, &echo));
        writer.drain(|_, _| false);
        assert_eq!(synced.load(Ordering::Acquire), hash("C"));
        assert_eq!(echo.load(Ordering::Acquire), hash("C"));
        assert!(writer.push("cancelled".into(), &synced, &echo));
        drop(synced);
        writer.drain(|_, _| panic!("a closed session must not write queued text"));
    }

    #[tokio::test]
    async fn read_snapshot_and_reader_handle_mid_read_sequence_jump_and_wake() {
        let mut seqs = [10u32, 11, 11, 11].into_iter();
        let mut reads = ["stale", "fresh"].into_iter();
        let (snap_seq, snap_res) = read_snapshot(
            || seqs.next().unwrap_or(11),
            || Ok(Some(Clip::Text(reads.next().unwrap().into()))),
        );
        assert_eq!(snap_seq, 11);
        assert_eq!(snap_res.unwrap(), Some(Clip::Text("fresh".into())));

        let mut jumping = [1u32, 2, 3, 4, 5, 6, 7, 8].into_iter();
        let (torn_seq, _) = read_snapshot(
            || jumping.next().unwrap(),
            || Ok(Some(Clip::Text("torn".into()))),
        );
        assert_eq!(torn_seq, 7);

        let reader = ClipboardReader::default();
        let now = Instant::now();
        let mut wake = changes_tx().subscribe();
        assert!(
            reader
                .poll_snapshot(1, now, || (2, Ok(Some(Clip::Text("jumped".into())))))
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
        assert_eq!(got.as_deref(), Some(&Clip::Text("jumped".into())));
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

        assert!(writer.push("hello".into(), &sync.synced, &sync.echo));
        writer.drain(|_, _| true);
        assert_eq!(sync.synced.load(Ordering::Acquire), hash("hello"));
        assert_eq!(sync.echo.load(Ordering::Acquire), hash("hello"));

        let clip = Some(Some(Arc::new(Clip::Text("hello".into()))));
        assert_eq!(sync.poll_with(2, false, || 2, clip), None);
        assert_eq!(sync.echo.load(Ordering::Acquire), 0);

        let clip = Some(Some(Arc::new(Clip::Text("hello".into()))));
        assert_eq!(
            sync.poll_with(3, false, || 3, clip),
            Some(Clip::Text("hello".into()))
        );

        assert_eq!(sync.poll_with(4, false, || 4, Some(None)), None);
        assert_eq!(sync.synced.load(Ordering::Acquire), 0);
        assert_eq!(sync.echo.load(Ordering::Acquire), 0);

        assert!(writer.push("fail".into(), &sync.synced, &sync.echo));
        writer.drain(|_, _| false);
        assert_eq!(sync.synced.load(Ordering::Acquire), 0);
        assert_eq!(sync.echo.load(Ordering::Acquire), 0);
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
