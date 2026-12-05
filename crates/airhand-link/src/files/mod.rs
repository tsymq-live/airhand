mod fetch;
mod local;
mod serve;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_proto::files::{FileEntry, FileError, FileMsg};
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileNotice {
    pub name: String,
    pub error: FileError,
}

#[derive(Clone)]
pub struct Files(Arc<Inner>);

pub(crate) struct Inner {
    id: u64,
    session_id: u64,
    paths: Paths,
    keys: FileKeys,
    limit: Option<u64>,
    peer: Box<dyn Peer>,
    rt: tokio::runtime::Handle,
    local: Mutex<serve::Local>,
    remote: Mutex<fetch::Remote>,
    pending: watch::Sender<Option<u32>>,
    notices: Mutex<Option<mpsc::UnboundedSender<FileNotice>>>,
    closed: watch::Sender<bool>,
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
        let inner = Arc::new(Inner {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            session_id,
            paths,
            keys,
            limit,
            peer: Box::new(peer),
            rt: tokio::runtime::Handle::current(),
            local: Mutex::default(),
            remote: Mutex::default(),
            pending: watch::Sender::new(None),
            notices: Mutex::default(),
            closed: watch::Sender::new(false),
        });
        let task = OwnedTask(tokio::spawn(fetch::accept(inner.clone(), files)));
        (Self(inner), task)
    }

    pub fn notices(&self) -> mpsc::UnboundedReceiver<FileNotice> {
        let (tx, rx) = mpsc::unbounded_channel();
        *self.0.notices.lock().unwrap() = Some(tx);
        rx
    }

    pub fn offer(&self, provider: Arc<dyn Provider>) -> Option<u32> {
        serve::offer(&self.0, provider)
    }

    pub fn withdraw(&self) {
        serve::withdraw(&self.0);
    }

    pub async fn await_ready(&self, wait: Duration) -> bool {
        let mut rx = self.0.pending.subscribe();
        tokio::time::timeout(wait, rx.wait_for(Option::is_none))
            .await
            .is_ok()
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
            FileMsg::Offer { clip, items } => return Some(fetch::offered(&self.0, clip, items)),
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
        serve::close(&self.0);
        fetch::close(&self.0);
        self.0.pending.send_replace(None);
        self.0.peer.close();
    }
}

impl Inner {
    fn send(self: &Arc<Self>, msg: FileMsg) {
        if self.peer.send(msg.clone()) {
            return;
        }
        let inner = Arc::downgrade(self);
        self.rt.spawn(async move {
            for _ in 0..200 {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let Some(inner) = inner.upgrade() else { return };
                if *inner.closed.borrow() {
                    return;
                }
                if inner.peer.send(msg.clone()) {
                    return;
                }
            }
            debug!("couldn't send a file message: the session's queue stayed full");
        });
    }

    fn notice(&self, name: &str, error: FileError) {
        if let Some(tx) = &*self.notices.lock().unwrap() {
            let _ = tx.send(FileNotice {
                name: name.to_string(),
                error,
            });
        }
    }

    fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }
}

#[cfg(test)]
mod tests;
