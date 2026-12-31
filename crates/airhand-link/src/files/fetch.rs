use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use airhand_proto::SessionLane;
use airhand_proto::files::{
    FileEntry, FileError, FileMsg, MAX_FETCHES, MAX_TREE, WINDOW, reset, valid_path,
};
use bytes::Bytes;
use quinn::{ReadError, RecvStream, VarInt};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch};
use tokio::task::JoinSet;
use tracing::debug;

use super::Inner;
use crate::lanes::LaneStreams;
use crate::secure::Opener;
use crate::wire::{WireError, read_packet};

const LIST_TIMEOUT: Duration = Duration::from_secs(30);
const STREAM_TIMEOUT: Duration = Duration::from_secs(30);
const RETRIES: u8 = 3;
const KEEP_OFFERS: usize = 2;

pub(super) struct Remote {
    offers: VecDeque<u32>,
    cleared: bool,
    next_req: u32,
    lists: HashMap<u32, oneshot::Sender<Page>>,
    next_fetch: u32,
    slots: HashMap<u32, Slot>,
    permits: Arc<Semaphore>,
}

impl Default for Remote {
    fn default() -> Self {
        Self {
            offers: VecDeque::new(),
            cleared: false,
            next_req: 0,
            lists: HashMap::new(),
            next_fetch: 0,
            slots: HashMap::new(),
            permits: Arc::new(Semaphore::new(MAX_FETCHES)),
        }
    }
}

type Page = Result<(Vec<FileEntry>, Option<u32>), FileError>;

struct Slot {
    opener: Option<Opener>,
    tx: mpsc::Sender<Delivery>,
    failed: watch::Sender<Option<FileError>>,
    expected: u64,
}

enum Delivery {
    Data(Bytes),
    End,
    Error(FileError),
}

#[derive(Clone)]
pub struct RemoteOffer {
    inner: Arc<Inner>,
    clip: u32,
    items: Arc<Vec<FileEntry>>,
    image_size: Option<u64>,
}

impl std::fmt::Debug for RemoteOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteOffer")
            .field("clip", &self.clip)
            .field("items", &self.items.len())
            .finish()
    }
}

impl PartialEq for RemoteOffer {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner) && self.clip == other.clip
    }
}

pub(super) fn offered(inner: &Arc<Inner>, clip: u32, items: Vec<FileEntry>) -> RemoteOffer {
    let mut seen = HashSet::new();
    let items: Vec<_> = items
        .into_iter()
        .filter(|i| {
            i.path.len() == 1
                && airhand_proto::files::valid_name(&i.path[0])
                && seen.insert(i.path[0].clone())
        })
        .collect();
    push_remote_offer(inner, clip, Arc::new(items), None)
}

pub(super) fn offered_image(inner: &Arc<Inner>, clip: u32, size: u64) -> Option<RemoteOffer> {
    if !(1..=airhand_proto::files::MAX_CLIPBOARD_PNG as u64).contains(&size) {
        return None;
    }
    let items = Arc::new(vec![super::image::entry(size)]);
    Some(push_remote_offer(inner, clip, items, Some(size)))
}

fn push_remote_offer(
    inner: &Arc<Inner>,
    clip: u32,
    items: Arc<Vec<FileEntry>>,
    image_size: Option<u64>,
) -> RemoteOffer {
    let mut r = inner.remote.lock().unwrap();
    r.offers.push_back(clip);
    while r.offers.len() > KEEP_OFFERS {
        r.offers.pop_front();
    }
    r.cleared = false;
    drop(r);
    inner.bump_remote_rev();
    debug!(
        clip,
        items = items.len(),
        image = image_size.is_some(),
        "the peer offered clipboard files"
    );
    RemoteOffer {
        inner: inner.clone(),
        clip,
        items,
        image_size,
    }
}

pub(super) fn cleared(inner: &Inner) {
    let was_cleared = std::mem::replace(&mut inner.remote.lock().unwrap().cleared, true);
    if !was_cleared {
        inner.bump_remote_rev();
    }
}

pub(super) fn listing(
    inner: &Inner,
    req: u32,
    entries: Vec<FileEntry>,
    next: Option<u32>,
    error: Option<FileError>,
) {
    if let Some(tx) = inner.remote.lock().unwrap().lists.remove(&req) {
        let _ = tx.send(match error {
            Some(e) => Err(e),
            None => Ok((entries, next)),
        });
    }
}

pub(super) fn failed(inner: &Inner, fetch: u32, error: FileError) {
    let slot = inner.remote.lock().unwrap().slots.remove(&fetch);
    if let Some(s) = slot {
        s.failed.send_replace(Some(error));
        let _ = s.tx.try_send(Delivery::Error(error));
    }
}

pub(super) fn close(inner: &Inner) {
    let mut r = inner.remote.lock().unwrap();
    r.lists.clear();
    for (_, s) in r.slots.drain() {
        s.failed.send_replace(Some(FileError::Closed));
        let _ = s.tx.try_send(Delivery::Error(FileError::Closed));
    }
    r.permits.close();
}

struct ListGuard<'a>(&'a Inner, u32);

impl Drop for ListGuard<'_> {
    fn drop(&mut self) {
        self.0.remote.lock().unwrap().lists.remove(&self.1);
    }
}

impl RemoteOffer {
    pub(super) fn detached(inner: Arc<Inner>, clip: u32) -> Self {
        Self { inner, clip, items: Arc::default(), image_size: None }
    }
    pub fn clip(&self) -> u32 {
        self.clip
    }

    pub fn key(&self) -> u64 {
        (self.inner.id << 32) | u64::from(self.clip)
    }

    pub fn items(&self) -> &[FileEntry] {
        &self.items
    }

    /// 图片公告才自动读取；即使是名叫 clipboard.png 的普通文件也必须等用户粘贴。
    pub(crate) fn is_image(&self) -> bool { self.image_size.is_some() }

    pub fn image(&self) -> Option<RemoteFile> {
        let size = self.image_size?;
        let [file] = self.items() else { return None };
        Some(self.open_inner(file.path.clone(), size, None, true))
    }

    pub fn is_current(&self) -> bool {
        let r = self.inner.remote.lock().unwrap();
        !r.cleared && r.offers.back() == Some(&self.clip) && !self.inner.is_closed()
    }

    pub async fn wait_stale(&self) {
        let mut rx = self.inner.remote_rev.subscribe();
        while self.is_current() {
            if rx.changed().await.is_err() {
                return;
            }
        }
    }

    pub fn runtime(&self) -> &tokio::runtime::Handle {
        &self.inner.rt
    }

    pub fn ready(&self) {
        self.inner.send(FileMsg::Ready { clip: self.clip });
    }

    pub async fn list(
        &self,
        path: &[String],
        recursive: bool,
    ) -> Result<Vec<FileEntry>, FileError> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor = 0;
        loop {
            let (entries, next) = self.page(path, recursive, cursor).await?;
            for entry in entries {
                if !valid_path(&entry.path)
                    || (!recursive && entry.path.len() != 1)
                    || !seen.insert(entry.path.clone())
                {
                    return Err(FileError::Invalid);
                }
                out.push(entry);
                if out.len() > MAX_TREE {
                    return Err(FileError::TooMany);
                }
            }
            match next {
                Some(n) if n > cursor => cursor = n,
                Some(_) => return Err(FileError::TooMany),
                None => return Ok(out),
            }
        }
    }

    pub fn list_blocking(
        &self,
        path: &[String],
        recursive: bool,
    ) -> Result<Vec<FileEntry>, FileError> {
        self.inner.rt.block_on(self.list(path, recursive))
    }

    async fn page(&self, path: &[String], recursive: bool, cursor: u32) -> Page {
        if self.inner.is_closed() {
            return Err(FileError::Closed);
        }
        let (tx, rx) = oneshot::channel();
        let req = {
            let mut r = self.inner.remote.lock().unwrap();
            r.next_req = r.next_req.wrapping_add(1);
            let req = r.next_req;
            r.lists.insert(req, tx);
            req
        };
        let _guard = ListGuard(&self.inner, req);
        self.inner.send(FileMsg::List {
            req,
            clip: self.clip,
            path: path.to_vec(),
            recursive,
            cursor,
        });
        match tokio::time::timeout(LIST_TIMEOUT, rx).await {
            Ok(Ok(page)) => page,
            Ok(Err(_)) | Err(_) => Err(FileError::Closed),
        }
    }

    pub fn open(&self, path: Vec<String>, size: u64, mtime: Option<u64>) -> RemoteFile {
        self.open_inner(path, size, mtime, false)
    }

    fn open_inner(
        &self,
        path: Vec<String>,
        size: u64,
        mtime: Option<u64>,
        is_image: bool,
    ) -> RemoteFile {
        RemoteFile {
            inner: self.inner.clone(),
            clip: self.clip,
            path,
            size,
            mtime,
            pos: 0,
            active: None,
            retries: 0,
            is_image,
        }
    }
}

pub struct RemoteFile {
    inner: Arc<Inner>,
    clip: u32,
    path: Vec<String>,
    size: u64,
    mtime: Option<u64>,
    pos: u64,
    active: Option<Active>,
    retries: u8,
    is_image: bool,
}

struct Active {
    fetch: u32,
    rx: mpsc::Receiver<Delivery>,
    failed: watch::Receiver<Option<FileError>>,
    at: u64,
    buf: Bytes,
    granted: u64,
    _permit: OwnedSemaphorePermit,
}

impl RemoteFile {
    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn name(&self) -> &str {
        self.path.last().map_or("", String::as_str)
    }

    pub fn position(&self) -> u64 {
        self.pos
    }

    pub fn seek(&mut self, pos: u64) {
        self.pos = pos.min(self.size);
    }

    pub async fn read(&mut self, out: &mut [u8]) -> Result<usize, FileError> {
        if out.is_empty() || self.pos >= self.size {
            return Ok(0);
        }
        loop {
            if self.active.as_ref().is_some_and(|a| a.at != self.pos) {
                self.cancel();
            }
            if self.active.is_none() {
                self.start().await?;
            }
            let a = self.active.as_mut().expect("started above");
            let failed = *a.failed.borrow();
            if let Some(err) = failed {
                self.cancel();
                self.handle_read_error(err).await?;
                continue;
            }
            if !a.buf.is_empty() {
                let n = out.len().min(a.buf.len());
                out[..n].copy_from_slice(&a.buf[..n]);
                let _ = a.buf.split_to(n);
                a.at += n as u64;
                self.pos += n as u64;
                self.retries = 0;
                if self.pos >= self.size {
                    let done = self.active.take().expect("reading from it");
                    self.inner.remote.lock().unwrap().slots.remove(&done.fetch);
                    return Ok(n);
                }
                let a = self.active.as_mut().expect("reading from it");
                if a.granted < self.size && a.granted.saturating_sub(a.at) < WINDOW / 2 {
                    a.granted = a.at.saturating_add(WINDOW).min(self.size);
                    self.inner.send(FileMsg::Credit {
                        fetch: a.fetch,
                        until: a.granted,
                    });
                }
                return Ok(n);
            }
            let mut watch_failed = true;
            let error = loop {
                tokio::select! {
                    msg = tokio::time::timeout(STREAM_TIMEOUT, a.rx.recv()) => match msg {
                        Ok(Some(Delivery::Data(b))) => {
                            a.buf = b;
                            break None;
                        }
                        Ok(Some(Delivery::End)) | Ok(None) => break Some(FileError::Closed),
                        Ok(Some(Delivery::Error(e))) => break Some(e),
                        Err(_) => break Some(FileError::Closed),
                    },
                    res = a.failed.wait_for(Option::is_some), if watch_failed => match res {
                        Ok(v) => {
                            if let Some(err) = *v {
                                break Some(err);
                            }
                        }
                        Err(_) => watch_failed = false,
                    },
                }
            };
            let Some(error) = error else {
                continue;
            };
            self.cancel();
            self.handle_read_error(error).await?;
        }
    }

    async fn handle_read_error(&mut self, error: FileError) -> Result<(), FileError> {
        let retry = matches!(error, FileError::Closed | FileError::Busy)
            && self.retries < RETRIES
            && !self.inner.is_closed();
        if !retry {
            debug!(
                name = self.name(),
                ?error,
                "reading a clipboard file failed"
            );
            if !(self.is_image && matches!(error, FileError::Expired | FileError::Closed)) {
                self.inner.notice(self.name(), error);
            }
            return Err(error);
        }
        self.retries += 1;
        tokio::time::sleep(Duration::from_millis(300 * u64::from(self.retries))).await;
        Ok(())
    }

    pub fn read_blocking(&mut self, out: &mut [u8]) -> Result<usize, FileError> {
        let rt = self.inner.rt.clone();
        rt.block_on(self.read(out))
    }

    async fn start(&mut self) -> Result<(), FileError> {
        let permits = self.inner.remote.lock().unwrap().permits.clone();
        let permit = permits
            .acquire_owned()
            .await
            .map_err(|_| FileError::Closed)?;
        if self.inner.is_closed() {
            return Err(FileError::Closed);
        }
        let (tx, rx) = mpsc::channel((WINDOW as usize).div_ceil(airhand_proto::files::CHUNK) + 4);
        let (failed_tx, failed_rx) = watch::channel(None);
        let until = self.pos.saturating_add(WINDOW).min(self.size);
        let fetch = {
            let mut r = self.inner.remote.lock().unwrap();
            r.next_fetch = r.next_fetch.wrapping_add(1).max(1);
            let fetch = r.next_fetch;
            r.slots.insert(
                fetch,
                Slot {
                    opener: Some(self.inner.keys.opener(fetch)),
                    tx,
                    failed: failed_tx,
                    expected: self.size - self.pos,
                },
            );
            fetch
        };
        self.inner.send(FileMsg::Fetch {
            fetch,
            clip: self.clip,
            path: self.path.clone(),
            offset: self.pos,
            size: self.size,
            mtime: self.mtime,
            until,
        });
        self.active = Some(Active {
            fetch,
            rx,
            failed: failed_rx,
            at: self.pos,
            buf: Bytes::new(),
            granted: until,
            _permit: permit,
        });
        Ok(())
    }

    fn cancel(&mut self) {
        let Some(a) = self.active.take() else { return };
        let had = self.inner.remote.lock().unwrap().slots.remove(&a.fetch);
        if had.is_some() || a.at < self.size {
            self.inner.send(FileMsg::Cancel { fetch: a.fetch });
        }
    }
}

impl Drop for RemoteFile {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub(super) async fn accept(inner: Arc<Inner>, mut files: LaneStreams) {
    let mut tasks = JoinSet::new();
    let max_tasks = MAX_FETCHES * 2;
    loop {
        tokio::select! {
            s = files.recv() => match s {
                Some(s) => {
                    if tasks.len() >= max_tasks {
                        stop(s.recv, reset::CANCELLED);
                        continue;
                    }
                    tasks.spawn(receive(inner.clone(), s.recv));
                }
                None => break,
            },
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
        }
    }
}

fn stop(mut recv: RecvStream, code: u32) {
    let _ = recv.stop(VarInt::from_u32(code));
}

async fn receive(inner: Arc<Inner>, mut recv: RecvStream) {
    let mut id = [0u8; 4];
    if tokio::time::timeout(STREAM_TIMEOUT, recv.read_exact(&mut id))
        .await
        .map_or(true, |r| r.is_err())
    {
        return stop(recv, reset::CANCELLED);
    }
    let fetch = u32::from_le_bytes(id);
    let slot = {
        let mut r = inner.remote.lock().unwrap();
        r.slots.get_mut(&fetch).and_then(|s| {
            let opener = s.opener.take()?;
            Some((opener, s.tx.clone(), s.expected))
        })
    };
    let Some((mut opener, tx, expected)) = slot else {
        return stop(recv, reset::CANCELLED);
    };
    let max = SessionLane::File.max_frame_size();
    let mut got = 0u64;
    let outcome = loop {
        let pkt = tokio::time::timeout(STREAM_TIMEOUT, read_packet(&mut recv, max)).await;
        match pkt {
            Ok(Ok(Some(mut frame))) => {
                if opener.open(&mut frame).is_err() {
                    debug!(fetch, "a clipboard file frame failed authentication");
                    break Delivery::Error(FileError::Io);
                }
                if frame.len() as u64 > expected.saturating_sub(got) {
                    break Delivery::Error(FileError::Io);
                }
                got += frame.len() as u64;
                if tx.send(Delivery::Data(Bytes::from(frame))).await.is_err() {
                    return stop(recv, reset::CANCELLED);
                }
            }
            Ok(Ok(None)) if got == expected => break Delivery::End,
            Ok(Ok(None)) => break Delivery::Error(FileError::Io),
            Ok(Err(WireError::Io(e))) => break Delivery::Error(stream_error(e)),
            Ok(Err(_)) => break Delivery::Error(FileError::Io),
            Err(_) => break Delivery::Error(FileError::Closed),
        }
    };
    if !matches!(outcome, Delivery::End) {
        stop(recv, reset::CANCELLED);
    }
    inner.remote.lock().unwrap().slots.remove(&fetch);
    let _ = tx.send(outcome).await;
}

fn stream_error(e: std::io::Error) -> FileError {
    let code = e
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<ReadError>())
        .and_then(|r| match r {
            ReadError::Reset(c) => Some(c.into_inner()),
            _ => None,
        });
    match code {
        Some(c) if c == u64::from(reset::RELAY_LIMIT) => FileError::TooLarge,
        Some(c) if c == u64::from(reset::SOURCE) => FileError::Io,
        _ => FileError::Closed,
    }
}
