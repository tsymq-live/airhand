//! Session-bound disk operations. Neither endpoint uses the system clipboard.
use super::{Files, Provider, RemoteOffer, serve};
use airhand_proto::files::FileMsg;
use airhand_proto::files::{DiskOp, DiskReply, FileEntry, FileError as E, FileKind, valid_path};
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, AtomicU32, Ordering},
};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

pub trait Destination: Send {
    fn write(&mut self, bytes: &[u8]) -> Result<(), E>;
    fn commit(self: Box<Self>) -> Result<(), E>;
}

pub trait Disk: Send + Sync {
    fn allowed(&self) -> bool;
    fn list(&self, path: &[String]) -> Result<Vec<FileEntry>, E>;
    fn mkdir(&self, path: &[String]) -> Result<(), E>;
    fn remove(&self, path: &[String], expected: &FileEntry) -> Result<(), E>;
    fn source(&self, path: &[String], expected: &FileEntry) -> Result<Arc<dyn Provider>, E>;
    fn create(&self, path: &[String]) -> Result<Box<dyn Destination>, E>;
}

struct Job {
    status: DiskReply,
    paused: bool,
    cancelled: bool,
    touched: Instant,
}

#[derive(Default)]
pub(super) struct State {
    mount: OnceLock<(Arc<dyn Disk>, bool)>,
    next: AtomicU32,
    waiting: Mutex<HashMap<u32, oneshot::Sender<DiskReply>>>,
    busy: AtomicBool,
    job: Mutex<Option<Arc<Mutex<Job>>>>,
}

impl State {
    pub(super) fn reply(&self, req: u32, reply: DiskReply) {
        if let Some(tx) = self.waiting.lock().unwrap().remove(&req) {
            let _ = tx.send(reply);
        }
    }
    pub(super) fn close(&self) {
        self.waiting.lock().unwrap().clear();
        if let Some(job) = self.job.lock().unwrap().take() {
            job.lock().unwrap().cancelled = true;
        }
    }
}

#[cfg(feature = "console")]
pub(crate) struct ForwardFile {
    pub(crate) source: RemoteOffer,
    pub(crate) entry: FileEntry,
}

#[cfg(feature = "console")]
impl Provider for ForwardFile {
    fn items(&self) -> Vec<FileEntry> { vec![self.entry.clone()] }
    fn read_dir(&self, _: &[String]) -> Result<Vec<FileEntry>, E> { Err(E::Denied) }
    fn open(&self, path: &[String], offset: u64) -> Result<(Box<dyn std::io::Read + Send>, FileEntry), E> {
        if path != self.entry.path || offset > self.entry.size { return Err(E::Invalid); }
        struct Reader(super::RemoteFile);
        impl std::io::Read for Reader {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                self.0.read_blocking(out).map_err(|_| std::io::Error::other("source file unavailable"))
            }
        }
        let mut file = self.source.open(path.to_vec(), self.entry.size, self.entry.mtime);
        file.seek(offset);
        Ok((Box::new(Reader(file)), self.entry.clone()))
    }
}

impl Files {
    #[cfg(feature = "console")]
    pub(crate) fn prepare_forward(&self, source: &Files, clip: u32, entry: FileEntry) -> Result<u32, E> {
        if Arc::ptr_eq(&self.0, &source.0) || clip == 0 || source.0.is_closed()
            || !matches!(source.0.disk.mount.get(), Some((_, false)))
            || entry.kind != FileKind::File || entry.path.len() != 1 || !valid_path(&entry.path) {
            return Err(E::Denied);
        }
        self.prepare_picked(Arc::new(ForwardFile {
            source: RemoteOffer::detached(source.0.clone(), clip), entry,
        }))
    }

    pub fn mount_disk(&self, disk: Arc<dyn Disk>, host: bool) {
        let _ = self.0.disk.mount.set((disk, host));
    }

    #[cfg(feature="console")]
    pub(crate) fn prepare_picked(&self, provider: Arc<dyn Provider>) -> Result<u32,E> {
        if !matches!(self.0.disk.mount.get(),Some((_,false))) || self.0.is_closed() {
            return Err(E::Denied);
        }
        Ok(serve::prepare(&self.0,provider))
    }

    pub async fn disk_call(&self, remote: bool, action: DiskOp) -> Result<DiskReply, E> {
        let state = &self.0.disk;
        if self.0.is_closed() || !matches!(state.mount.get(), Some((_, false))) {
            return Err(E::Denied);
        }
        if !remote {
            return self.run_disk(action).await;
        }
        let (tx, rx) = oneshot::channel();
        let req = state.next.fetch_add(1, Ordering::Relaxed);
        state.waiting.lock().unwrap().insert(req, tx);
        self.0.send(FileMsg::Disk { req, action });
        let result = tokio::time::timeout(Duration::from_secs(15), rx).await;
        state.waiting.lock().unwrap().remove(&req);
        match result {
            Ok(Ok(r)) => Ok(r),
            _ => Err(E::Closed),
        }
    }

    pub(super) fn handle_disk(&self, req: u32, action: DiskOp) {
        let state = &self.0.disk;
        let error = if !matches!(state.mount.get(), Some((_, true))) {
            Some(E::Denied)
        } else if state.busy.swap(true, Ordering::AcqRel) {
            Some(E::Busy)
        } else {
            None
        };
        if error.is_some() {
            self.0.send(FileMsg::DiskResult {
                req,
                reply: DiskReply {
                    error,
                    ..Default::default()
                },
            });
            return;
        }
        let files = self.clone();
        self.0.rt.spawn(async move {
            let reply = files.run_disk(action).await.unwrap_or_else(|e| DiskReply {
                error: Some(e),
                ..Default::default()
            });
            files.0.disk.busy.store(false, Ordering::Release);
            files.0.send(FileMsg::DiskResult { req, reply });
        });
    }

    async fn run_disk(&self, action: DiskOp) -> Result<DiskReply, E> {
        let files = self.clone();
        tokio::task::spawn_blocking(move || files.execute_disk(action))
            .await
            .map_err(|_| E::Io)?
    }

    fn execute_disk(&self, action: DiskOp) -> Result<DiskReply, E> {
        let state = &self.0.disk;
        let (disk, _) = state.mount.get().ok_or(E::Denied)?;
        if self.0.is_closed() || !disk.allowed() {
            return Err(E::Denied);
        }
        let mut reply = DiskReply::default();
        match action {
            DiskOp::List { path } => {
                reply.entries = disk.list(&path)?;
                if reply
                    .entries
                    .iter()
                    .map(|e| 64 + e.name().len())
                    .sum::<usize>()
                    > 1024 * 1024
                {
                    return Err(E::TooMany);
                }
            }
            DiskOp::Mkdir { path } => disk.mkdir(&path)?,
            DiskOp::Remove { path, expected } => disk.remove(&path, &expected)?,
            DiskOp::Prepare { path, expected } => {
                let source = disk.source(&path, &expected)?;
                reply.clip = serve::prepare(&self.0, source);
            }
            DiskOp::Release { clip } => serve::release(&self.0, clip),
            DiskOp::Receive { path, entry, clip } => {
                if !valid_path(&path)
                    || entry.kind != FileKind::File
                    || entry.path.len() != 1
                    || path.last() != entry.path.first()
                    || clip == 0
                {
                    return Err(E::Invalid);
                }
                let mut slot = state.job.lock().unwrap();
                if slot
                    .as_ref()
                    .is_some_and(|old| !old.lock().unwrap().status.finished)
                {
                    return Err(E::Busy);
                }
                let mut sink = disk.create(&path)?;
                reply.clip = clip;
                let job = Arc::new(Mutex::new(Job {
                    status: reply.clone(),
                    paused: false,
                    cancelled: false,
                    touched: Instant::now(),
                }));
                *slot = Some(job.clone());
                let inner = self.0.clone();
                let disk = disk.clone();
                self.0.rt.spawn_blocking(move || {
                    let mut file = RemoteOffer::detached(inner.clone(), clip).open(
                        entry.path,
                        entry.size,
                        entry.mtime,
                    );
                    let mut buf = vec![0u8; 256 * 1024];
                    let result = (|| {
                        let mut done = 0;
                        loop {
                            let mut j = job.lock().unwrap();
                            if j.cancelled
                                || inner.is_closed()
                                || !disk.allowed()
                                || j.touched.elapsed() > Duration::from_secs(90)
                            {
                                return Err(E::Closed);
                            }
                            if j.paused {
                                drop(j);
                                std::thread::sleep(Duration::from_millis(100));
                                continue;
                            }
                            if done == entry.size {
                                sink.commit()?;
                                j.status.finished = true;
                                return Ok(());
                            }
                            drop(j);
                            let n = file.read_blocking(&mut buf)?;
                            if n == 0 || n as u64 > entry.size - done {
                                return Err(E::Changed);
                            }
                            sink.write(&buf[..n])?;
                            done += n as u64;
                            job.lock().unwrap().status.bytes = done;
                        }
                    })();
                    if let Err(error) = result {
                        let mut j = job.lock().unwrap();
                        j.status.error = Some(error);
                        j.status.finished = true;
                    }
                });
            }
            DiskOp::Status { clip } | DiskOp::Cancel { clip } | DiskOp::Pause { clip, .. } => {
                let slot = state.job.lock().unwrap();
                let mut j = slot.as_ref().ok_or(E::Expired)?.lock().unwrap();
                if j.status.clip != clip {
                    return Err(E::Expired);
                }
                j.touched = Instant::now();
                match action {
                    DiskOp::Cancel { .. } => j.cancelled = true,
                    DiskOp::Pause { paused, .. } => j.paused = paused,
                    _ => {}
                }
                reply = j.status.clone();
            }
        }
        Ok(reply)
    }
}
