//! A desktop session sees the signed-in user's home directory only.
use airhand_link::files::{
    Provider,
    disk::{Destination, Disk},
};
use airhand_proto::files::{FileEntry, FileError as E, FileKind, MAX_DEPTH, MAX_OFFER, valid_name};
use cap_std::fs::{Dir, File, Metadata, OpenOptions};
use std::{
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::Arc,
};

struct Home {
    root: Dir,
    remote: bool,
    #[cfg(windows)]
    token: Option<Arc<super::user_process::Owned>>,
}

#[cfg(windows)]
struct Impersonation;
#[cfg(windows)]
impl Drop for Impersonation {
    fn drop(&mut self) {
        if unsafe { windows::Win32::Security::RevertToSelf() }.is_err() {
            std::process::abort();
        }
    }
}
#[cfg(windows)]
fn enter(token: Option<&super::user_process::Owned>) -> Result<Option<Impersonation>, E> {
    let Some(token) = token else { return Ok(None) };
    unsafe { windows::Win32::Security::ImpersonateLoggedOnUser(token.0) }.map_err(|_| E::Denied)?;
    Ok(Some(Impersonation))
}

pub(crate) fn mount(remote: bool) -> Option<Arc<dyn Disk>> {
    if remote && !crate::client_settings::allow_file_management() {
        return None;
    }
    #[cfg(windows)]
    let token = if crate::winsvc::is_agent() {
        Some(Arc::new(super::user_process::user_token().ok()?))
    } else {
        None
    };
    #[cfg(windows)]
    let _user = enter(token.as_deref()).ok()?;
    #[cfg(windows)]
    let path = if let Some(t) = &token {
        use windows::{Win32::UI::Shell::GetUserProfileDirectoryW, core::PWSTR};
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        unsafe { GetUserProfileDirectoryW(t.0, Some(PWSTR(buf.as_mut_ptr())), &mut len) }.ok()?;
        PathBuf::from(String::from_utf16(&buf[..buf.iter().position(|v| *v == 0)?]).ok()?)
    } else {
        std::env::home_dir()?
    };
    #[cfg(not(windows))]
    let path: PathBuf = std::env::home_dir()?;
    if !path.is_absolute() || path.parent().is_none() {
        return None;
    }
    let root = Dir::open_ambient_dir(path, cap_std::ambient_authority()).ok()?;
    Some(Arc::new(Home {
        root,
        remote,
        #[cfg(windows)]
        token,
    }))
}

fn io(e: std::io::Error) -> E {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => E::Denied,
        std::io::ErrorKind::AlreadyExists => E::Changed,
        std::io::ErrorKind::NotFound => E::NotFound,
        _ => E::Io,
    }
}
fn valid(s: &str) -> bool {
    if !valid_name(s) || s.starts_with(".airhand-part-") {
        return false;
    }
    if cfg!(windows) {
        let base = s
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end()
            .to_ascii_uppercase();
        if s.ends_with([' ', '.'])
            || s.contains(['*', '?', '"', '<', '>', '|'])
            || matches!(
                base.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            || ((base.starts_with("COM") || base.starts_with("LPT")) && base.chars().count() == 4)
        {
            return false;
        }
    }
    true
}
fn entry(name: &str, m: &Metadata) -> Result<FileEntry, E> {
    if !valid(name) || !(m.is_file() || m.is_dir()) {
        return Err(E::Invalid);
    }
    Ok(FileEntry {
        path: vec![name.to_owned()],
        kind: if m.is_dir() {
            FileKind::Dir
        } else {
            FileKind::File
        },
        size: if m.is_dir() { 0 } else { m.len() },
        target: None,
        mtime: m
            .modified()
            .ok()
            .and_then(|t| t.into_std().duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64),
    })
}
impl Home {
    fn dir(&self, path: &[String]) -> Result<Dir, E> {
        if !self.allowed() {
            return Err(E::Denied);
        }
        if path.len() > MAX_DEPTH {
            return Err(E::Invalid);
        }
        let mut dir = self.root.try_clone().map_err(io)?;
        for part in path {
            if !valid(part) || !dir.symlink_metadata(part).map_err(io)?.is_dir() {
                return Err(E::Invalid);
            }
            dir = dir.open_dir(part).map_err(io)?;
        }
        Ok(dir)
    }
    fn parent<'a>(&self, path: &'a [String]) -> Result<(Dir, &'a str), E> {
        let (name, rest) = path.split_last().ok_or(E::Invalid)?;
        if !valid(name) {
            return Err(E::Invalid);
        }
        Ok((self.dir(rest)?, name))
    }
}
impl Disk for Home {
    fn allowed(&self) -> bool {
        !self.remote || crate::client_settings::allow_file_management()
    }
    fn list(&self, path: &[String]) -> Result<Vec<FileEntry>, E> {
        #[cfg(windows)]
        let _user = enter(self.token.as_deref())?;
        let dir = self.dir(path)?;
        let mut out = Vec::new();
        for item in dir.entries().map_err(io)? {
            let item = item.map_err(io)?;
            let Ok(name) = item.file_name().into_string() else {
                continue;
            };
            if !valid(&name) {
                continue;
            }
            let Ok(meta) = dir.symlink_metadata(&name) else {
                continue;
            };
            if let Ok(e) = entry(&name, &meta) {
                out.push(e)
            }
            if out.len() > MAX_OFFER {
                return Err(E::TooMany);
            }
        }
        Ok(out)
    }
    fn mkdir(&self, path: &[String]) -> Result<(), E> {
        #[cfg(windows)]
        let _user = enter(self.token.as_deref())?;
        let (dir, name) = self.parent(path)?;
        dir.create_dir(name).map_err(io)
    }
    fn remove(&self, path: &[String], expected: &FileEntry) -> Result<(), E> {
        #[cfg(windows)]
        let _user = enter(self.token.as_deref())?;
        let (dir, name) = self.parent(path)?;
        if entry(name, &dir.symlink_metadata(name).map_err(io)?)? != *expected {
            return Err(E::Changed);
        }
        if expected.kind == FileKind::Dir {
            dir.remove_dir(name)
        } else {
            dir.remove_file(name)
        }
        .map_err(io)
    }
    fn source(&self, path: &[String], expected: &FileEntry) -> Result<Arc<dyn Provider>, E> {
        #[cfg(windows)]
        let _user = enter(self.token.as_deref())?;
        let (dir, name) = self.parent(path)?;
        if expected.kind != FileKind::File
            || entry(name, &dir.symlink_metadata(name).map_err(io)?)? != *expected
        {
            return Err(E::Changed);
        }
        Ok(Arc::new(Source {
            dir,
            entry: expected.clone(),
            remote: self.remote,
            #[cfg(windows)]
            token: self.token.clone(),
        }))
    }
    fn create(&self, path: &[String]) -> Result<Box<dyn Destination>, E> {
        #[cfg(windows)]
        let _user = enter(self.token.as_deref())?;
        let (dir, name) = self.parent(path)?;
        if dir.symlink_metadata(name).is_ok() {
            return Err(E::Changed);
        }
        let temp = format!(".airhand-part-{:032x}", rand::random::<u128>());
        let file = dir
            .open_with(&temp, OpenOptions::new().write(true).create_new(true))
            .map_err(io)?;
        Ok(Box::new(Partial {
            dir,
            file: Some(file),
            temp,
            name: name.to_owned(),
            #[cfg(windows)]
            token: self.token.clone(),
        }))
    }
}
struct Source {
    dir: Dir,
    entry: FileEntry,
    remote: bool,
    #[cfg(windows)]
    token: Option<Arc<super::user_process::Owned>>,
}
impl Provider for Source {
    fn items(&self) -> Vec<FileEntry> {
        vec![self.entry.clone()]
    }
    fn read_dir(&self, _: &[String]) -> Result<Vec<FileEntry>, E> {
        Err(E::Denied)
    }
    fn open(&self, path: &[String], offset: u64) -> Result<(Box<dyn Read + Send>, FileEntry), E> {
        if path != self.entry.path
            || (self.remote && !crate::client_settings::allow_file_management())
        {
            return Err(E::Denied);
        }
        #[cfg(windows)]
        let _user = enter(self.token.as_deref())?;
        let name = self.entry.name();
        if !self.dir.symlink_metadata(name).map_err(io)?.is_file() {
            return Err(E::Changed);
        }
        let mut file = self.dir.open(name).map_err(io)?;
        if entry(name, &file.metadata().map_err(io)?)? != self.entry {
            return Err(E::Changed);
        }
        file.seek(SeekFrom::Start(offset)).map_err(io)?;
        Ok((Box::new(file), self.entry.clone()))
    }
}
struct Partial {
    dir: Dir,
    file: Option<File>,
    temp: String,
    name: String,
    #[cfg(windows)]
    token: Option<Arc<super::user_process::Owned>>,
}
impl Destination for Partial {
    fn write(&mut self, buf: &[u8]) -> Result<(), E> {
        self.file
            .as_mut()
            .ok_or(E::Closed)?
            .write_all(buf)
            .map_err(io)
    }
    fn commit(mut self: Box<Self>) -> Result<(), E> {
        #[cfg(windows)]
        let _user = enter(self.token.as_deref())?;
        self.file.take().ok_or(E::Closed)?.sync_all().map_err(io)?;
        // A hard link publishes the finished file atomically and never replaces another file.
        self.dir
            .hard_link(&self.temp, &self.dir, &self.name)
            .map_err(io)
    }
}
impl Drop for Partial {
    fn drop(&mut self) {
        #[cfg(windows)]
        let Ok(_user) = enter(self.token.as_deref()) else {
            return;
        };
        self.file.take();
        let _ = self.dir.remove_file(&self.temp);
    }
}
