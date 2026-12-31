//! Forward only a current, explicitly selected offer. Never stage files on the controller.
use super::{Provider, RemoteOffer, disk::ForwardFile, matches_offered_root};
use airhand_proto::files::{FileEntry, FileError as E, FileKind, valid_path};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(crate) struct ClipboardCopy {
    pub source: RemoteOffer,
    pub enabled: [Arc<AtomicBool>; 2],
}

impl ClipboardCopy {
    fn check(&self, path: &[String], kind: FileKind) -> Result<(), E> {
        if !self.enabled.iter().all(|flag| flag.load(Ordering::Relaxed))
            || !self.source.is_current()
        {
            return Err(E::Expired);
        }
        if !valid_path(path)
            || !self
                .source
                .items()
                .iter()
                .any(|item| matches_offered_root(item, path, kind))
        {
            return Err(E::Denied);
        }
        Ok(())
    }
}

impl Provider for ClipboardCopy {
    fn items(&self) -> Vec<FileEntry> {
        self.source.items().to_vec()
    }

    fn read_dir(&self, path: &[String]) -> Result<Vec<FileEntry>, E> {
        self.check(path, FileKind::Dir)?;
        self.source.list_blocking(path, false)
    }

    fn open(
        &self,
        path: &[String],
        offset: u64,
    ) -> Result<(Box<dyn std::io::Read + Send>, FileEntry), E> {
        self.check(path, FileKind::File)?;
        let (name, dir) = path.split_last().ok_or(E::Invalid)?;
        let items = if dir.is_empty() {
            self.items()
        } else {
            self.read_dir(dir)?
        };
        let mut entry = items
            .into_iter()
            .find(|e| e.kind == FileKind::File && e.name() == name)
            .ok_or(E::Changed)?;
        entry.path = path.to_vec();
        self.check(path, FileKind::File)?;
        ForwardFile {
            source: self.source.clone(),
            entry,
        }
        .open(path, offset)
    }
}
