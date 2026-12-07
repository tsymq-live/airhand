use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use airhand_link::files::{Provider, RemoteFile, RemoteOffer};
use airhand_proto::files::{FileEntry, FileError, FileKind, valid_name};
use serde::Deserialize;
use serde_json::json;

const KEEP: usize = 8;
const MAX_PATH_DEPTH: usize = 64;
const MAX_OPEN_FILES: usize = 64;
const OPEN_FILE_IDLE_TTL: Duration = Duration::from_secs(300);

fn valid_rel_path(path: &[String]) -> bool {
    !path.is_empty() && path.len() <= MAX_PATH_DEPTH && path.iter().all(|s| valid_name(s))
}

struct OpenFile {
    offer_key: i64,
    last_used: Instant,
    file: Arc<Mutex<RemoteFile>>,
}

#[derive(Default)]
struct Registry {
    offers: Vec<(i64, RemoteOffer)>,
    files: HashMap<i64, OpenFile>,
}

fn registry() -> &'static Mutex<Registry> {
    static R: OnceLock<Mutex<Registry>> = OnceLock::new();
    R.get_or_init(Mutex::default)
}

static NEXT_FILE: AtomicI64 = AtomicI64::new(1);

pub fn register(offer: RemoteOffer) -> i64 {
    let key = (offer.key() & i64::MAX as u64) as i64;
    let mut r = registry().lock().unwrap_or_else(|e| e.into_inner());
    r.offers.retain(|(k, _)| *k != key);
    r.offers.push((key, offer));
    while r.offers.len() > KEEP {
        let (evicted_key, _) = r.offers.remove(0);
        r.files.retain(|_, f| f.offer_key != evicted_key);
    }
    key
}

fn offer(key: i64) -> Option<RemoteOffer> {
    registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .offers
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, o)| o.clone())
}

pub fn event(key: i64, offer: &RemoteOffer) -> String {
    json!({ "type": "clipboardFiles", "key": key, "items": offer.items() }).to_string()
}

pub fn ready(key: i64) {
    if let Some(o) = offer(key) {
        o.ready();
    }
}

pub fn list(key: i64, path: &str, recursive: bool) -> String {
    let r = (|| {
        let path: Vec<String> = serde_json::from_str(path).map_err(|_| FileError::Invalid)?;
        if !valid_rel_path(&path) {
            return Err(FileError::Invalid);
        }
        let mut entries = offer(key)
            .ok_or(FileError::Expired)?
            .list_blocking(&path, recursive)?;
        entries.retain(|e| valid_rel_path(&e.path));
        Ok(entries)
    })();
    match r {
        Ok(entries) => json!({ "entries": entries }).to_string(),
        Err(e) => json!({ "error": e }).to_string(),
    }
}

pub fn open(key: i64, path: &str, size: i64, mtime: i64) -> i64 {
    let Ok(path) = serde_json::from_str::<Vec<String>>(path) else {
        return 0;
    };
    if !valid_rel_path(&path) {
        return 0;
    }
    let Some(o) = offer(key) else { return 0 };
    let mtime = (mtime >= 0).then_some(mtime as u64);
    let f = o.open(path, size.max(0) as u64, mtime);
    let id = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
    let now = Instant::now();
    let mut r = registry().lock().unwrap_or_else(|e| e.into_inner());
    r.files
        .retain(|_, entry| now.saturating_duration_since(entry.last_used) <= OPEN_FILE_IDLE_TTL);
    if r.files.len() >= MAX_OPEN_FILES
        && let Some(oldest_id) = r
            .files
            .iter()
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(id, _)| *id)
    {
        r.files.remove(&oldest_id);
    }
    r.files.insert(
        id,
        OpenFile {
            offer_key: key,
            last_used: now,
            file: Arc::new(Mutex::new(f)),
        },
    );
    id
}

pub fn read(file: i64, offset: u64, buf: &mut [u8]) -> i64 {
    let f = {
        let mut r = registry().lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = r.files.get_mut(&file) else {
            return -1 - FileError::Closed.code() as i64;
        };
        entry.last_used = Instant::now();
        entry.file.clone()
    };
    let mut f = f.lock().unwrap_or_else(|e| e.into_inner());
    f.seek(offset);
    let mut got = 0;
    while got < buf.len() {
        match f.read_blocking(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) => return -1 - e.code() as i64,
        }
    }
    got as i64
}

pub fn close(file: i64) {
    registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .files
        .remove(&file);
}

#[derive(Debug, Deserialize)]
pub struct FileMeta {
    pub name: String,
    pub size: u64,
    #[serde(default)]
    pub mtime: Option<u64>,
}

enum FdBacking {
    Seekable(Arc<File>),
    Stream(Arc<Mutex<StreamFile>>),
}

struct StreamFile {
    file: File,
    pos: u64,
}

pub struct FdFiles {
    files: Vec<(FileEntry, FdBacking)>,
}

impl FdFiles {
    pub fn from_fds(metas: Vec<FileMeta>, fds: &[i32]) -> Self {
        let mut seen = HashSet::with_capacity(fds.len());
        let adopted: Vec<Option<File>> = fds
            .iter()
            .map(|&fd| {
                if fd > 2 && seen.insert(fd) {
                    // SAFETY: Native FFI caller transferred ownership of each unique valid fd.
                    Some(unsafe { from_fd(fd) })
                } else {
                    None
                }
            })
            .collect();
        if metas.len() != adopted.len() {
            return Self { files: Vec::new() };
        }
        let mut files: Vec<(FileEntry, FdBacking)> = Vec::new();
        for (meta, file_opt) in metas.into_iter().zip(adopted) {
            let Some(mut file) = file_opt else {
                continue;
            };
            if !valid_name(&meta.name) || files.iter().any(|(e, _)| e.name() == meta.name) {
                continue;
            }
            if file.metadata().is_ok_and(|m| m.is_dir()) {
                continue;
            }
            let seekable = file.metadata().is_ok_and(|m| m.is_file())
                && file.stream_position().is_ok();
            let backing = if seekable {
                FdBacking::Seekable(Arc::new(file))
            } else {
                FdBacking::Stream(Arc::new(Mutex::new(StreamFile { file, pos: 0 })))
            };
            let entry = FileEntry {
                path: vec![meta.name],
                kind: FileKind::File,
                size: meta.size,
                mtime: meta.mtime,
                target: None,
            };
            files.push((entry, backing));
        }
        Self { files }
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

#[cfg(unix)]
unsafe fn from_fd(fd: i32) -> File {
    use std::os::fd::FromRawFd;
    unsafe { File::from_raw_fd(fd) }
}

#[cfg(not(unix))]
unsafe fn from_fd(_fd: i32) -> File {
    unreachable!("only on Unix mobile platforms")
}

impl Provider for FdFiles {
    fn items(&self) -> Vec<FileEntry> {
        self.files.iter().map(|(e, _)| e.clone()).collect()
    }

    fn read_dir(&self, _path: &[String]) -> Result<Vec<FileEntry>, FileError> {
        Err(FileError::NotFound)
    }

    fn open(
        &self,
        path: &[String],
        offset: u64,
    ) -> Result<(Box<dyn Read + Send>, FileEntry), FileError> {
        let [name] = path else {
            return Err(FileError::NotFound);
        };
        let (entry, backing) = self
            .files
            .iter()
            .find(|(e, _)| e.name() == name)
            .ok_or(FileError::NotFound)?;
        let reader = match backing {
            FdBacking::Seekable(file) => Reader::Seekable {
                file: file.clone(),
                pos: offset,
            },
            FdBacking::Stream(state) => {
                if offset < state.lock().unwrap_or_else(|e| e.into_inner()).pos {
                    return Err(FileError::Io);
                }
                Reader::Stream {
                    state: state.clone(),
                    pos: offset,
                }
            }
        };
        Ok((Box::new(reader), entry.clone()))
    }
}

enum Reader {
    Seekable {
        file: Arc<File>,
        pos: u64,
    },
    Stream {
        state: Arc<Mutex<StreamFile>>,
        pos: u64,
    },
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Reader::Seekable { file, pos } => {
                #[cfg(unix)]
                let n = std::os::unix::fs::FileExt::read_at(&**file, buf, *pos)?;
                #[cfg(not(unix))]
                let n = {
                    let mut f = &**file;
                    f.seek(std::io::SeekFrom::Start(*pos))?;
                    f.read(buf)?
                };
                *pos += n as u64;
                Ok(n)
            }
            Reader::Stream { state, pos } => {
                let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                if *pos < st.pos {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "cannot rewind non-seekable file",
                    ));
                }
                let mut discard = [0u8; 8192];
                while st.pos < *pos {
                    let want = ((*pos - st.pos) as usize).min(discard.len());
                    let n = st.file.read(&mut discard[..want])?;
                    if n == 0 {
                        return Ok(0);
                    }
                    st.pos += n as u64;
                }
                let n = st.file.read(buf)?;
                st.pos += n as u64;
                *pos += n as u64;
                Ok(n)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn list_answers_errors_as_json() {
        assert_eq!(list(12345, "[\"x\"]", false), r#"{"error":"expired"}"#);
        assert_eq!(list(12345, "not json", false), r#"{"error":"invalid"}"#);
        assert_eq!(open(12345, "[\"x\"]", 1, -1), 0);
        assert_eq!(
            read(999, 0, &mut [0u8; 4]),
            -1 - FileError::Closed.code() as i64
        );
    }

    #[test]
    fn list_and_open_reject_traversal_paths() {
        for bad in [
            r#"[".."]"#,
            r#"["a",".."]"#,
            r#"["."]"#,
            r#"["a/b"]"#,
            r#"[]"#,
        ] {
            assert_eq!(list(12345, bad, false), r#"{"error":"invalid"}"#, "{bad}");
            assert_eq!(open(12345, bad, 1, -1), 0, "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn fd_files_reads_seekable_and_pipe_and_rejects_bad_fds() {
        use std::os::fd::IntoRawFd;

        // 1. Mismatched metadata/fd lengths drop adopted fds without holding them.
        let (rx_mismatch, _tx_mismatch) = std::io::pipe().unwrap();
        let mismatch = FdFiles::from_fds(Vec::new(), &[rx_mismatch.into_raw_fd()]);
        assert!(mismatch.is_empty());

        // 2. Duplicate fd, stdio fd <= 2, invalid name, seekable file, and non-seekable pipe.
        let path = std::env::temp_dir().join(format!(
            "airhand-mobile-fd-test-{}-{}.bin",
            std::process::id(),
            NEXT_FILE.load(Ordering::Relaxed)
        ));
        std::fs::write(&path, b"0123456789").unwrap();
        let reg = File::open(&path).unwrap().into_raw_fd();
        let _ = std::fs::remove_file(&path);

        let (rx_pipe, mut tx_pipe) = std::io::pipe().unwrap();
        tx_pipe.write_all(b"abcdef").unwrap();
        drop(tx_pipe);
        let pipe_fd = rx_pipe.into_raw_fd();

        let (rx_bad_name, _tx_bad_name) = std::io::pipe().unwrap();
        let bad_name_fd = rx_bad_name.into_raw_fd();

        let provider = FdFiles::from_fds(
            vec![
                FileMeta {
                    name: "stdio.txt".into(),
                    size: 1,
                    mtime: None,
                },
                FileMeta {
                    name: "bad/name".into(),
                    size: 1,
                    mtime: None,
                },
                FileMeta {
                    name: "reg.bin".into(),
                    size: 10,
                    mtime: Some(100),
                },
                FileMeta {
                    name: "dup.bin".into(),
                    size: 10,
                    mtime: None,
                },
                FileMeta {
                    name: "stream.txt".into(),
                    size: 6,
                    mtime: None,
                },
            ],
            &[0, bad_name_fd, reg, reg, pipe_fd],
        );

        let items = provider.items();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name(), "reg.bin");
        assert_eq!(items[1].name(), "stream.txt");

        let (mut r, _) = provider.open(&["reg.bin".into()], 4).unwrap();
        let mut reg_buf = [0u8; 4];
        r.read_exact(&mut reg_buf).unwrap();
        assert_eq!(&reg_buf, b"4567");

        let (mut sr, _) = provider.open(&["stream.txt".into()], 2).unwrap();
        let mut s_buf = [0u8; 4];
        sr.read_exact(&mut s_buf).unwrap();
        assert_eq!(&s_buf, b"cdef");
        assert!(provider.open(&["stream.txt".into()], 1).is_err());
    }
}
