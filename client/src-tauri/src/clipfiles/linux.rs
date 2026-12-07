use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

use airhand_proto::files::{FileEntry, FileError, FileKind, link_stays_inside, valid_name};
use fuser::{
    BackgroundSession, FileAttr, FileType, Filesystem, MountOption, ReplyAttr, ReplyData,
    ReplyDirectory, ReplyEmpty, ReplyEntry, ReplyOpen, Request,
};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, SELECTION_NOTIFY_EVENT,
    SelectionNotifyEvent, WindowClass,
};
use x11rb::wrapper::ConnectionExt as _;

use super::{Source, SourceFile};

const TTL: Duration = Duration::from_secs(1);
const KEEP: usize = 4;
const ROOT: u64 = 1;
const MAX_NODES: usize = 100_000;
const MAX_HANDLES: usize = 256;
const MAX_READ_SIZE: usize = 1 << 20;
const READ_WORKERS: usize = 8;
const READ_QUEUE: usize = 64;

struct Node {
    key: u64,
    parent: u64,
    path: Vec<String>,
    kind: FileKind,
    size: u64,
    mtime: Option<u64>,
    target: Option<String>,
    children: Option<Vec<(String, u64)>>,
}

struct State {
    sources: Vec<(u64, Arc<dyn Source>)>,
    nodes: HashMap<u64, Node>,
    next_ino: u64,
    handles: HashMap<u64, Arc<Mutex<Box<dyn SourceFile>>>>,
    next_fh: u64,
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

impl State {
    fn new() -> Self {
        let mut nodes = HashMap::new();
        nodes.insert(
            ROOT,
            Node {
                key: 0,
                parent: ROOT,
                path: Vec::new(),
                kind: FileKind::Dir,
                size: 0,
                mtime: None,
                target: None,
                children: None,
            },
        );
        Self {
            sources: Vec::new(),
            nodes,
            next_ino: ROOT + 1,
            handles: HashMap::new(),
            next_fh: 0,
        }
    }

    fn node(&self, ino: u64) -> Option<&Node> {
        self.nodes.get(&ino)
    }

    fn add(&mut self, n: Node) -> Result<u64, i32> {
        if self.nodes.len() >= MAX_NODES {
            return Err(libc::ENOMEM);
        }
        let ino = self.next_ino;
        self.next_ino = self.next_ino.checked_add(1).ok_or(libc::ENOSPC)?;
        self.nodes.insert(ino, n);
        Ok(ino)
    }

    fn prune_key(&mut self, key: u64) {
        self.nodes.retain(|&ino, n| ino == ROOT || n.key != key);
        if let Some(root) = self.nodes.get_mut(&ROOT) {
            root.children = None;
        }
    }

    fn source(&self, key: u64) -> Option<Arc<dyn Source>> {
        self.sources
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, s)| s.clone())
    }
}

fn uid_gid() -> (u32, u32) {
    unsafe { (libc::getuid(), libc::getgid()) }
}

fn attr(ino: u64, n: &Node) -> FileAttr {
    let (uid, gid) = uid_gid();
    let mtime = n
        .mtime
        .map(|ms| UNIX_EPOCH + Duration::from_millis(ms))
        .unwrap_or(UNIX_EPOCH);
    let (kind, perm, size) = match n.kind {
        FileKind::Dir => (FileType::Directory, 0o555, 0),
        FileKind::Link => (
            FileType::Symlink,
            0o777,
            n.target.as_ref().map_or(0, |t| t.len() as u64),
        ),
        _ => (FileType::RegularFile, 0o444, n.size),
    };
    FileAttr {
        ino,
        size,
        blocks: size.div_ceil(512),
        atime: mtime,
        mtime,
        ctime: mtime,
        crtime: mtime,
        kind,
        perm,
        nlink: 1,
        uid,
        gid,
        rdev: 0,
        blksize: 4096,
        flags: 0,
    }
}

fn key_name(key: u64) -> String {
    format!("{key:x}")
}

struct ReadJob {
    file: Arc<Mutex<Box<dyn SourceFile>>>,
    offset: u64,
    len: usize,
    reply: ReplyData,
}

fn read_pool() -> &'static std::sync::mpsc::SyncSender<ReadJob> {
    static POOL: OnceLock<std::sync::mpsc::SyncSender<ReadJob>> = OnceLock::new();
    POOL.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<ReadJob>(READ_QUEUE);
        let rx = Arc::new(Mutex::new(rx));
        for idx in 0..READ_WORKERS {
            let rx = rx.clone();
            let _ = std::thread::Builder::new()
                .name(format!("airhand-fuse-read-{idx}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let rx = rx.lock().unwrap();
                            rx.recv()
                        };
                        let Ok(job) = job else { break };
                        let mut f = job.file.lock().unwrap();
                        f.seek(job.offset);
                        let mut buf = vec![0u8; job.len];
                        let mut got = 0;
                        let mut err = None;
                        while got < buf.len() {
                            match f.read(&mut buf[got..]) {
                                Ok(0) => break,
                                Ok(n) => got += n,
                                Err(e) => {
                                    err = Some(errno(e));
                                    break;
                                }
                            }
                        }
                        drop(f);
                        if let Some(e) = err {
                            job.reply.error(e);
                        } else {
                            job.reply.data(&buf[..got]);
                        }
                    }
                });
        }
        tx
    })
}

struct Fs(Arc<Mutex<State>>);

impl Fs {
    fn children(&self, ino: u64) -> Result<Vec<(String, u64)>, i32> {
        let (key, path, kind) = {
            let st = self.0.lock().unwrap();
            let n = st.node(ino).ok_or(libc::ENOENT)?;
            if let Some(c) = &n.children {
                return Ok(c.clone());
            }
            (n.key, n.path.clone(), n.kind)
        };
        if kind != FileKind::Dir {
            return Err(libc::ENOTDIR);
        }
        let entries: Vec<FileEntry> = if ino == ROOT {
            Vec::new()
        } else {
            let source = self.0.lock().unwrap().source(key).ok_or(libc::ENOENT)?;
            if path.is_empty() {
                source.items()
            } else {
                source.list(&path, false).map_err(errno)?
            }
        };
        let mut st = self.0.lock().unwrap();
        if ino == ROOT {
            if let Some(c) = st.node(ROOT).and_then(|n| n.children.as_ref()) {
                return Ok(c.clone());
            }
            let keys: Vec<u64> = st.sources.iter().map(|(k, _)| *k).collect();
            let mut out = Vec::new();
            let mut added = Vec::new();
            for key in keys {
                let existing = st
                    .nodes
                    .iter()
                    .find(|&(i, n)| *i != ROOT && n.key == key && n.path.is_empty())
                    .map(|(&i, _)| i);
                let child_ino = match existing {
                    Some(i) => i,
                    None => match st.add(Node {
                        key,
                        parent: ROOT,
                        path: Vec::new(),
                        kind: FileKind::Dir,
                        size: 0,
                        mtime: None,
                        target: None,
                        children: None,
                    }) {
                        Ok(i) => {
                            added.push(i);
                            i
                        }
                        Err(err) => {
                            for i in added {
                                st.nodes.remove(&i);
                            }
                            return Err(err);
                        }
                    },
                };
                out.push((key_name(key), child_ino));
            }
            if let Some(root) = st.nodes.get_mut(&ROOT) {
                root.children = Some(out.clone());
            }
            return Ok(out);
        }
        if !st.nodes.contains_key(&ino) {
            return Err(libc::ENOENT);
        }
        if let Some(c) = st.node(ino).and_then(|n| n.children.as_ref()) {
            return Ok(c.clone());
        }
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut added = Vec::new();
        for e in entries {
            let name = e.name().to_string();
            if !valid_name(&name) || !seen.insert(name.clone()) {
                continue;
            }
            if e.kind == FileKind::Link
                && !e
                    .target
                    .as_deref()
                    .is_some_and(|t| !path.is_empty() && link_stays_inside(&path, t))
            {
                continue;
            }
            if !matches!(e.kind, FileKind::File | FileKind::Dir | FileKind::Link) {
                continue;
            }
            let mut full = path.clone();
            full.push(name.clone());
            match st.add(Node {
                key,
                parent: ino,
                path: full,
                kind: e.kind,
                size: e.size,
                mtime: e.mtime,
                target: e.target,
                children: None,
            }) {
                Ok(child_ino) => {
                    added.push(child_ino);
                    out.push((name, child_ino));
                }
                Err(err) => {
                    for i in added {
                        st.nodes.remove(&i);
                    }
                    return Err(err);
                }
            }
        }
        if let Some(parent_node) = st.nodes.get_mut(&ino) {
            parent_node.children = Some(out.clone());
        }
        Ok(out)
    }
}

fn errno(e: FileError) -> i32 {
    match e {
        FileError::NotFound | FileError::Expired => libc::ENOENT,
        FileError::Denied => libc::EACCES,
        FileError::TooLarge => libc::EFBIG,
        FileError::Busy => libc::EBUSY,
        _ => libc::EIO,
    }
}

impl Filesystem for Fs {
    fn lookup(&mut self, _req: &Request<'_>, parent: u64, name: &OsStr, reply: ReplyEntry) {
        let Some(name) = name.to_str() else {
            return reply.error(libc::ENOENT);
        };
        match self.children(parent) {
            Ok(c) => match c.iter().find(|(n, _)| n == name) {
                Some((_, ino)) => {
                    let st = self.0.lock().unwrap();
                    match st.node(*ino) {
                        Some(n) => reply.entry(&TTL, &attr(*ino, n), 0),
                        None => reply.error(libc::ENOENT),
                    }
                }
                None => reply.error(libc::ENOENT),
            },
            Err(e) => reply.error(e),
        }
    }

    fn getattr(&mut self, _req: &Request<'_>, ino: u64, _fh: Option<u64>, reply: ReplyAttr) {
        let st = self.0.lock().unwrap();
        match st.node(ino) {
            Some(n) => reply.attr(&TTL, &attr(ino, n)),
            None => reply.error(libc::ENOENT),
        }
    }

    fn readlink(&mut self, _req: &Request<'_>, ino: u64, reply: ReplyData) {
        let st = self.0.lock().unwrap();
        match st.node(ino).and_then(|n| n.target.clone()) {
            Some(t) => reply.data(t.as_bytes()),
            None => reply.error(libc::EINVAL),
        }
    }

    fn readdir(
        &mut self,
        _req: &Request<'_>,
        ino: u64,
        _fh: u64,
        offset: i64,
        mut reply: ReplyDirectory,
    ) {
        if offset < 0 {
            return reply.error(libc::EINVAL);
        }
        let children = match self.children(ino) {
            Ok(c) => c,
            Err(e) => return reply.error(e),
        };
        let st = self.0.lock().unwrap();
        let parent_ino = st.node(ino).map_or(ROOT, |n| n.parent);
        let mut all = vec![(ino, FileType::Directory, ".".to_string())];
        all.push((parent_ino, FileType::Directory, "..".to_string()));
        for (name, child) in children {
            let kind = match st.node(child).map(|n| n.kind) {
                Some(FileKind::Dir) => FileType::Directory,
                Some(FileKind::Link) => FileType::Symlink,
                _ => FileType::RegularFile,
            };
            all.push((child, kind, name));
        }
        for (i, (child, kind, name)) in all.into_iter().enumerate().skip(offset as usize) {
            if reply.add(child, (i + 1) as i64, kind, name) {
                break;
            }
        }
        reply.ok();
    }

    fn open(&mut self, _req: &Request<'_>, ino: u64, flags: i32, reply: ReplyOpen) {
        if flags & libc::O_ACCMODE != libc::O_RDONLY {
            return reply.error(libc::EROFS);
        }
        let mut st = self.0.lock().unwrap();
        if st.handles.len() >= MAX_HANDLES {
            return reply.error(libc::EMFILE);
        }
        let Some(n) = st.node(ino) else {
            return reply.error(libc::ENOENT);
        };
        if n.kind != FileKind::File {
            return reply.error(libc::EISDIR);
        }
        let (key, path, size, mtime) = (n.key, n.path.clone(), n.size, n.mtime);
        let Some(source) = st.source(key) else {
            return reply.error(libc::ENOENT);
        };
        let file = source.open(path, size, mtime);
        st.next_fh += 1;
        let fh = st.next_fh;
        st.handles.insert(fh, Arc::new(Mutex::new(file)));
        reply.opened(fh, 0);
    }

    fn read(
        &mut self,
        _req: &Request<'_>,
        _ino: u64,
        fh: u64,
        offset: i64,
        size: u32,
        _flags: i32,
        _lock_owner: Option<u64>,
        reply: ReplyData,
    ) {
        let Ok(offset) = u64::try_from(offset) else {
            return reply.error(libc::EINVAL);
        };
        let Some(file) = self.0.lock().unwrap().handles.get(&fh).cloned() else {
            return reply.error(libc::EBADF);
        };
        let len = (size as usize).min(MAX_READ_SIZE);
        let job = ReadJob {
            file,
            offset,
            len,
            reply,
        };
        match read_pool().try_send(job) {
            Ok(()) => {}
            Err(std::sync::mpsc::TrySendError::Full(job)) => job.reply.error(libc::EBUSY),
            Err(std::sync::mpsc::TrySendError::Disconnected(job)) => job.reply.error(libc::EIO),
        }
    }

    fn release(
        &mut self,
        _req: &Request<'_>,
        _ino: u64,
        fh: u64,
        _flags: i32,
        _lock_owner: Option<u64>,
        _flush: bool,
        reply: ReplyEmpty,
    ) {
        self.0.lock().unwrap().handles.remove(&fh);
        reply.ok();
    }
}

struct Mounted {
    dir: PathBuf,
    state: Arc<Mutex<State>>,
    session: Mutex<Option<BackgroundSession>>,
}

static MOUNT: OnceLock<Option<Mounted>> = OnceLock::new();
static CLOSED: AtomicBool = AtomicBool::new(false);

fn base() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR")
        && !dir.is_empty()
        && Path::new(&dir).is_absolute()
    {
        return PathBuf::from(dir).join("airhand-plus-clip");
    }
    std::env::temp_dir().join(format!("airhand-plus-clip-{}", uid_gid().0))
}

fn ensure_owned_private_dir(path: &Path) -> std::io::Result<()> {
    let uid = uid_gid().0;
    let mut builder = std::fs::DirBuilder::new();
    builder.mode(0o700);
    match builder.create(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "path is not a real directory",
        ));
    }
    if meta.uid() != uid {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "directory is not owned by the current user",
        ));
    }
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn clean_stale(base: &Path) {
    let uid = uid_gid().0;
    let Ok(meta) = std::fs::symlink_metadata(base) else {
        return;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != uid {
        return;
    }
    let Ok(dirs) = std::fs::read_dir(base) else {
        return;
    };
    let self_pid = std::process::id();
    for d in dirs.flatten() {
        let path = d.path();
        let Ok(dmeta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if dmeta.file_type().is_symlink() || !dmeta.is_dir() || dmeta.uid() != uid {
            continue;
        }
        let Some(pid) = d
            .file_name()
            .to_str()
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == self_pid || Path::new(&format!("/proc/{pid}")).exists() {
            continue;
        }
        let _ = std::process::Command::new("fusermount3")
            .arg("-uz")
            .arg(&path)
            .status();
        let _ = std::fs::remove_dir(&path);
    }
    let _ = std::fs::remove_dir(base);
}

pub fn sweep_stale() {
    clean_stale(&base());
}

pub fn shutdown() {
    CLOSED.store(true, Ordering::SeqCst);
    if let Some(Some(m)) = MOUNT.get() {
        unmount(m);
    }
}

fn unmount(m: &Mounted) {
    let Some(session) = m.session.lock().unwrap().take() else {
        return;
    };
    drop(session);
    let _ = std::fs::remove_dir(&m.dir);
    if let Some(base) = m.dir.parent() {
        let _ = std::fs::remove_dir(base);
    }
    tracing::debug!("unmounted {}", m.dir.display());
}

fn mount() -> Option<&'static Mounted> {
    if CLOSED.load(Ordering::SeqCst) {
        return None;
    }
    let m = MOUNT.get_or_init(|| mount_at(&base())).as_ref()?;
    if CLOSED.load(Ordering::SeqCst) {
        unmount(m);
        return None;
    }
    Some(m)
}

fn mount_at(base: &Path) -> Option<Mounted> {
    if let Err(e) = ensure_owned_private_dir(base) {
        tracing::warn!("can't prepare {}: {e}", base.display());
        return None;
    }
    clean_stale(base);
    if let Err(e) = ensure_owned_private_dir(base) {
        tracing::warn!("can't prepare {}: {e}", base.display());
        return None;
    }
    let dir = base.join(std::process::id().to_string());
    if let Err(e) = ensure_owned_private_dir(&dir) {
        tracing::warn!("can't create {}: {e}", dir.display());
        return None;
    }
    let state = Arc::new(Mutex::new(State::new()));
    let options = [
        MountOption::RO,
        MountOption::FSName("airhand-plus".into()),
        MountOption::NoDev,
        MountOption::NoSuid,
        MountOption::NoExec,
    ];
    match fuser::spawn_mount2(Fs(state.clone()), &dir, &options) {
        Ok(session) => Some(Mounted {
            dir,
            state,
            session: Mutex::new(Some(session)),
        }),
        Err(e) => {
            tracing::info!("no FUSE, the peer's files can't be pasted here: {e}");
            let _ = std::fs::remove_dir(&dir);
            None
        }
    }
}

pub fn is_our_path(p: &Path) -> bool {
    p.starts_with(base().join(std::process::id().to_string()))
}

pub fn apply(source: Arc<dyn Source>) {
    std::thread::spawn(move || {
        if let Some(m) = mount() {
            let key = source.key();
            let items = source.items();
            {
                let mut st = m.state.lock().unwrap();
                if st.sources.iter().any(|(k, _)| *k == key) {
                    st.sources.retain(|(k, _)| *k != key);
                    st.prune_key(key);
                }
                st.sources.push((key, source.clone()));
                while st.sources.len() > KEEP {
                    let (evicted, _) = st.sources.remove(0);
                    st.prune_key(evicted);
                }
                if let Some(root) = st.nodes.get_mut(&ROOT) {
                    root.children = None;
                }
            }
            let dir = m.dir.join(key_name(key));
            let mut seen = HashSet::new();
            let paths: Vec<PathBuf> = items
                .iter()
                .filter(|i| matches!(i.kind, FileKind::File | FileKind::Dir))
                .map(|i| i.name())
                .filter(|name| valid_name(name) && seen.insert(*name))
                .map(|name| dir.join(name))
                .collect();
            if let Err(e) = owner().set(key, paths) {
                tracing::warn!("can't put the peer's files on the clipboard: {e:#}");
            }
        }
        source.ready();
    });
}

pub fn withdraw(key: u64) {
    if owner().owns(key) {
        owner().clear();
    }
    if let Some(m) = MOUNT.get().and_then(Option::as_ref) {
        let mut st = m.state.lock().unwrap();
        st.sources.retain(|(k, _)| *k != key);
        st.prune_key(key);
    }
}

pub fn is_ours() -> bool {
    owner().owns_any()
}

struct Owner {
    current: Mutex<Option<(u64, Vec<PathBuf>)>>,
    tx: Mutex<Option<std::sync::mpsc::Sender<()>>>,
}

fn owner() -> &'static Owner {
    static O: OnceLock<Owner> = OnceLock::new();
    O.get_or_init(|| Owner {
        current: Mutex::new(None),
        tx: Mutex::new(None),
    })
}

fn uri(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut s = String::from("file://");
    for &b in p.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

impl Owner {
    fn owns(&self, key: u64) -> bool {
        self.current
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|(k, _)| *k == key)
    }

    fn owns_any(&self) -> bool {
        self.current.lock().unwrap().is_some()
    }

    fn clear(&self) {
        *self.current.lock().unwrap() = None;
        if let Some(tx) = self.tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
    }

    fn set(&'static self, key: u64, paths: Vec<PathBuf>) -> anyhow::Result<()> {
        self.clear();
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let win = conn.generate_id()?;
        conn.create_window(
            0,
            win,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?;
        let atom = |name: &str| -> anyhow::Result<u32> {
            Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
        };
        let atoms = Atoms {
            clipboard: atom("CLIPBOARD")?,
            targets: atom("TARGETS")?,
            timestamp: atom("TIMESTAMP")?,
            uri_list: atom("text/uri-list")?,
            gnome: atom("x-special/gnome-copied-files")?,
            utf8: atom("UTF8_STRING")?,
            text_plain: atom("text/plain;charset=utf-8")?,
            marker: atom("AIRHAND_REMOTE_FILES")?,
        };
        conn.set_selection_owner(win, atoms.clipboard, x11rb::CURRENT_TIME)?;
        let got = conn.get_selection_owner(atoms.clipboard)?.reply()?.owner;
        anyhow::ensure!(got == win, "another program kept the clipboard");
        conn.flush()?;
        let (tx, rx) = std::sync::mpsc::channel();
        *self.current.lock().unwrap() = Some((key, paths.clone()));
        *self.tx.lock().unwrap() = Some(tx);
        std::thread::Builder::new()
            .name("airhand-clipfiles".into())
            .spawn(move || {
                serve(&conn, &atoms, &paths, &rx);
                let _ = conn.destroy_window(win);
                let _ = conn.flush();
                let mut current = self.current.lock().unwrap();
                if current.as_ref().is_some_and(|(k, _)| *k == key) {
                    *current = None;
                }
            })?;
        Ok(())
    }
}

struct Atoms {
    clipboard: u32,
    targets: u32,
    timestamp: u32,
    uri_list: u32,
    gnome: u32,
    utf8: u32,
    text_plain: u32,
    marker: u32,
}

fn serve(
    conn: &impl Connection,
    a: &Atoms,
    paths: &[PathBuf],
    stop: &std::sync::mpsc::Receiver<()>,
) {
    let uris: Vec<String> = paths.iter().map(|p| uri(p)).collect();
    let uri_list = uris.iter().map(|u| format!("{u}\r\n")).collect::<String>();
    let gnome = std::iter::once("copy".to_string())
        .chain(uris.iter().cloned())
        .collect::<Vec<_>>()
        .join("\n");
    let text = paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("\n");
    loop {
        if stop.try_recv().is_ok() {
            return;
        }
        let event = match conn.poll_for_event() {
            Ok(Some(e)) => e,
            Ok(None) => {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            Err(_) => return,
        };
        match event {
            Event::SelectionClear(e) if e.selection == a.clipboard => return,
            Event::SelectionRequest(req) => {
                let property = if req.property == u32::from(AtomEnum::NONE) {
                    req.target
                } else {
                    req.property
                };
                let t = req.target;
                let ok = if t == a.targets {
                    let list = [
                        a.targets,
                        a.timestamp,
                        a.uri_list,
                        a.gnome,
                        a.utf8,
                        a.text_plain,
                        u32::from(AtomEnum::STRING),
                        a.marker,
                    ];
                    conn.change_property32(
                        PropMode::REPLACE,
                        req.requestor,
                        property,
                        AtomEnum::ATOM,
                        &list,
                    )
                    .is_ok()
                } else if t == a.timestamp {
                    conn.change_property32(
                        PropMode::REPLACE,
                        req.requestor,
                        property,
                        AtomEnum::INTEGER,
                        &[0],
                    )
                    .is_ok()
                } else {
                    let data: Option<&str> = if t == a.uri_list {
                        Some(&uri_list)
                    } else if t == a.gnome {
                        Some(&gnome)
                    } else if t == a.utf8 || t == a.text_plain || t == u32::from(AtomEnum::STRING) {
                        Some(&text)
                    } else if t == a.marker {
                        Some("1")
                    } else {
                        None
                    };
                    data.is_some_and(|d| {
                        conn.change_property8(
                            PropMode::REPLACE,
                            req.requestor,
                            property,
                            t,
                            d.as_bytes(),
                        )
                        .is_ok()
                    })
                };
                let notify = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: req.time,
                    requestor: req.requestor,
                    selection: req.selection,
                    target: req.target,
                    property: if ok {
                        property
                    } else {
                        u32::from(AtomEnum::NONE)
                    },
                };
                let _ = conn.send_event(false, req.requestor, EventMask::NO_EVENT, notify);
                let _ = conn.flush();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        key: u64,
        ready: Mutex<bool>,
    }

    fn e(path: &[&str], kind: FileKind, size: u64, target: Option<&str>) -> FileEntry {
        FileEntry {
            path: path.iter().map(|s| s.to_string()).collect(),
            kind,
            size,
            mtime: Some(1_700_000_000_000),
            target: target.map(str::to_string),
        }
    }

    fn big() -> Vec<u8> {
        (0..3_000_000u32).map(|i| (i % 251) as u8).collect()
    }

    struct FakeFile {
        data: Vec<u8>,
        pos: u64,
    }

    impl SourceFile for FakeFile {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize, FileError> {
            let rest = &self.data[(self.pos as usize).min(self.data.len())..];
            let n = rest.len().min(buf.len()).min(10_000);
            buf[..n].copy_from_slice(&rest[..n]);
            self.pos += n as u64;
            Ok(n)
        }
        fn seek(&mut self, pos: u64) {
            self.pos = pos;
        }
        fn position(&self) -> u64 {
            self.pos
        }
        fn size(&self) -> u64 {
            self.data.len() as u64
        }
        fn name(&self) -> String {
            String::new()
        }
    }

    impl Source for Fake {
        fn items(&self) -> Vec<FileEntry> {
            vec![
                e(&["proj"], FileKind::Dir, 0, None),
                e(&["note.txt"], FileKind::File, 5, None),
            ]
        }
        fn list(&self, path: &[String], _: bool) -> Result<Vec<FileEntry>, FileError> {
            match path.join("/").as_str() {
                "proj" => Ok(vec![
                    e(&["a:b.txt"], FileKind::File, 5, None),
                    e(&["sub"], FileKind::Dir, 0, None),
                    e(&["inside"], FileKind::Link, 0, Some("sub")),
                    e(&["outside"], FileKind::Link, 0, Some("/etc/passwd")),
                ]),
                "proj/sub" => Ok(vec![e(&["big.bin"], FileKind::File, 3_000_000, None)]),
                _ => Err(FileError::NotFound),
            }
        }
        fn open(&self, path: Vec<String>, _: u64, _: Option<u64>) -> Box<dyn SourceFile> {
            let data = match path.join("/").as_str() {
                "note.txt" => b"hello".to_vec(),
                "proj/a:b.txt" => b"colon".to_vec(),
                "proj/sub/big.bin" => big(),
                _ => Vec::new(),
            };
            Box::new(FakeFile { data, pos: 0 })
        }
        fn ready(&self) {
            *self.ready.lock().unwrap() = true;
        }
        fn key(&self) -> u64 {
            self.key
        }
    }

    #[test]
    #[ignore]
    fn remote_files_appear_in_fuse_and_on_the_clipboard() {
        let fake = Arc::new(Fake {
            key: 0x5a,
            ready: Mutex::new(false),
        });
        apply(fake.clone());
        for _ in 0..100 {
            if *fake.ready.lock().unwrap() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(*fake.ready.lock().unwrap());
        let dir = mount().expect("FUSE").dir.join("5a");
        let mut names: Vec<_> = std::fs::read_dir(dir.join("proj"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["a:b.txt", "inside", "sub"]);
        assert_eq!(
            std::fs::read_link(dir.join("proj/inside")).unwrap(),
            Path::new("sub")
        );
        assert_eq!(std::fs::read(dir.join("note.txt")).unwrap(), b"hello");
        assert_eq!(std::fs::read(dir.join("proj/sub/big.bin")).unwrap(), big());
        assert_eq!(
            std::fs::metadata(dir.join("proj/inside/big.bin"))
                .unwrap()
                .len(),
            3_000_000
        );
        assert!(is_ours());
        let files = arboard::Clipboard::new()
            .unwrap()
            .get()
            .file_list()
            .unwrap();
        assert_eq!(files, [dir.join("proj"), dir.join("note.txt")]);
        assert!(files.iter().all(|f| is_our_path(f)));
        withdraw(0x5a);
        assert!(!is_ours());
    }

    #[test]
    #[ignore]
    fn unmounts_and_removes_the_mount_point() {
        let base =
            std::env::temp_dir().join(format!("airhand-clip-unmount-{}", std::process::id()));
        let m = mount_at(&base).expect("FUSE");
        let mounted = || {
            std::fs::read_to_string("/proc/self/mounts")
                .unwrap()
                .lines()
                .any(|l| l.split(' ').nth(1) == m.dir.to_str())
        };
        assert!(mounted());
        unmount(&m);
        assert!(!mounted());
        assert!(!m.dir.exists() && !base.exists());
        unmount(&m);
    }

    #[test]
    fn sweeps_only_mount_points_of_dead_processes() {
        let base = std::env::temp_dir().join(format!("airhand-clip-sweep-{}", std::process::id()));
        let dead = base.join(u32::MAX.to_string());
        let alive = base.join(std::process::id().to_string());
        std::fs::create_dir_all(&dead).unwrap();
        std::fs::create_dir_all(&alive).unwrap();
        clean_stale(&base);
        assert!(!dead.exists());
        assert!(alive.exists());
        std::fs::remove_dir(&alive).unwrap();
        clean_stale(&base);
        assert!(!base.exists());
    }

    #[test]
    fn uris_escape_what_they_must() {
        assert_eq!(
            uri(Path::new("/run/a b/中.txt")),
            "file:///run/a%20b/%E4%B8%AD.txt"
        );
        assert_eq!(uri(Path::new("/x/y-z_1.~")), "file:///x/y-z_1.~");
    }

    #[test]
    fn state_prunes_nodes_on_eviction_and_enforces_limits() {
        let mut st = State::new();
        let make_node = |key: u64, parent: u64, name: &str| Node {
            key,
            parent,
            path: vec![name.into()],
            kind: FileKind::File,
            size: 1,
            mtime: None,
            target: None,
            children: None,
        };
        let ino1 = st.add(make_node(1, ROOT, "a")).unwrap();
        let ino2 = st.add(make_node(2, ROOT, "b")).unwrap();
        if let Some(root) = st.nodes.get_mut(&ROOT) {
            root.children = Some(vec![("1".into(), ino1), ("2".into(), ino2)]);
        }
        st.prune_key(1);
        assert!(st.node(ROOT).is_some());
        assert!(st.node(ROOT).unwrap().children.is_none());
        assert!(st.node(ino1).is_none());
        assert!(st.node(ino2).is_some());

        while st.nodes.len() < MAX_NODES {
            st.add(make_node(3, ROOT, "fill")).unwrap();
        }
        assert_eq!(st.add(make_node(3, ROOT, "overflow")), Err(libc::ENOMEM));
    }

    #[test]
    fn ensure_owned_private_dir_rejects_symlinks_and_tightens_mode() {
        struct TempDir(PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let base = std::env::temp_dir().join(format!(
            "airhand-clip-perm-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _guard = TempDir(base.clone());
        std::fs::create_dir_all(&base).unwrap();

        let target = base.join("target");
        std::fs::create_dir(&target).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        ensure_owned_private_dir(&target).unwrap();
        assert_eq!(
            std::fs::symlink_metadata(&target).unwrap().mode() & 0o777,
            0o700
        );

        let link = base.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(ensure_owned_private_dir(&link).is_err());

        let file = base.join("file");
        std::fs::write(&file, b"x").unwrap();
        assert!(ensure_owned_private_dir(&file).is_err());
    }
}
