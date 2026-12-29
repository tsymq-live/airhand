use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use airhand_proto::SessionLane;
use airhand_proto::files::{
    CHUNK, FileEntry, FileError, FileKind, FileMsg, MAX_OFFER, MAX_SERVING, MAX_TREE, PAGE, reset,
    valid_path,
};
use airhand_proto::framing::PREFIX;
use airhand_proto::handshake::SEAL_OVERHEAD;
use bytes::Bytes;
use quinn::{SendStream, VarInt, WriteError};
use tokio::sync::{Semaphore, watch};
use tokio::task::AbortHandle;
use tracing::debug;

use super::{Inner, Provider, matches_offered_root};
use crate::lanes::open_lane;
use crate::secure::Sealer;

const KEEP_OFFERS: usize = 2;
const KEEP_TREES: usize = 8;
const MAX_CONCURRENT_LISTS: usize = 4;
const PAGE_BYTES: usize = 1 << 20;
const WRITE_TIMEOUT: Duration = Duration::from_secs(60);
const CREDIT_TIMEOUT: Duration = Duration::from_secs(60);

pub(super) struct Local {
    pub(super) transfer: Option<Arc<Offer>>,
    next_clip: u32,
    offers: VecDeque<Arc<Offer>>,
    last_fetch: Option<u32>,
    serving: HashMap<u32, Serving>,
    list_tasks: HashMap<u32, AbortHandle>,
    list_permits: Arc<Semaphore>,
}

impl Default for Local {
    fn default() -> Self {
        Self {
            transfer: None,
            next_clip: 0,
            offers: VecDeque::new(),
            last_fetch: None,
            serving: HashMap::new(),
            list_tasks: HashMap::new(),
            list_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_LISTS)),
        }
    }
}

pub(super) struct Offer {
    clip: u32,
    provider: Arc<dyn Provider>,
    items: Vec<FileEntry>,
    relay_ok: OnceLock<bool>,
    trees: Mutex<VecDeque<Tree>>,
}

type Tree = (Vec<String>, bool, Arc<Vec<FileEntry>>);

struct Serving {
    credit: watch::Sender<u64>,
    cancel: watch::Sender<bool>,
    task: AbortHandle,
}

pub(super) struct Request {
    pub fetch: u32,
    pub clip: u32,
    pub path: Vec<String>,
    pub offset: u64,
    pub size: u64,
    pub mtime: Option<u64>,
    pub until: u64,
}

pub(super) fn offer(inner: &Arc<Inner>, provider: Arc<dyn Provider>, png: bool) -> Option<u32> {
    let mut items = provider.items();
    items.truncate(MAX_OFFER);
    let budget = airhand_proto::MAX_BULK_MSG / 2;
    while !items.is_empty() && encoded_len(&items) > budget {
        items.truncate(items.len() * 3 / 4);
    }
    if items.is_empty() {
        return None;
    }
    let clip = {
        let mut l = inner.local.lock().unwrap();
        l.next_clip = l.next_clip.wrapping_add(1).max(1);
        let clip = l.next_clip;
        l.offers.push_back(Arc::new(Offer {
            clip,
            provider,
            items: items.clone(),
            relay_ok: OnceLock::new(),
            trees: Mutex::default(),
        }));
        while l.offers.len() > KEEP_OFFERS {
            l.offers.pop_front();
        }
        clip
    };
    debug!(clip, items = items.len(), "offering clipboard files");
    inner.pending.send_replace(Some(clip));
    let msg = if png {
        FileMsg::ImageOffer {
            clip,
            size: items[0].size,
        }
    } else {
        FileMsg::Offer { clip, items }
    };
    inner.send(msg);
    Some(clip)
}

pub(super) fn prepare(inner: &Inner, provider: Arc<dyn Provider>) -> u32 {
    let items = provider.items();
    let mut l = inner.local.lock().unwrap();
    l.next_clip = l.next_clip.wrapping_add(1).max(1);
    l.transfer = Some(Arc::new(Offer {
        clip: l.next_clip, provider, items, relay_ok: OnceLock::new(), trees: Mutex::default(),
    }));
    l.next_clip
}

pub(super) fn release(inner: &Inner, clip: u32) {
    let mut l = inner.local.lock().unwrap();
    if l.transfer.as_ref().is_some_and(|o| o.clip == clip) { l.transfer = None; }
}

fn encoded_len(items: &[FileEntry]) -> usize {
    items
        .iter()
        .map(|i| 24 + i.path.iter().map(String::len).sum::<usize>())
        .sum()
}

pub(super) fn withdraw(inner: &Arc<Inner>) {
    inner.pending.send_replace(None);
}

fn find_in_local(
    l: &Local,
    clip: u32,
    path: &[String],
    kind: FileKind,
) -> Result<Arc<Offer>, FileError> {
    if !valid_path(path) {
        return Err(FileError::Invalid);
    }
    let offer = l
        .offers
        .iter()
        .chain(l.transfer.iter())
        .find(|o| o.clip == clip)
        .ok_or(FileError::Expired)?;
    if !offer
        .items
        .iter()
        .any(|i| matches_offered_root(i, path, kind))
    {
        return Err(FileError::NotFound);
    }
    Ok(offer.clone())
}

pub(super) fn list(
    inner: &Arc<Inner>,
    req: u32,
    clip: u32,
    path: Vec<String>,
    recursive: bool,
    cursor: u32,
) {
    let (offer, permit) = {
        let l = inner.local.lock().unwrap();
        let offer = match find_in_local(&l, clip, &path, FileKind::Dir) {
            Ok(o) => o,
            Err(e) => return inner.send(listing_error(req, e)),
        };
        let Ok(permit) = l.list_permits.clone().try_acquire_owned() else {
            return inner.send(listing_error(req, FileError::Busy));
        };
        (offer, permit)
    };
    let inner_task = inner.clone();
    let task = inner.rt.spawn(async move {
        let _permit = permit;
        let tree = {
            let offer = offer.clone();
            tokio::task::spawn_blocking(move || offer.tree(&path, recursive))
                .await
                .unwrap_or(Err(FileError::Io))
        };
        let msg = match tree {
            Ok(all) => page(req, &all, cursor as usize),
            Err(e) => listing_error(req, e),
        };
        inner_task.send(msg);
        inner_task.local.lock().unwrap().list_tasks.remove(&req);
    });
    let mut l = inner.local.lock().unwrap();
    if inner.is_closed() {
        task.abort();
    } else if let Some(prev) = l.list_tasks.insert(req, task.abort_handle()) {
        prev.abort();
    }
}

fn listing_error(req: u32, error: FileError) -> FileMsg {
    FileMsg::Listing {
        req,
        entries: Vec::new(),
        next: None,
        error: Some(error),
    }
}

fn page(req: u32, all: &[FileEntry], cursor: usize) -> FileMsg {
    let rest = all.get(cursor..).unwrap_or_default();
    let mut bytes = 0;
    let n = rest
        .iter()
        .take(PAGE)
        .take_while(|e| {
            bytes += 32
                + e.path.iter().map(|p| p.len() + 2).sum::<usize>()
                + e.target.as_ref().map_or(0, String::len);
            bytes <= PAGE_BYTES
        })
        .count()
        .max(rest.len().min(1));
    let end = cursor + n;
    FileMsg::Listing {
        req,
        entries: rest[..n].to_vec(),
        next: (end < all.len()).then_some(end as u32),
        error: None,
    }
}

impl Offer {
    fn tree(&self, path: &[String], recursive: bool) -> Result<Arc<Vec<FileEntry>>, FileError> {
        let cached = self
            .trees
            .lock()
            .unwrap()
            .iter()
            .find(|(p, r, _)| p == path && *r == recursive)
            .map(|(_, _, t)| t.clone());
        if let Some(t) = cached {
            return Ok(t);
        }
        let all = if recursive {
            walk(&*self.provider, path, None)?.0
        } else {
            self.provider.read_dir(path)?
        };
        let all = Arc::new(all);
        let mut trees = self.trees.lock().unwrap();
        trees.push_back((path.to_vec(), recursive, all.clone()));
        while trees.len() > KEEP_TREES {
            trees.pop_front();
        }
        Ok(all)
    }

    fn within(&self, limit: u64) -> bool {
        *self.relay_ok.get_or_init(|| {
            let mut total = 0u64;
            for item in &self.items {
                total = total.saturating_add(item.size);
                if total > limit {
                    return false;
                }
                if item.kind == FileKind::Dir {
                    match walk(&*self.provider, &item.path, Some(limit - total)) {
                        Ok((_, size)) => total = total.saturating_add(size),
                        Err(_) => return false,
                    }
                    if total > limit {
                        return false;
                    }
                }
            }
            true
        })
    }
}

fn walk(
    provider: &dyn Provider,
    root: &[String],
    budget: Option<u64>,
) -> Result<(Vec<FileEntry>, u64), FileError> {
    let mut out = Vec::new();
    let mut total = 0u64;
    let mut dirs: VecDeque<Vec<String>> = VecDeque::from([Vec::new()]);
    while let Some(rel) = dirs.pop_front() {
        let mut full = root.to_vec();
        full.extend(rel.iter().cloned());
        for e in provider.read_dir(&full)? {
            let mut path = rel.clone();
            path.extend(e.path);
            if e.kind == FileKind::Dir {
                if path.len() + root.len() < airhand_proto::files::MAX_DEPTH {
                    dirs.push_back(path.clone());
                } else {
                    continue;
                }
            }
            total = total.saturating_add(e.size);
            out.push(FileEntry { path, ..e });
            if out.len() > MAX_TREE {
                return Err(FileError::TooMany);
            }
            if budget.is_some_and(|b| total > b) {
                return Ok((out, total));
            }
        }
    }
    Ok((out, total))
}

pub(super) fn fetch(inner: &Arc<Inner>, req: Request) {
    let fetch = req.fetch;
    let started = (|| {
        if !valid_path(&req.path) || req.offset > req.size || fetch == 0 {
            return Err(FileError::Invalid);
        }
        let mut l = inner.local.lock().unwrap();
        let offer = find_in_local(&l, req.clip, &req.path, FileKind::File)?;
        if l.last_fetch.is_some_and(|last| fetch <= last) {
            return Err(FileError::Invalid);
        }
        if l.serving.len() >= MAX_SERVING {
            return Err(FileError::Busy);
        }
        let sealer = inner.keys.sealer(fetch).map_err(|_| FileError::Invalid)?;
        l.last_fetch = Some(fetch);
        let (credit, credit_rx) = watch::channel(req.until);
        let (cancel, cancel_rx) = watch::channel(false);
        let task = inner.rt.spawn(serve_one(
            inner.clone(),
            offer,
            req,
            sealer,
            credit_rx,
            cancel_rx,
        ));
        l.serving.insert(
            fetch,
            Serving {
                credit,
                cancel,
                task: task.abort_handle(),
            },
        );
        Ok(())
    })();
    if let Err(error) = started {
        debug!(fetch, ?error, "refusing a file fetch");
        inner.send(FileMsg::Failed { fetch, error });
    }
}

#[cfg(test)]
pub(super) fn serving(inner: &Inner) -> usize {
    inner.local.lock().unwrap().serving.len()
}

pub(super) fn credit(inner: &Inner, fetch: u32, until: u64) {
    if let Some(s) = inner.local.lock().unwrap().serving.get(&fetch) {
        s.credit.send_if_modified(|u| {
            let more = until > *u;
            if more {
                *u = until;
            }
            more
        });
    }
}

pub(super) fn cancel(inner: &Inner, fetch: u32) {
    if let Some(s) = inner.local.lock().unwrap().serving.get(&fetch) {
        s.cancel.send_replace(true);
    }
}

pub(super) fn close(inner: &Inner) {
    let mut l = inner.local.lock().unwrap();
    for (_, s) in l.serving.drain() {
        s.cancel.send_replace(true);
        s.task.abort();
    }
    for (_, h) in l.list_tasks.drain() {
        h.abort();
    }
    l.list_permits.close();
    l.offers.clear();
    l.transfer = None;
}

#[derive(Debug)]
enum Stop {
    Cancelled,
    Failed(FileError),
    Stopped(VarInt),
    Broken,
}

impl From<FileError> for Stop {
    fn from(e: FileError) -> Self {
        Stop::Failed(e)
    }
}

async fn serve_one(
    inner: Arc<Inner>,
    offer: Arc<Offer>,
    req: Request,
    sealer: Sealer,
    mut credit: watch::Receiver<u64>,
    mut cancel: watch::Receiver<bool>,
) {
    let fetch = req.fetch;
    let name = req.path.last().cloned().unwrap_or_default();
    let mut stream: Option<SendStream> = None;
    let r = tokio::select! {
        r = send_file(&inner, &offer, &req, sealer, &mut credit, &mut stream) => r,
        _ = cancel.wait_for(|c| *c) => Err(Stop::Cancelled),
    };
    let code = |c: u32| VarInt::from_u32(c);
    match r {
        Ok(()) => debug!(fetch, "a clipboard file was sent"),
        Err(Stop::Cancelled) => {
            if let Some(s) = &mut stream {
                let _ = s.reset(code(reset::CANCELLED));
            }
        }
        Err(Stop::Failed(error)) => {
            debug!(fetch, ?error, "can't send a clipboard file");
            inner.send(FileMsg::Failed { fetch, error });
            if let Some(s) = &mut stream {
                let _ = s.reset(code(reset::SOURCE));
            }
            inner.notice(&name, error);
        }
        Err(Stop::Stopped(c)) if c == code(reset::RELAY_LIMIT) => {
            inner.send(FileMsg::Failed {
                fetch,
                error: FileError::TooLarge,
            });
            inner.notice(&name, FileError::TooLarge);
        }
        Err(Stop::Stopped(_) | Stop::Broken) => {
            if let Some(s) = &mut stream {
                let _ = s.reset(code(0));
            }
        }
    }
    inner.local.lock().unwrap().serving.remove(&fetch);
}

async fn send_file(
    inner: &Arc<Inner>,
    offer: &Arc<Offer>,
    req: &Request,
    mut sealer: Sealer,
    credit: &mut watch::Receiver<u64>,
    stream: &mut Option<SendStream>,
) -> Result<(), Stop> {
    let (mut reader, now) = {
        let provider = offer.provider.clone();
        let (path, offset) = (req.path.clone(), req.offset);
        tokio::task::spawn_blocking(move || provider.open(&path, offset))
            .await
            .map_err(|_| Stop::Failed(FileError::Io))??
    };
    if now.kind != FileKind::File {
        return Err(FileError::Invalid.into());
    }
    let mtime_changed = matches!((now.mtime, req.mtime), (Some(a), Some(b)) if a != b);
    if now.size != req.size || mtime_changed {
        return Err(FileError::Changed.into());
    }
    let conn = match inner.paths.direct() {
        Some(direct) => direct,
        None => {
            if let Some(limit) = inner.limit {
                let offer = offer.clone();
                let ok = tokio::task::spawn_blocking(move || offer.within(limit))
                    .await
                    .unwrap_or(false);
                if !ok {
                    return Err(FileError::TooLarge.into());
                }
            }
            inner.paths.relay().clone()
        }
    };
    let s = stream.insert(
        open_lane(&conn, inner.session_id, SessionLane::File)
            .await
            .map_err(|_| Stop::Broken)?,
    );
    write(s, Bytes::copy_from_slice(&req.fetch.to_le_bytes())).await?;
    let mut pos = req.offset;
    while pos < req.size {
        let until = tokio::select! {
            res = tokio::time::timeout(CREDIT_TIMEOUT, credit.wait_for(|u| *u > pos)) => {
                match res {
                    Ok(Ok(u)) => *u,
                    _ => return Err(Stop::Broken),
                }
            }
            stopped = s.stopped() => {
                return Err(match stopped {
                    Ok(Some(c)) => Stop::Stopped(c),
                    _ => Stop::Broken,
                });
            }
        };
        let n = (until - pos).min(CHUNK as u64).min(req.size - pos) as usize;
        let (r, frame) = tokio::task::spawn_blocking(move || {
            let mut frame = Vec::with_capacity(PREFIX + n + SEAL_OVERHEAD);
            frame.resize(PREFIX + n, 0);
            let r = reader.read_exact(&mut frame[PREFIX..]);
            (r.map(|()| reader), frame)
        })
        .await
        .map_err(|_| Stop::Failed(FileError::Io))?;
        reader = r.map_err(|e| {
            Stop::Failed(match e.kind() {
                std::io::ErrorKind::UnexpectedEof => FileError::Changed,
                std::io::ErrorKind::PermissionDenied => FileError::Denied,
                _ => FileError::Io,
            })
        })?;
        let mut frame = frame;
        sealer
            .seal_frame(&mut frame)
            .map_err(|_| Stop::Failed(FileError::Io))?;
        write(s, Bytes::from(frame)).await?;
        pos += n as u64;
    }
    s.finish().map_err(|_| Stop::Broken)?;
    Ok(())
}

async fn write(s: &mut SendStream, b: Bytes) -> Result<(), Stop> {
    match tokio::time::timeout(WRITE_TIMEOUT, s.write_chunk(b)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(WriteError::Stopped(c))) => Err(Stop::Stopped(c)),
        _ => Err(Stop::Broken),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &[&str], kind: FileKind, size: u64) -> FileEntry {
        FileEntry {
            path: path.iter().map(|s| s.to_string()).collect(),
            kind,
            size,
            mtime: None,
            target: None,
        }
    }

    #[test]
    fn pages_fit_and_continue() {
        let all: Vec<_> = (0..2500)
            .map(|i| entry(&["d", &format!("f{i}")], FileKind::File, 1))
            .collect();
        let FileMsg::Listing { entries, next, .. } = page(1, &all, 0) else {
            panic!()
        };
        assert_eq!((entries.len(), next), (PAGE, Some(PAGE as u32)));
        let FileMsg::Listing { entries, next, .. } = page(1, &all, 2000) else {
            panic!()
        };
        assert_eq!((entries.len(), next), (500, None));
        let long: Vec<_> = (0..10)
            .map(|i| entry(&[&"x".repeat(600_000), &i.to_string()], FileKind::File, 1))
            .collect();
        let FileMsg::Listing { entries, next, .. } = page(1, &long, 0) else {
            panic!()
        };
        assert_eq!((entries.len(), next), (1, Some(1)));
        let FileMsg::Listing { entries, next, .. } = page(1, &[], 0) else {
            panic!()
        };
        assert!(entries.is_empty() && next.is_none());
    }
}
