#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod windows;

use airhand_link::files::RemoteOffer;
use airhand_proto::files::{FileEntry, FileKind};

#[cfg(any(windows, target_os = "linux"))]
pub use blocking::{Source, SourceFile, apply_source};

#[cfg(any(windows, target_os = "linux"))]
mod blocking {
    use super::*;
    use airhand_link::files::RemoteFile;
    use airhand_proto::files::FileError;
    use std::sync::Arc;

    pub trait Source: Send + Sync + 'static {
        fn items(&self) -> Vec<FileEntry>;
        fn list(&self, path: &[String], recursive: bool) -> Result<Vec<FileEntry>, FileError>;
        fn open(&self, path: Vec<String>, size: u64, mtime: Option<u64>) -> Box<dyn SourceFile>;
        fn ready(&self);
        fn key(&self) -> u64;
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub trait SourceFile: Send {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize, FileError>;
        fn seek(&mut self, pos: u64);
        fn position(&self) -> u64;
        fn size(&self) -> u64;
        fn name(&self) -> String;
    }

    pub(super) struct Offer(pub(super) RemoteOffer);

    impl Source for Offer {
        fn items(&self) -> Vec<FileEntry> {
            self.0.items().to_vec()
        }

        fn list(&self, path: &[String], recursive: bool) -> Result<Vec<FileEntry>, FileError> {
            self.0.list_blocking(path, recursive)
        }

        fn open(&self, path: Vec<String>, size: u64, mtime: Option<u64>) -> Box<dyn SourceFile> {
            Box::new(self.0.open(path, size, mtime))
        }

        fn ready(&self) {
            self.0.ready();
        }

        fn key(&self) -> u64 {
            offer_key(&self.0)
        }
    }

    impl SourceFile for RemoteFile {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize, FileError> {
            self.read_blocking(buf)
        }

        fn seek(&mut self, pos: u64) {
            RemoteFile::seek(self, pos);
        }

        fn position(&self) -> u64 {
            RemoteFile::position(self)
        }

        fn size(&self) -> u64 {
            RemoteFile::size(self)
        }

        fn name(&self) -> String {
            RemoteFile::name(self).to_string()
        }
    }

    pub fn apply_source(source: Arc<dyn Source>) {
        #[cfg(windows)]
        windows::apply(source);
        #[cfg(target_os = "linux")]
        linux::apply(source);
    }
}

pub fn offer_key(offer: &RemoteOffer) -> u64 {
    offer.key()
}

pub fn apply(offer: RemoteOffer) {
    #[cfg(target_os = "macos")]
    macos::apply(offer);
    #[cfg(windows)]
    if crate::winsvc::is_agent() {
        return crate::winsvc::clip::place(offer);
    }
    #[cfg(any(windows, target_os = "linux"))]
    apply_source(std::sync::Arc::new(blocking::Offer(offer)));
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    offer.ready();
}

pub fn withdraw(offer: &RemoteOffer) {
    #[cfg(windows)]
    if crate::winsvc::is_agent() {
        return crate::winsvc::clip::withdraw(offer_key(offer));
    }
    withdraw_key(offer_key(offer));
}

pub fn withdraw_key(key: u64) {
    #[cfg(windows)]
    windows::withdraw(key);
    #[cfg(target_os = "linux")]
    linux::withdraw(key);
    #[cfg(target_os = "macos")]
    macos::withdraw(key);
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let _ = key;
}

pub fn is_our_path(p: &std::path::Path) -> bool {
    #[cfg(target_os = "linux")]
    return linux::is_our_path(p);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = p;
        false
    }
}

#[allow(dead_code)]
pub fn is_ours() -> bool {
    #[cfg(windows)]
    return windows::is_ours();
    #[cfg(target_os = "linux")]
    return linux::is_ours();
    #[cfg(not(any(windows, target_os = "linux")))]
    false
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Local {
    pub remote: Vec<String>,
    pub local: Vec<String>,
    pub kind: FileKind,
    pub size: u64,
    pub mtime: Option<u64>,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn local_name(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| {
            if c < ' ' || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    if s.ends_with(['.', ' ']) {
        while s.ends_with(['.', ' ']) {
            s.pop();
        }
        s.push('_');
    }
    if s.is_empty() {
        s.push('_');
    }
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        s.insert(0, '_');
    }
    s
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn local_names(
    item: &FileEntry,
    tree: &[FileEntry],
    taken: &mut std::collections::HashSet<String>,
    max_path: usize,
    out: &mut Vec<Local>,
) -> usize {
    let mut skipped = 0;
    let mut dirs: std::collections::HashMap<Vec<String>, Vec<String>> = Default::default();
    let mut push =
        |remote_rel: &[String], parent: Vec<String>, e: &FileEntry, out: &mut Vec<Local>| {
            let name = unique(&parent, &local_name(e.name()), taken);
            let mut local = parent;
            local.push(name);
            let utf16_len = local.iter().map(|s| s.encode_utf16().count()).sum::<usize>()
                + local.len().saturating_sub(1);
            if utf16_len > max_path {
                return None;
            }
            let mut remote = item.path.clone();
            remote.extend(remote_rel.iter().cloned());
            out.push(Local {
                remote,
                local: local.clone(),
                kind: e.kind,
                size: e.size,
                mtime: e.mtime,
            });
            Some(local)
        };
    match item.kind {
        FileKind::File | FileKind::Dir => {
            let Some(root) = push(&[], Vec::new(), item, out) else {
                return 1 + tree.len();
            };
            if item.kind == FileKind::Dir {
                dirs.insert(Vec::new(), root);
                for e in tree {
                    let (parent_rel, _) = e.path.split_at(e.path.len().saturating_sub(1));
                    let Some(parent) = dirs.get(parent_rel).cloned() else {
                        skipped += 1;
                        continue;
                    };
                    match e.kind {
                        FileKind::Dir | FileKind::File => match push(&e.path, parent, e, out) {
                            Some(local) if e.kind == FileKind::Dir => {
                                dirs.insert(e.path.clone(), local);
                            }
                            Some(_) => {}
                            None => skipped += 1,
                        },
                        _ => skipped += 1,
                    }
                }
            }
        }
        _ => skipped += 1,
    }
    skipped
}

#[cfg_attr(not(windows), allow(dead_code))]
fn unique(parent: &[String], name: &str, taken: &mut std::collections::HashSet<String>) -> String {
    let key = |n: &str| {
        let mut k = parent.join("\\");
        k.push('\\');
        k.push_str(&n.to_lowercase());
        k
    };
    if taken.insert(key(name)) {
        return name.to_string();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    for n in 2.. {
        let candidate = format!("{stem} ({n}){ext}");
        if taken.insert(key(&candidate)) {
            return candidate;
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_local_rules() {
        assert_eq!(local_name("a:b?.txt"), "a_b_.txt");
        assert_eq!(local_name("notes. "), "notes_");
        assert_eq!(local_name("dots..."), "dots_");
        assert_eq!(local_name("con.txt"), "_con.txt");
        assert_eq!(local_name("COM3"), "_COM3");
        assert_eq!(local_name("COMMON"), "COMMON");
        assert_eq!(local_name("tab\there"), "tab_here");
        assert_eq!(local_name("中文 名字.pdf"), "中文 名字.pdf");
    }

    fn e(path: &[&str], kind: FileKind) -> FileEntry {
        FileEntry {
            path: path.iter().map(|s| s.to_string()).collect(),
            kind,
            size: 1,
            mtime: None,
            target: None,
        }
    }

    #[test]
    fn trees_become_local_paths() {
        let item = e(&["proj"], FileKind::Dir);
        let tree = [
            e(&["A.txt"], FileKind::File),
            e(&["a.txt"], FileKind::File),
            e(&["lib64"], FileKind::Link),
            e(&["src"], FileKind::Dir),
            e(&["src", "x:y.rs"], FileKind::File),
            e(&["deep"], FileKind::Dir),
            e(&["deep", &"n".repeat(300)], FileKind::Dir),
            e(&["deep", &"n".repeat(300), "f"], FileKind::File),
        ];
        let mut out = Vec::new();
        let skipped = local_names(&item, &tree, &mut Default::default(), 259, &mut out);
        let got: Vec<_> = out.iter().map(|l| l.local.join("\\")).collect();
        assert_eq!(
            got,
            [
                "proj",
                "proj\\A.txt",
                "proj\\a (2).txt",
                "proj\\src",
                "proj\\src\\x_y.rs",
                "proj\\deep"
            ]
        );
        assert_eq!(skipped, 3);
        assert_eq!(out[4].remote, ["proj", "src", "x:y.rs"]);
    }

    #[test]
    fn local_names_uses_utf16_code_unit_limit() {
        let dir = e(&["d"], FileKind::Dir);
        let non_bmp = e(&["😀😀"], FileKind::File);
        // "d\\😀😀" has 4 Unicode scalar values (<= 5), but 1 + 1 + 4 = 6 UTF-16 code units.
        let mut out = Vec::new();
        let skipped = local_names(
            &dir,
            std::slice::from_ref(&non_bmp),
            &mut Default::default(),
            5,
            &mut out,
        );
        assert_eq!(skipped, 1);
        assert_eq!(out.len(), 1);

        let mut out_fit = Vec::new();
        let skipped_fit = local_names(&dir, &[non_bmp], &mut Default::default(), 6, &mut out_fit);
        assert_eq!(skipped_fit, 0);
        assert_eq!(out_fit.len(), 2);
    }
}
