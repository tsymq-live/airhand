use minicbor::{Decode, Encode};
use serde::{Deserialize, Serialize};

use crate::SessionLane;
use crate::cbor::open_enum;
use crate::framing::PREFIX;
use crate::handshake::SEAL_OVERHEAD;

pub const MAX_CLIPBOARD_PNG: usize = 32 * 1024 * 1024;

pub const CHUNK: usize = 256 * 1024;

pub const WINDOW: u64 = 2 * 1024 * 1024;

pub const MAX_FETCHES: usize = 4;

pub const MAX_SERVING: usize = 8;

pub const PAGE: usize = 1000;

pub const MAX_TREE: usize = 100_000;

pub const MAX_OFFER: usize = 10_000;

pub const MAX_DEPTH: usize = 64;

pub const MAX_NAME: usize = 1024;

pub mod reset {
    pub const CANCELLED: u32 = 0x10;
    pub const SOURCE: u32 = 0x11;
    pub const RELAY_LIMIT: u32 = 0x20;
    pub const RELAY_QUOTA: u32 = 0x21;
    pub const RELAY_REFUSED: u32 = 0x22;
}

pub const fn wire_size(len: u64) -> u64 {
    let chunks = len.div_ceil(CHUNK as u64);
    let overhead = chunks.saturating_mul((PREFIX + SEAL_OVERHEAD) as u64);
    4u64.saturating_add(overhead).saturating_add(len)
}

open_enum! {
    pub enum FileKind {
        File = 0 => "file",
        Dir = 1 => "dir",
        Link = 2 => "link",
    }
}

open_enum! {
    pub enum FileError {
        NotFound = 0 => "notFound",
        Denied = 1 => "denied",
        Changed = 2 => "changed",
        Io = 3 => "io",
        TooLarge = 4 => "tooLarge",
        Expired = 5 => "expired",
        Invalid = 6 => "invalid",
        Busy = 7 => "busy",
        TooMany = 8 => "tooMany",
        Closed = 9 => "closed",
    }
}

#[derive(Encode, Decode, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    #[n(0)]
    pub path: Vec<String>,
    #[n(1)]
    pub kind: FileKind,
    #[n(2)]
    pub size: u64,
    #[n(3)]
    #[serde(default)]
    pub mtime: Option<u64>,
    #[n(4)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

impl FileEntry {
    pub fn name(&self) -> &str {
        self.path.last().map_or("", String::as_str)
    }
}

/// Paths are relative to the session's authorized directory. Bytes use the file lane.
#[derive(Encode, Decode, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum DiskOp {
    #[n(0)] List { #[n(0)] path: Vec<String> },
    #[n(1)] Mkdir { #[n(0)] path: Vec<String> },
    #[n(2)] Remove { #[n(0)] path: Vec<String>, #[n(1)] expected: FileEntry },
    #[n(3)] Prepare { #[n(0)] path: Vec<String>, #[n(1)] expected: FileEntry },
    #[n(4)] Receive { #[n(0)] path: Vec<String>, #[n(1)] entry: FileEntry, #[n(2)] clip: u32 },
    #[n(5)] Status { #[n(0)] clip: u32 },
    #[n(6)] Pause { #[n(0)] clip: u32, #[n(1)] paused: bool },
    #[n(7)] Cancel { #[n(0)] clip: u32 },
    #[n(8)] Release { #[n(0)] clip: u32 },
}

#[derive(Encode, Decode, Serialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct DiskReply {
    #[n(0)] pub entries: Vec<FileEntry>,
    #[n(1)] pub clip: u32,
    #[n(2)] pub bytes: u64,
    #[n(3)] pub finished: bool,
    #[n(4)] pub error: Option<FileError>,
}

#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub enum FileMsg {
    #[n(0)]
    Offer {
        #[n(0)]
        clip: u32,
        #[n(1)]
        items: Vec<FileEntry>,
    },
    #[n(1)]
    Ready {
        #[n(0)]
        clip: u32,
    },
    #[n(2)]
    List {
        #[n(0)]
        req: u32,
        #[n(1)]
        clip: u32,
        #[n(2)]
        path: Vec<String>,
        #[n(3)]
        recursive: bool,
        #[n(4)]
        cursor: u32,
    },
    #[n(3)]
    Listing {
        #[n(0)]
        req: u32,
        #[n(1)]
        entries: Vec<FileEntry>,
        #[n(2)]
        next: Option<u32>,
        #[n(3)]
        error: Option<FileError>,
    },
    #[n(4)]
    Fetch {
        #[n(0)]
        fetch: u32,
        #[n(1)]
        clip: u32,
        #[n(2)]
        path: Vec<String>,
        #[n(3)]
        offset: u64,
        #[n(4)]
        size: u64,
        #[n(5)]
        mtime: Option<u64>,
        #[n(6)]
        until: u64,
    },
    #[n(5)]
    Credit {
        #[n(0)]
        fetch: u32,
        #[n(1)]
        until: u64,
    },
    #[n(6)]
    Cancel {
        #[n(0)]
        fetch: u32,
    },
    #[n(7)]
    Failed {
        #[n(0)]
        fetch: u32,
        #[n(1)]
        error: FileError,
    },
    #[n(8)]
    ImageOffer {
        #[n(0)]
        clip: u32,
        #[n(1)]
        size: u64,
    },
    #[n(9)]
    Disk { #[n(0)] req: u32, #[n(1)] action: DiskOp },
    #[n(10)]
    DiskResult { #[n(0)] req: u32, #[n(1)] reply: DiskReply },
}

impl FileMsg {
    pub fn lane(&self) -> SessionLane {
        match self {
            FileMsg::Disk { .. } | FileMsg::DiskResult { .. } | FileMsg::Offer { .. } | FileMsg::ImageOffer { .. } | FileMsg::Listing { .. } => {
                SessionLane::Bulk
            }
            FileMsg::Ready { .. }
            | FileMsg::List { .. }
            | FileMsg::Fetch { .. }
            | FileMsg::Credit { .. }
            | FileMsg::Cancel { .. }
            | FileMsg::Failed { .. } => SessionLane::Control,
        }
    }
}

pub fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.len() <= MAX_NAME
        && !s.contains(['/', '\\', '\0', ':'])
        && !s.chars().any(char::is_control)
}

pub fn valid_path(path: &[String]) -> bool {
    !path.is_empty() && path.len() <= MAX_DEPTH && path.iter().all(|s| valid_name(s))
}

pub fn link_stays_inside(dir: &[String], target: &str) -> bool {
    if target.is_empty()
        || target.starts_with('/')
        || target.contains(['\\', ':', '\0'])
        || target.chars().any(char::is_control)
    {
        return false;
    }
    let mut depth = dir.len() as i64;
    let mut seen_name = false;
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if seen_name {
                    return false;
                }
                depth -= 1;
                if depth < 1 {
                    return false;
                }
            }
            _ => {
                seen_name = true;
                depth += 1;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_size_counts_every_frame() {
        assert_eq!(wire_size(0), 4);
        assert_eq!(wire_size(1), 4 + 28 + 1);
        assert_eq!(wire_size(CHUNK as u64), 4 + 28 + CHUNK as u64);
        assert_eq!(wire_size(CHUNK as u64 + 1), 4 + 2 * 28 + CHUNK as u64 + 1);
        let fifty = 50 << 20;
        assert_eq!(wire_size(fifty), 4 + 200 * 28 + fifty);
        assert_eq!(wire_size(u64::MAX), u64::MAX);
    }

    #[test]
    fn paths_and_names() {
        let p = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(valid_path(&p(&["a", "b c", "中文.txt"])));
        assert!(!valid_path(&p(&[])));
        for bad in ["", ".", "..", "a/b", "a\\b", "a\0", "D:", "a:b", "a\nb"] {
            assert!(!valid_name(bad), "{bad:?}");
            assert!(!valid_path(&p(&["ok", bad])), "{bad:?}");
        }
        assert!(valid_name("..."));
        assert!(!valid_name(&"x".repeat(MAX_NAME + 1)));
        assert!(!valid_path(&vec!["d".to_string(); MAX_DEPTH + 1]));
    }

    #[test]
    fn links_must_stay_in_the_tree() {
        let dir = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(link_stays_inside(&dir(&["Foo.framework", "Versions"]), "A"));
        assert!(link_stays_inside(
            &dir(&["Foo.framework"]),
            "Versions/Current/Headers"
        ));
        assert!(link_stays_inside(
            &dir(&["proj", "node_modules"]),
            ".pnpm/x@1/node_modules/x"
        ));
        assert!(link_stays_inside(&dir(&["proj", "a", "b"]), "../../c"));
        assert!(!link_stays_inside(&dir(&["proj", "a"]), "../../c"));
        assert!(!link_stays_inside(&dir(&["proj"]), ".."));
        assert!(!link_stays_inside(&dir(&["proj", "sub"]), "s1/.."));
        assert!(!link_stays_inside(&dir(&["proj", "a", "b"]), "../x/.."));
        assert!(!link_stays_inside(&dir(&["proj"]), "a\0b"));
        assert!(!link_stays_inside(&dir(&["proj"]), "/usr/bin/python3"));
        assert!(!link_stays_inside(&dir(&["proj"]), "C:/Windows"));
        assert!(!link_stays_inside(&dir(&["proj"]), "a\\b"));
        assert!(!link_stays_inside(&dir(&["proj"]), ""));
    }

    #[test]
    fn messages_roundtrip_and_pick_lanes() {
        let entry = FileEntry {
            path: vec!["photos".into()],
            kind: FileKind::Dir,
            size: 0,
            mtime: Some(1_700_000_000_000),
            target: None,
        };
        let msgs = [
            FileMsg::Offer {
                clip: 3,
                items: vec![entry.clone()],
            },
            FileMsg::ImageOffer { clip: 5, size: 80 },
            FileMsg::Ready { clip: 3 },
            FileMsg::List {
                req: 1,
                clip: 3,
                path: vec!["photos".into()],
                recursive: true,
                cursor: 0,
            },
            FileMsg::Listing {
                req: 1,
                entries: vec![entry],
                next: Some(1000),
                error: None,
            },
            FileMsg::Fetch {
                fetch: 9,
                clip: 3,
                path: vec!["photos".into(), "a.jpg".into()],
                offset: 5,
                size: 10,
                mtime: None,
                until: WINDOW,
            },
            FileMsg::Credit {
                fetch: 9,
                until: 2 * WINDOW,
            },
            FileMsg::Cancel { fetch: 9 },
            FileMsg::Failed {
                fetch: 9,
                error: FileError::TooLarge,
            },
        ];
        for m in msgs {
            let back: FileMsg = minicbor::decode(&minicbor::to_vec(&m).unwrap()).unwrap();
            assert_eq!(back, m);
            let lane = m.lane();
            match m {
                FileMsg::Disk { .. } | FileMsg::DiskResult { .. } | FileMsg::Offer { .. } | FileMsg::ImageOffer { .. } | FileMsg::Listing { .. } => {
                    assert_eq!(lane, SessionLane::Bulk)
                }
                _ => assert_eq!(lane, SessionLane::Control),
            }
        }
    }

    #[test]
    fn image_offer_roundtrip() {
        let msg = FileMsg::ImageOffer { clip: 5, size: 80 };
        let wire = minicbor::to_vec(&msg).unwrap();
        assert_eq!(minicbor::decode::<FileMsg>(&wire).unwrap(), msg);
        assert_eq!(msg.lane(), SessionLane::Bulk);
    }

    #[test]
    fn entry_json() {
        use serde_json::json;
        let e = FileEntry {
            path: vec!["a".into(), "b".into()],
            kind: FileKind::Link,
            size: 0,
            mtime: None,
            target: Some("../c".into()),
        };
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            json!({ "path": ["a", "b"], "kind": "link", "size": 0, "mtime": null, "target": "../c" })
        );
        assert_eq!(
            serde_json::to_value(FileError::TooLarge).unwrap(),
            json!("tooLarge")
        );
    }
}
