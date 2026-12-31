pub mod disk;
#[cfg(feature = "console")]
pub(crate) mod forward;
mod fetch;
mod image;
mod local;
mod serve;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_proto::files::{FileEntry, FileError, FileKind, FileMsg};
use tokio::sync::{mpsc, watch};
use tracing::debug;

use crate::lanes::LaneStreams;
use crate::paths::Paths;
use crate::secure::FileKeys;
use crate::tasks::OwnedTask;

pub use airhand_proto::files::{MAX_FETCHES, MAX_SERVING, WINDOW};
pub use fetch::{RemoteFile, RemoteOffer};
pub use local::LocalFs;

pub trait Peer: Send + Sync + 'static {
    fn send(&self, msg: FileMsg) -> bool;

    fn close(&self) {}
}

pub trait Provider: Send + Sync + 'static {
    fn items(&self) -> Vec<FileEntry>;

    fn read_dir(&self, path: &[String]) -> Result<Vec<FileEntry>, FileError>;

    fn open(
        &self,
        path: &[String],
        offset: u64,
    ) -> Result<(Box<dyn std::io::Read + Send>, FileEntry), FileError>;
}

/// 只有目录公告能授权访问子路径；访问公告项本身时，类型也必须和公告时一致。
fn matches_offered_root(item: &FileEntry, path: &[String], kind: FileKind) -> bool {
    let [name] = item.path.as_slice() else {
        return false;
    };
    let root_kind = if path.len() == 1 { kind } else { FileKind::Dir };
    path.first() == Some(name) && item.kind == root_kind
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileNotice {
    pub name: String,
    pub error: FileError,
}

#[derive(Clone)]
pub struct Files(Arc<Inner>);

const MAX_OUTBOUND_QUEUE: usize = 256;

pub(crate) struct Inner {
    id: u64,
    session_id: u64,
    paths: Paths,
    keys: FileKeys,
    limit: Option<u64>,
    peer: Box<dyn Peer>,
    rt: tokio::runtime::Handle,
    disk: disk::State,
    local: Mutex<serve::Local>,
    remote: Mutex<fetch::Remote>,
    remote_rev: watch::Sender<u64>,
    pending: watch::Sender<Option<u32>>,
    notices: Mutex<Option<mpsc::UnboundedSender<FileNotice>>>,
    closed: watch::Sender<bool>,
    outbound: Mutex<std::collections::VecDeque<FileMsg>>,
    outbound_wake: Arc<tokio::sync::Notify>,
    sender_task: Mutex<Option<OwnedTask<()>>>,
}

impl Files {
    pub fn start(
        session_id: u64,
        paths: Paths,
        keys: FileKeys,
        limit: Option<u64>,
        peer: impl Peer,
        files: LaneStreams,
    ) -> (Self, OwnedTask<()>) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let wake = Arc::new(tokio::sync::Notify::new());
        let inner = Arc::new(Inner {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            session_id,
            paths,
            keys,
            limit,
            peer: Box::new(peer),
            rt: tokio::runtime::Handle::current(),
            disk: disk::State::default(),
            local: Mutex::default(),
            remote: Mutex::default(),
            remote_rev: watch::Sender::new(0),
            pending: watch::Sender::new(None),
            notices: Mutex::default(),
            closed: watch::Sender::new(false),
            outbound: Mutex::default(),
            outbound_wake: wake.clone(),
            sender_task: Mutex::default(),
        });
        let sender = OwnedTask(tokio::spawn(send_loop(Arc::downgrade(&inner), wake)));
        *inner.sender_task.lock().unwrap() = Some(sender);
        let task = OwnedTask(tokio::spawn(fetch::accept(inner.clone(), files)));
        (Self(inner), task)
    }

    pub fn notices(&self) -> mpsc::UnboundedReceiver<FileNotice> {
        let (tx, rx) = mpsc::unbounded_channel();
        *self.0.notices.lock().unwrap() = Some(tx);
        rx
    }

    pub fn offer(&self, provider: Arc<dyn Provider>) -> Option<u32> {
        serve::offer(&self.0, provider, false)
    }

    pub fn offer_image(&self, png: bytes::Bytes) -> Option<u32> {
        let image = image::Png::new(png)?;
        serve::offer(&self.0, Arc::new(image), true)
    }

    pub fn withdraw(&self) {
        serve::withdraw(&self.0);
    }

    pub async fn await_ready(&self, wait: Duration) -> bool {
        let mut rx = self.0.pending.subscribe();
        let expected = *rx.borrow();
        if expected.is_none() {
            return true;
        }
        if tokio::time::timeout(wait, rx.wait_for(Option::is_none))
            .await
            .is_ok()
        {
            return true;
        }
        self.0.pending.send_if_modified(|p| {
            let timed_out = *p == expected;
            if timed_out {
                *p = None;
            }
            timed_out
        });
        false
    }

    pub fn awaiting_ready(&self) -> bool {
        self.0.pending.borrow().is_some()
    }

    pub fn remote_cleared(&self) {
        fetch::cleared(&self.0);
    }

    pub fn handle(&self, msg: FileMsg) -> Option<RemoteOffer> {
        if *self.0.closed.borrow() {
            return None;
        }
        match msg {
            FileMsg::Disk { req, action } => self.handle_disk(req, action),
            FileMsg::DiskResult { req, reply } => self.0.disk.reply(req, reply),
            FileMsg::Offer { clip, items } => {
                return Some(fetch::offered(&self.0, clip, items));
            }
            FileMsg::ImageOffer { clip, size } => {
                return fetch::offered_image(&self.0, clip, size);
            }
            FileMsg::Ready { clip } => {
                self.0.pending.send_if_modified(|p| {
                    let done = *p == Some(clip);
                    if done {
                        *p = None;
                    }
                    done
                });
            }
            FileMsg::List {
                req,
                clip,
                path,
                recursive,
                cursor,
            } => serve::list(&self.0, req, clip, path, recursive, cursor),
            FileMsg::Listing {
                req,
                entries,
                next,
                error,
            } => fetch::listing(&self.0, req, entries, next, error),
            FileMsg::Fetch {
                fetch,
                clip,
                path,
                offset,
                size,
                mtime,
                until,
            } => serve::fetch(
                &self.0,
                serve::Request {
                    fetch,
                    clip,
                    path,
                    offset,
                    size,
                    mtime,
                    until,
                },
            ),
            FileMsg::Credit { fetch, until } => serve::credit(&self.0, fetch, until),
            FileMsg::Cancel { fetch } => serve::cancel(&self.0, fetch),
            FileMsg::Failed { fetch, error } => fetch::failed(&self.0, fetch, error),
        }
        None
    }

    pub fn close(&self) {
        self.0.closed.send_replace(true);
        self.0.bump_remote_rev();
        self.0.outbound.lock().unwrap().clear();
        self.0.outbound_wake.notify_one();
        self.0.sender_task.lock().unwrap().take();
        self.0.disk.close();
        serve::close(&self.0);
        fetch::close(&self.0);
        self.0.pending.send_replace(None);
        self.0.peer.close();
    }
}

async fn send_loop(weak: std::sync::Weak<Inner>, wake: Arc<tokio::sync::Notify>) {
    let mut attempts = 0usize;
    loop {
        let notified = wake.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        let sent_or_empty = {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            if inner.is_closed() {
                return;
            }
            let mut q = inner.outbound.lock().unwrap();
            let mut empty = false;
            loop {
                let Some(front) = q.front() else {
                    attempts = 0;
                    empty = true;
                    break;
                };
                if inner.peer.send(front.clone()) {
                    q.pop_front();
                    attempts = 0;
                    continue;
                }
                attempts += 1;
                if attempts >= 200 {
                    debug!("dropping file message after repeated send backpressure");
                    q.pop_front();
                    attempts = 0;
                    continue;
                }
                break;
            }
            empty
        };
        if sent_or_empty {
            notified.await;
        } else {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

impl Inner {
    fn send(self: &Arc<Self>, msg: FileMsg) {
        if self.is_closed() {
            return;
        }
        let mut q = self.outbound.lock().unwrap();
        if q.is_empty() && self.peer.send(msg.clone()) {
            return;
        }
        if q.len() < MAX_OUTBOUND_QUEUE {
            q.push_back(msg);
            drop(q);
            self.outbound_wake.notify_one();
        } else {
            debug!("couldn't enqueue a file message: outbound queue is full");
        }
    }

    fn notice(&self, name: &str, error: FileError) {
        if let Some(tx) = &*self.notices.lock().unwrap() {
            let _ = tx.send(FileNotice {
                name: name.to_string(),
                error,
            });
        }
    }

    fn bump_remote_rev(&self) {
        self.remote_rev.send_modify(|n| *n = n.wrapping_add(1));
    }

    fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }
}

#[cfg(test)]
mod tests;
