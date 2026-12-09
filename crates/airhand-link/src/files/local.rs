//! （带着它指向的路径）。打开文件时最后一段也不能是链接（Unix 上用 `O_NOFOLLOW` 打开，查和打开之间被换成链接也打不开）。

#[cfg(not(unix))]
use std::fs::{File, Metadata};
#[cfg(unix)]
use std::fs::Metadata;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

#[cfg(not(unix))]
use airhand_proto::files::link_stays_inside;
use airhand_proto::files::{FileEntry, FileError, FileKind, MAX_DEPTH, valid_name};

use super::{Provider, matches_offered_root};

pub struct LocalFs {
    roots: Vec<(PathBuf, FileEntry)>,
}

impl LocalFs {
    pub fn new(paths: &[PathBuf]) -> Self {
        let mut roots: Vec<(PathBuf, FileEntry)> = Vec::new();
        for p in paths {
            let Ok(real) = std::fs::canonicalize(p) else {
                continue;
            };
            let Ok(meta) = std::fs::metadata(&real) else {
                continue;
            };
            if !meta.is_dir() && !meta.is_file() {
                continue;
            }
            let Some(name) = p
                .file_name()
                .or_else(|| real.file_name())
                .and_then(|n| n.to_str())
                .map(str::to_string)
            else {
                continue;
            };
            if validate_component(&name).is_err() || roots.iter().any(|(_, e)| e.name() == name) {
                continue;
            }
            let kind = if meta.is_dir() {
                FileKind::Dir
            } else {
                FileKind::File
            };
            let entry = FileEntry {
                path: vec![name],
                kind,
                size: if kind == FileKind::File {
                    meta.len()
                } else {
                    0
                },
                mtime: mtime(&meta),
                target: None,
            };
            roots.push((real, entry));
        }
        Self { roots }
    }

    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.roots.iter().map(|(p, _)| p.as_path())
    }

    fn resolve_parts<'a>(
        &'a self,
        path: &'a [String],
        kind: FileKind,
    ) -> Result<(&'a Path, bool, &'a [String]), FileError> {
        if path.is_empty() || path.len() > MAX_DEPTH {
            return Err(FileError::Invalid);
        }
        for part in path {
            validate_component(part)?;
        }
        let (root, entry) = self
            .roots
            .iter()
            .find(|(_, item)| matches_offered_root(item, path, kind))
            .ok_or(FileError::NotFound)?;
        Ok((root.as_path(), entry.kind == FileKind::Dir, &path[1..]))
    }
}

fn validate_component(part: &str) -> Result<(), FileError> {
    if !valid_name(part) || (cfg!(windows) && part.contains(':')) {
        return Err(FileError::Invalid);
    }
    if Path::new(part)
        .components()
        .eq([Component::Normal(part.as_ref())])
    {
        Ok(())
    } else {
        Err(FileError::Invalid)
    }
}

impl Provider for LocalFs {
    fn items(&self) -> Vec<FileEntry> {
        self.roots.iter().map(|(_, e)| e.clone()).collect()
    }

    fn read_dir(&self, path: &[String]) -> Result<Vec<FileEntry>, FileError> {
        let (root, _, rest) = self.resolve_parts(path, FileKind::Dir)?;
        #[cfg(unix)]
        {
            unix_impl::read_dir(root, rest, path)
        }
        #[cfg(not(unix))]
        {
            let mut dir = root.to_path_buf();
            for part in rest {
                dir.push(part);
                let meta = std::fs::symlink_metadata(&dir).map_err(io_error)?;
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(FileError::NotFound);
                }
            }
            let meta = std::fs::symlink_metadata(&dir).map_err(io_error)?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(FileError::NotFound);
            }
            let mut out = Vec::new();
            for e in std::fs::read_dir(&dir).map_err(io_error)? {
                let Ok(e) = e else { continue };
                let Some(name) = e.file_name().to_str().map(str::to_string) else {
                    continue;
                };
                if validate_component(&name).is_err() {
                    continue;
                }
                let Ok(meta) = std::fs::symlink_metadata(e.path()) else {
                    continue;
                };
                if let Some(ent) = entry(name, &meta, &e.path(), path) {
                    out.push(ent);
                }
            }
            out.sort_by(|a, b| a.path.cmp(&b.path));
            Ok(out)
        }
    }

    fn open(
        &self,
        path: &[String],
        offset: u64,
    ) -> Result<(Box<dyn Read + Send>, FileEntry), FileError> {
        let (root, is_dir, rest) = self.resolve_parts(path, FileKind::File)?;
        let mut file = {
            #[cfg(unix)]
            {
                if !is_dir {
                    unix_impl::open_root_file(root)?
                } else {
                    let Some((leaf, parents)) = rest.split_last() else {
                        return Err(FileError::Invalid);
                    };
                    unix_impl::open_file_in(root, parents, leaf)?
                }
            }
            #[cfg(not(unix))]
            {
                let _ = is_dir;
                let mut full = root.to_path_buf();
                for (i, part) in rest.iter().enumerate() {
                    full.push(part);
                    if i + 1 < rest.len() {
                        let meta = std::fs::symlink_metadata(&full).map_err(io_error)?;
                        if meta.file_type().is_symlink() || !meta.is_dir() {
                            return Err(FileError::NotFound);
                        }
                    }
                }
                let meta = std::fs::symlink_metadata(&full).map_err(io_error)?;
                if meta.file_type().is_symlink() || !meta.is_file() {
                    return Err(FileError::Invalid);
                }
                open_no_follow(&full).map_err(io_error)?
            }
        };
        let meta = file.metadata().map_err(io_error)?;
        if !meta.file_type().is_file() {
            return Err(FileError::Invalid);
        }
        let name = path.last().cloned().unwrap_or_default();
        let e = FileEntry {
            path: vec![name],
            kind: FileKind::File,
            size: meta.len(),
            mtime: mtime(&meta),
            target: None,
        };
        file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
        Ok((Box::new(file), e))
    }
}

#[cfg(unix)]
mod unix_impl {
    use std::ffi::{CStr, CString};
    use std::fs::File;
    use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::time::Duration;

    use airhand_proto::files::{FileEntry, FileError, FileKind, link_stays_inside};

    use super::validate_component;

    fn errno() -> i32 {
        std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
    }

    fn map_err(is_leaf_file: bool, err: i32) -> FileError {
        match err {
            libc::ELOOP if is_leaf_file => FileError::Invalid,
            libc::EISDIR if is_leaf_file => FileError::Invalid,
            libc::ENOENT | libc::ENOTDIR | libc::ELOOP => FileError::NotFound,
            libc::EACCES | libc::EPERM => FileError::Denied,
            _ => FileError::Io,
        }
    }

    fn path_cstr(p: &Path) -> Result<CString, FileError> {
        CString::new(p.as_os_str().as_bytes()).map_err(|_| FileError::Invalid)
    }

    fn name_cstr(s: &str) -> Result<CString, FileError> {
        CString::new(s).map_err(|_| FileError::Invalid)
    }

    fn open_dir_chain(root: &Path, dirs: &[String]) -> Result<OwnedFd, FileError> {
        let c = path_cstr(root)?;
        let root_fd = unsafe {
            libc::open(
                c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if root_fd < 0 {
            return Err(map_err(false, errno()));
        }
        let mut cur = unsafe { OwnedFd::from_raw_fd(root_fd) };
        for part in dirs {
            let c = name_cstr(part)?;
            let fd = unsafe {
                libc::openat(
                    cur.as_raw_fd(),
                    c.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err(map_err(false, errno()));
            }
            cur = unsafe { OwnedFd::from_raw_fd(fd) };
        }
        Ok(cur)
    }

    pub(super) fn open_root_file(root: &Path) -> Result<File, FileError> {
        let c = path_cstr(root)?;
        let fd = unsafe {
            libc::open(
                c.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(map_err(true, errno()));
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let file = File::from(fd);
        let meta = file.metadata().map_err(|_| FileError::Io)?;
        if !meta.file_type().is_file() {
            return Err(FileError::Invalid);
        }
        Ok(file)
    }

    pub(super) fn open_file_in(
        root: &Path,
        parents: &[String],
        leaf: &str,
    ) -> Result<File, FileError> {
        let dir = open_dir_chain(root, parents)?;
        let c = name_cstr(leaf)?;
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                c.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(map_err(true, errno()));
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let file = File::from(fd);
        let meta = file.metadata().map_err(|_| FileError::Io)?;
        if !meta.file_type().is_file() {
            return Err(FileError::Invalid);
        }
        Ok(file)
    }

    struct DirPtr(*mut libc::DIR);
    impl Drop for DirPtr {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    libc::closedir(self.0);
                }
            }
        }
    }

    fn stat_mtime(st: &libc::stat) -> Option<u64> {
        let secs = u64::try_from(st.st_mtime).ok()?;
        let nsecs = u64::try_from(st.st_mtime_nsec).ok()?;
        u64::try_from(Duration::new(secs, nsecs as u32).as_millis()).ok()
    }

    pub(super) fn read_dir(
        root: &Path,
        rest: &[String],
        dir_rel: &[String],
    ) -> Result<Vec<FileEntry>, FileError> {
        let raw_owned = open_dir_chain(root, rest)?.into_raw_fd();
        let dir_ptr = unsafe { libc::fdopendir(raw_owned) };
        if dir_ptr.is_null() {
            let err = errno();
            unsafe {
                libc::close(raw_owned);
            }
            return Err(map_err(false, err));
        }
        let dir = DirPtr(dir_ptr);
        let df = unsafe { libc::dirfd(dir.0) };
        let mut out = Vec::new();
        loop {
            let ent = unsafe { libc::readdir(dir.0) };
            if ent.is_null() {
                break;
            }
            let cname = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
            let Ok(name) = cname.to_str() else {
                continue;
            };
            if name == "." || name == ".." || validate_component(name).is_err() {
                continue;
            }
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            let rc =
                unsafe { libc::fstatat(df, cname.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) };
            if rc < 0 {
                continue;
            }
            #[allow(clippy::unnecessary_cast)]
            let fmt = (st.st_mode as u32) & (libc::S_IFMT as u32);
            #[allow(clippy::unnecessary_cast)]
            let (kind, size, target) = if fmt == libc::S_IFLNK as u32 {
                let mut lbuf = [0u8; 4096];
                let n = unsafe {
                    libc::readlinkat(df, cname.as_ptr(), lbuf.as_mut_ptr().cast(), lbuf.len())
                };
                let target = if n >= 0 && (n as usize) < lbuf.len() {
                    std::str::from_utf8(&lbuf[..n as usize])
                        .ok()
                        .map(|s| s.replace('\\', "/"))
                        .filter(|t| link_stays_inside(dir_rel, t))
                } else {
                    None
                };
                (FileKind::Link, 0, target)
            } else if fmt == libc::S_IFDIR as u32 {
                (FileKind::Dir, 0, None)
            } else if fmt == libc::S_IFREG as u32 {
                (FileKind::File, u64::try_from(st.st_size).unwrap_or(0), None)
            } else {
                continue;
            };
            out.push(FileEntry {
                path: vec![name.to_string()],
                kind,
                size,
                mtime: stat_mtime(&st),
                target,
            });
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }
}

#[cfg(not(unix))]
fn open_no_follow(path: &Path) -> std::io::Result<File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        o.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = o.open(path)?;
    let ft = file.metadata()?.file_type();
    if ft.is_symlink() || !ft.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok(file)
}

#[cfg(not(unix))]
fn entry(name: String, meta: &Metadata, full: &Path, dir_rel: &[String]) -> Option<FileEntry> {
    let ft = meta.file_type();
    let (kind, size, target) = if ft.is_symlink() {
        let target = std::fs::read_link(full)
            .ok()
            .and_then(|t| t.to_str().map(|s| s.replace('\\', "/")))
            .filter(|t| link_stays_inside(dir_rel, t));
        (FileKind::Link, 0, target)
    } else if ft.is_dir() {
        (FileKind::Dir, 0, None)
    } else if ft.is_file() {
        (FileKind::File, meta.len(), None)
    } else {
        return None;
    };
    Some(FileEntry {
        path: vec![name],
        kind,
        size,
        mtime: mtime(meta),
        target,
    })
}

fn mtime(meta: &Metadata) -> Option<u64> {
    let t = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    u64::try_from(t.as_millis()).ok()
}

#[cfg(not(unix))]
fn io_error(e: std::io::Error) -> FileError {
    match e.kind() {
        std::io::ErrorKind::NotFound => FileError::NotFound,
        std::io::ErrorKind::PermissionDenied => FileError::Denied,
        _ => FileError::Io,
    }
}

#[cfg(unix)]
fn io_error(e: std::io::Error) -> FileError {
    match e.kind() {
        std::io::ErrorKind::NotFound => FileError::NotFound,
        std::io::ErrorKind::PermissionDenied => FileError::Denied,
        _ => FileError::Io,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "airhand-files-{name}-{}-{}",
                std::process::id(),
                rand::random::<u32>()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn lists_and_opens_under_the_offered_items_only() {
        let t = Temp::new("local");
        let dir = t.0.join("photos");
        std::fs::create_dir_all(dir.join("2024")).unwrap();
        std::fs::write(dir.join("a.txt"), b"hello").unwrap();
        std::fs::write(dir.join("2024").join("b.bin"), vec![7u8; 1000]).unwrap();
        std::fs::write(t.0.join("secret.txt"), b"no").unwrap();
        std::fs::write(t.0.join("single.txt"), b"one").unwrap();
        let fs = LocalFs::new(&[dir.clone(), t.0.join("single.txt"), t.0.join("missing")]);
        let items = fs.items();
        assert_eq!(items.len(), 2);
        assert_eq!((items[0].name(), items[0].kind), ("photos", FileKind::Dir));
        assert_eq!(
            (items[1].name(), items[1].kind, items[1].size),
            ("single.txt", FileKind::File, 3)
        );
        let list = fs.read_dir(&p(&["photos"])).unwrap();
        let names: Vec<_> = list.iter().map(|e| (e.name(), e.kind)).collect();
        assert_eq!(names, [("2024", FileKind::Dir), ("a.txt", FileKind::File)]);
        let (mut r, e) = fs.open(&p(&["photos", "2024", "b.bin"]), 990).unwrap();
        assert_eq!(e.size, 1000);
        let mut rest = Vec::new();
        r.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, [7u8; 10]);
        assert_eq!(
            fs.open(&p(&["secret.txt"]), 0).err(),
            Some(FileError::NotFound)
        );
        assert_eq!(
            fs.open(&p(&["photos", "..", "secret.txt"]), 0).err(),
            Some(FileError::Invalid)
        );
        assert_eq!(
            fs.read_dir(&p(&["photos", "a.txt"])).err(),
            Some(FileError::NotFound)
        );
        assert_eq!(
            fs.open(&p(&["photos", "2024"]), 0).err(),
            Some(FileError::Invalid)
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_inside_are_not_followed() {
        let t = Temp::new("links");
        let dir = t.0.join("proj");
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::write(dir.join("lib").join("x"), b"x").unwrap();
        std::fs::write(t.0.join("key"), b"secret").unwrap();
        std::os::unix::fs::symlink("lib", dir.join("lib64")).unwrap();
        std::os::unix::fs::symlink(t.0.join("key"), dir.join("key")).unwrap();
        std::os::unix::fs::symlink(&dir, t.0.join("shortcut")).unwrap();
        let fs = LocalFs::new(&[t.0.join("shortcut")]);
        assert_eq!(fs.items()[0].kind, FileKind::Dir);
        let list = fs.read_dir(&p(&["shortcut"])).unwrap();
        let find = |n: &str| list.iter().find(|e| e.name() == n).unwrap().clone();
        assert_eq!(
            (find("lib64").kind, find("lib64").target.as_deref()),
            (FileKind::Link, Some("lib"))
        );
        assert_eq!(find("key").kind, FileKind::Link);
        assert_eq!(find("key").target, None);
        assert_eq!(
            fs.open(&p(&["shortcut", "key"]), 0).err(),
            Some(FileError::Invalid)
        );
        assert_eq!(
            fs.open(&p(&["shortcut", "lib64", "x"]), 0).err(),
            Some(FileError::NotFound)
        );
        assert_eq!(
            fs.read_dir(&p(&["shortcut", "lib64"])).err(),
            Some(FileError::NotFound)
        );
        assert!(fs.open(&p(&["shortcut", "lib", "x"]), 0).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn special_files_ignored_and_single_file_root_rejects_children() {
        let t = Temp::new("fifo");
        let dir = t.0.join("d");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ok.txt"), b"ok").unwrap();
        let fifo = dir.join("pipe");
        let c_fifo = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);

        let single = t.0.join("solo.txt");
        std::fs::write(&single, b"solo").unwrap();

        let fs = LocalFs::new(&[dir, single]);
        let list = fs.read_dir(&p(&["d"])).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name(), "ok.txt");
        assert!(fs.open(&p(&["d", "pipe"]), 0).is_err());
        assert_eq!(
            fs.open(&p(&["solo.txt", "extra"]), 0).err(),
            Some(FileError::NotFound)
        );
    }

    #[test]
    fn a_file_offer_never_grants_access_to_children() {
        let t = Temp::new("file-root");
        let root = t.0.join("item");
        std::fs::write(&root, b"one").unwrap();
        let fs = LocalFs::new(std::slice::from_ref(&root));
        assert!(fs.open(&p(&["item"]), 0).is_ok());

        // 即使同名文件后来被换成了目录，权限仍由原来的文件公告决定。
        std::fs::remove_file(&root).unwrap();
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("child"), b"two").unwrap();
        assert_eq!(fs.read_dir(&p(&["item"])), Err(FileError::NotFound));
        assert_eq!(
            fs.open(&p(&["item", "child"]), 0).err(),
            Some(FileError::NotFound)
        );
    }

    #[test]
    fn a_dir_offer_never_opens_as_a_file() {
        let t = Temp::new("dir-root");
        let root = t.0.join("item");
        std::fs::create_dir(&root).unwrap();
        let fs = LocalFs::new(std::slice::from_ref(&root));

        // 即使同名目录后来被换成了普通文件，也不能当作文件根直接打开。
        std::fs::remove_dir(&root).unwrap();
        std::fs::write(&root, b"secret").unwrap();
        assert_eq!(fs.open(&p(&["item"]), 0).err(), Some(FileError::NotFound));
    }

    #[test]
    fn windows_paths_and_streams_are_not_child_names() {
        let t = Temp::new("components");
        let dir = t.0.join("folder");
        std::fs::create_dir(&dir).unwrap();
        let fs = LocalFs::new(&[dir]);
        for name in ["Q:", "q:relative", "draft:stream"] {
            assert!(validate_component(name).is_err(), "{name:?}");
            let path = p(&["folder", name]);
            assert_eq!(fs.read_dir(&path), Err(FileError::Invalid), "{name:?}");
            assert_eq!(
                fs.open(&path, 0).err(),
                Some(FileError::Invalid),
                "{name:?}"
            );
        }
    }
}
