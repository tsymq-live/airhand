//! 剪贴板双向同步（被控端与控制端共用）：文本，和复制的文件（只发清单，粘贴时才传，见 `airhand_link::files`）。
//!
//! * 检测到变化后才读取内容：Windows 用 `GetClipboardSequenceNumber`，Linux 用 XFIXES 的
//!   选择所有者变化通知，macOS 用 `NSPasteboard.changeCount`（都不需要读取内容，几乎零开销）；
//! * 记录"双方已一致"的内容哈希，抑制回声（A 写入 B → B 检测到变化 → 又发回 A）；
//! * 对方复制的文件由 [`crate::clipfiles`] 放进本机剪贴板；本机剪贴板里是自己放的那些时不算本机复制了文件；
//! * Windows 服务里的被控端（SYSTEM）看不到资源管理器复制的文件（剪贴板里只看得到文字），复制了哪些文件请托盘读
//!   （见 `winsvc::clip`）。

use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use airhand_link::controller::Clip;
use airhand_link::files::RemoteOffer;
use airhand_proto::session::MAX_CLIPBOARD_TEXT;
use tracing::{debug, info, warn};

/// 轮询间隔（被控端与控制端相同；作为平台通知之外的兜底检查）
pub const POLL: Duration = airhand_link::controller::CLIPBOARD_POLL;

/// 其它程序占用剪贴板时的读取退避（总等待约 370 ms）
const READ_BACKOFF: [u64; 5] = [20, 40, 60, 100, 150];
/// 写入被占用时的退避（共 8 次尝试，最长等 820 ms）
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

/// 在剪贴板对象上执行操作。
///
/// X11 的剪贴板内容由"所有者"进程提供，arboard 的最后一个实例释放后内容就没了，
/// 所以 Linux 上整个进程共用一个一直存活的实例；Windows 上每次新建即可。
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
    // 0 保留为"未同步"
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

/// 剪贴板里复制的文件（没有时为 `None`）。Windows 服务里的被控端请托盘以登录的用户的身份读（见模块说明）；
/// 没有托盘时自己读（多半读不到，反正也公告不了：本机的文件也要托盘读）
fn get_files() -> Result<Option<Vec<std::path::PathBuf>>, arboard::Error> {
    #[cfg(windows)]
    if crate::winsvc::is_agent()
        && let Some(files) = crate::winsvc::clip::copied_files()
    {
        return files;
    }
    local_files()
}

/// 托盘替服务里的被控端读：本机剪贴板里复制的文件，自己放进去的对方的文件不算（见模块说明）
#[cfg(windows)]
pub fn copied_files() -> Result<Option<Vec<std::path::PathBuf>>, arboard::Error> {
    if crate::clipfiles::is_ours() {
        return Ok(None);
    }
    local_files()
}

/// 本进程读剪贴板里复制的文件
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
        // 自己放进去的对方的文件（Linux：本程序挂的文件系统里的）不算本机复制的
        Ok(files)
            if !files.is_empty() && !files.iter().all(|f| crate::clipfiles::is_our_path(f)) =>
        {
            Ok(Some(files))
        }
        Ok(_) | Err(arboard::Error::ContentNotAvailable) => Ok(None),
        // 有的平台上剪贴板里不是文件时报的是别的错误：当作没有文件，接着读文本
        Err(arboard::Error::ConversionFailure) => Ok(None),
        Err(e) => Err(e),
    }
}

/// 剪贴板里是什么：复制的文件优先，不然是文本。自己放进去的对方的文件不算（见模块说明）
fn read_clip() -> Result<Option<Clip>, arboard::Error> {
    for attempt in 0..=READ_BACKOFF.len() {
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
            Err(e) if attempt == READ_BACKOFF.len() => return Err(e),
            // 其它程序正占用剪贴板，稍后重试；失败不能被缓存成这个序号没有内容。
            Err(_) => std::thread::sleep(Duration::from_millis(READ_BACKOFF[attempt])),
        }
    }
    unreachable!()
}

/// 读取一个在读前后序号一致的剪贴板快照：Windows 上部分应用复制时会连续触发多次序号跳变，
/// 重读一次即可拿到稳定后的新序号和内容，避免丢掉刚读完的快照再等下一轮。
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

/// 整个进程只有一个写入任务。正在写一项时，其余更新只保留最新的一项；
/// 不让不同会话或连续更新创建无界的阻塞任务，也不让旧写入晚于新写入完成。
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

    /// true 表示调用方需要启动唯一的写任务。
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
            // 会话已经结束的、尚未开始的写入不再执行。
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

/// 一次读取这么久还没返回算慢。剪贴板里的内容可能要复制它的程序现做（延迟渲染），内容大（Excel 里一大片）、
/// 要经网络现取（远程桌面、虚拟机）时要好几秒，那个程序不响应时要等到系统放弃（Windows 最多 30 秒）。
/// 读的还是剪贴板里现在的内容就一直等：晚到的照样同步；剪贴板已经换了内容的就不再等它，读新的
const READ_TIMEOUT: Duration = Duration::from_secs(5);
/// 同时在跑的读取最多这么多个，包括不再等的、还卡着的：卡住的线程收不回来，不能每次都开新的
const MAX_READS: usize = 3;
/// 连续读失败这么多次（约 3 秒）才记警告：别的程序偶尔正开着剪贴板，下一次就好了
const FAILURES_TO_WARN: u32 = 10;

/// 只等一个读取的结果。所有会话共享按剪贴板序号缓存的结果；
/// poll 只取已经完成的结果，慢的系统调用不能暂停会话或堆积阻塞任务。
/// 读的是剪贴板里现在的内容时一直等它（慢也不丢）；剪贴板换了内容、在等的读取 [`READ_TIMEOUT`] 还没返回，
/// 就不再等它，读新的（不然新内容要等旧的读完才同步得出去）。卡着没返回的读取最多留 [`MAX_READS`] 个。
#[derive(Default)]
struct ClipboardReader(Mutex<Reads>);

type ReadResult = Result<Option<Arc<Clip>>, arboard::Error>;

#[derive(Default)]
struct Reads {
    latest: Option<(u32, Option<Arc<Clip>>)>,
    pending: Option<Pending>,
    /// 在跑的读取，包括不再等的、还没返回的
    running: Arc<AtomicUsize>,
    /// 连续读失败的次数
    failures: u32,
    /// 卡着的读取占满了名额，在等它们返回（只记一次日志）
    saturated: bool,
}

/// 正在等结果的读取
struct Pending {
    seq: u32,
    started: Instant,
    rx: tokio::sync::oneshot::Receiver<(u32, ReadResult)>,
    /// 已经记过"读得慢"的日志
    slow: bool,
}

/// 在跑的一个读取：读完（或者读取 panic）时从计数里减掉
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
                // 下一次 poll 重读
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
                // 剪贴板已经换了内容：不再等旧的（线程收不回来，还算在 running 里），读新的
                Err(TryRecvError::Empty) if p.seq != seq => {
                    warn!(
                        seq = p.seq,
                        "reading the clipboard got no answer in {READ_TIMEOUT:?} and the content has \
                         changed since, reading the new content instead"
                    );
                    state.pending = None;
                }
                // 读的还是现在的内容：接着等，晚到的照样同步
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

/// 单个会话的同步状态。
pub struct ClipSync {
    last_seq: u32,
    synced: Arc<AtomicU64>,
    /// 最近一次由本端写入远端内容时记录的哈希：只用于抑制这一次写入产生的回声，
    /// 不会阻止用户之后在本地再次显式复制相同的内容。
    echo: Arc<AtomicU64>,
    /// 最近放进本机剪贴板的对方的文件：会话结束时还在剪贴板里的话拿掉
    applied: Mutex<Option<RemoteOffer>>,
}

impl ClipSync {
    pub fn new() -> Self {
        #[cfg(windows)]
        win_watch::start();
        // 从"当前状态"开始，只同步之后的变化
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

    /// 剪贴板可能发生变化或后台读取完成时的通知接收端。
    pub fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        #[cfg(windows)]
        win_watch::start();
        changes_tx().subscribe()
    }

    /// 忽略当前剪贴板变化序号（例如“允许同步剪切板”关闭期间发生的本机复制，避免重新打开时泄漏）
    pub fn skip_current(&mut self) {
        self.last_seq = sequence();
    }

    /// 本机剪贴板有新内容（文本、复制的文件，且不是对端刚写入的）时返回它。
    pub fn poll(&mut self) -> Option<Clip> {
        // 写入过程中不读取中间状态，否则 A、B 连续更新时会把短暂的 A 当成本机变化回传。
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
            // 非文本/空内容/本程序放置的虚拟文件：清除同步状态，避免之后再复制相同文本被误拦截。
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

    /// 对方复制了文件：放进本机剪贴板（粘贴时才传，见 [`crate::clipfiles`]）
    pub fn apply_files(&self, offer: RemoteOffer) {
        // 之后本机再复制同样的东西也要同步过去
        self.synced.store(0, Ordering::Release);
        self.echo.store(0, Ordering::Release);
        *self.applied.lock().unwrap() = Some(offer.clone());
        crate::clipfiles::apply(offer);
    }

    /// 串行写入对端的最新文本。只有写入成功才更新同步哈希；写入期间 poll 不回传中间状态。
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

/// 控制端会话用它同步本机剪贴板（见 `airhand_link::controller::Frontend::Desktop`）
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
    /// 会话结束了：本机剪贴板里还是它的文件的话拿掉（之后粘贴也取不到了）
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
        // 同一线程上的会话仍可处理心跳；序号变化后只发布新读数。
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

    /// 一直轮询到读出结果（读取在阻塞线程上）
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

    /// 复制它的程序现做得很慢（内容大、要经网络取）：剪贴板还是它时一直等，不开新的读取，晚到的照样交出来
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

    /// 读取一直不返回、剪贴板又换了内容：等一会儿（READ_TIMEOUT）就不再等旧的，读新的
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
        // 旧的还没等够：接着等，不开新的读取
        assert!(
            reader
                .poll(2, start + READ_TIMEOUT / 2, || panic!("still waiting"))
                .is_none()
        );
        assert_eq!(reader.0.lock().unwrap().pending.as_ref().unwrap().seq, 1);
        // 等够了：读新的（卡住的那个还没返回）
        let got = poll_until(&reader, 2, start + READ_TIMEOUT, "new").await;
        assert_eq!(got.as_deref(), Some(&Clip::Text("new".into())));
    }

    /// 卡住的读取最多留 MAX_READS 个：满了就先不读，有一个返回了再接着读
    #[tokio::test]
    async fn stuck_reads_are_capped() {
        let reader = ClipboardReader::default();
        let start = Instant::now();
        let mut releases = Vec::new();
        // 每次剪贴板都换了内容、之前的读取都等够了还没返回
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
        // 一个卡住的返回了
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

        // 连续跳变超出重试次数时返回读取前序号，避免被缓存成最新序号下的半截状态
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

        // 1. 远端写入 "hello"：成功写入后更新 synced 与 echo
        assert!(writer.push("hello".into(), &sync.synced, &sync.echo));
        writer.drain(|_, _| true);
        assert_eq!(sync.synced.load(Ordering::Acquire), hash("hello"));
        assert_eq!(sync.echo.load(Ordering::Acquire), hash("hello"));

        // 2. 本机随即读到这次写入的内容：回声被抑制一次，echo 被消费清零
        let clip = Some(Some(Arc::new(Clip::Text("hello".into()))));
        assert_eq!(sync.poll_with(2, false, || 2, clip), None);
        assert_eq!(sync.echo.load(Ordering::Acquire), 0);

        // 3. 用户在本机再次显式复制相同文本 "hello"：可以再次发出
        let clip = Some(Some(Arc::new(Clip::Text("hello".into()))));
        assert_eq!(
            sync.poll_with(3, false, || 3, clip),
            Some(Clip::Text("hello".into()))
        );

        // 4. 剪贴板变成截图/非文本（None）：清空 synced 与 echo
        assert_eq!(sync.poll_with(4, false, || 4, Some(None)), None);
        assert_eq!(sync.synced.load(Ordering::Acquire), 0);
        assert_eq!(sync.echo.load(Ordering::Acquire), 0);

        // 5. 写入失败不更新 synced 与 echo
        assert!(writer.push("fail".into(), &sync.synced, &sync.echo));
        writer.drain(|_, _| false);
        assert_eq!(sync.synced.load(Ordering::Acquire), 0);
        assert_eq!(sync.echo.load(Ordering::Acquire), 0);
    }
}

/// Windows：用隐藏消息窗口监听 `WM_CLIPBOARDUPDATE`，剪贴板变化时立即唤醒会话轮询。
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

/// Linux：监听 CLIPBOARD 选择的所有者变化（XFIXES），每次变化计数加一，作用相当于 Windows 的剪贴板序号。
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
                        // 连接断开：可能错过了变化，让下一次轮询重新读取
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
