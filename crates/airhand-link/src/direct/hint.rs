use std::collections::HashMap;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tracing::debug;

use crate::paths::PathKind;
use crate::secure::{hex, unhex32};

const MAX_HINTS: usize = 128;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DirectPathHint {
    pub kind: PathKind,
    pub peer_addr: SocketAddr,
    pub method: String,
    pub rtt_ms: f64,
    pub updated_at: u64,
}

impl DirectPathHint {
    pub fn new(
        kind: PathKind,
        peer_addr: SocketAddr,
        method: impl Into<String>,
        rtt_ms: f64,
    ) -> Self {
        let updated_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let clean_rtt = if rtt_ms.is_finite() && rtt_ms >= 0.0 {
            rtt_ms
        } else {
            0.0
        };
        Self {
            kind,
            peer_addr: super::canonical(peer_addr),
            method: method.into(),
            rtt_ms: clean_rtt,
            updated_at,
        }
    }

    pub fn used_birthday(&self) -> bool {
        self.method == "birthday_host" || self.method == "birthday_ctrl"
    }
}

pub trait DirectPathStore: Send + Sync + 'static {
    fn load(&self, peer_key: &[u8; 32]) -> Option<DirectPathHint>;
    fn save(&self, peer_key: &[u8; 32], hint: DirectPathHint);
}

#[derive(Default)]
pub struct MemoryDirectPathStore(Mutex<HashMap<[u8; 32], DirectPathHint>>);

impl MemoryDirectPathStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl DirectPathStore for MemoryDirectPathStore {
    fn load(&self, peer_key: &[u8; 32]) -> Option<DirectPathHint> {
        self.0.lock().unwrap().get(peer_key).cloned()
    }

    fn save(&self, peer_key: &[u8; 32], hint: DirectPathHint) {
        let mut map = self.0.lock().unwrap();
        insert_bounded(&mut map, *peer_key, hint);
    }
}

pub struct FileDirectPathStore {
    path: PathBuf,
    entries: Mutex<HashMap<[u8; 32], DirectPathHint>>,
    write_lock: Mutex<()>,
}

impl FileDirectPathStore {
    pub fn new(path: PathBuf) -> Self {
        let entries = load_from_disk(&path);
        Self {
            path,
            entries: Mutex::new(entries),
            write_lock: Mutex::new(()),
        }
    }
}

impl DirectPathStore for FileDirectPathStore {
    fn load(&self, peer_key: &[u8; 32]) -> Option<DirectPathHint> {
        self.entries.lock().unwrap().get(peer_key).cloned()
    }

    fn save(&self, peer_key: &[u8; 32], hint: DirectPathHint) {
        let snapshot: HashMap<String, DirectPathHint> = {
            let mut map = self.entries.lock().unwrap();
            insert_bounded(&mut map, *peer_key, hint);
            map.iter().map(|(k, v)| (hex(k), v.clone())).collect()
        };
        let _guard = self.write_lock.lock().unwrap();
        if let Err(e) = write_atomic(&self.path, &snapshot) {
            debug!(
                path = %self.path.display(),
                "failed saving direct path hints: {e:#}"
            );
        }
    }
}

fn insert_bounded(
    map: &mut HashMap<[u8; 32], DirectPathHint>,
    peer_key: [u8; 32],
    hint: DirectPathHint,
) {
    if !map.contains_key(&peer_key)
        && map.len() >= MAX_HINTS
        && let Some(oldest) = map
            .iter()
            .min_by_key(|(_, v)| v.updated_at)
            .map(|(k, _)| *k)
    {
        map.remove(&oldest);
    }
    map.insert(peer_key, hint);
}

fn load_from_disk(path: &Path) -> HashMap<[u8; 32], DirectPathHint> {
    let Ok(text) = fs::read_to_string(path) else {
        return HashMap::new();
    };
    let Ok(raw) = serde_json::from_str::<HashMap<String, DirectPathHint>>(&text) else {
        return HashMap::new();
    };
    let mut entries = HashMap::new();
    for (k, mut v) in raw {
        let Some(pk) = unhex32(&k) else {
            continue;
        };
        v.peer_addr = super::canonical(v.peer_addr);
        if !v.rtt_ms.is_finite() || v.rtt_ms < 0.0 {
            v.rtt_ms = 0.0;
        }
        insert_bounded(&mut entries, pk, v);
    }
    entries
}

fn write_atomic(path: &Path, snapshot: &HashMap<String, DirectPathHint>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        #[cfg(not(unix))]
        fs::create_dir_all(dir)?;
    }
    let body = serde_json::to_vec_pretty(snapshot)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    let write_res = {
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            f.write_all(&body)
        }
        #[cfg(not(unix))]
        {
            fs::write(&tmp, &body)
        }
    };
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    fn test_temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "airhand-direct-hint-{name}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn memory_and_file_direct_path_store_roundtrip_and_eviction() {
        let mem = MemoryDirectPathStore::new();
        for i in 0..=(MAX_HINTS as u8 + 5) {
            let mut key = [0u8; 32];
            key[0] = i;
            let mut hint = DirectPathHint::new(
                PathKind::PhysicalBypass,
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, i)), 5000),
                "quic_direct",
                12.5,
            );
            hint.updated_at = 1_000 + u64::from(i);
            mem.save(&key, hint);
        }
        assert_eq!(mem.0.lock().unwrap().len(), MAX_HINTS);
        let newest_key = {
            let mut k = [0u8; 32];
            k[0] = MAX_HINTS as u8 + 5;
            k
        };
        assert!(mem.load(&newest_key).is_some());

        let dir = test_temp_dir("roundtrip");
        let file = dir.join("direct-hints.json");
        let peer_a = [0x11u8; 32];
        let peer_b = [0x22u8; 32];
        let store = FileDirectPathStore::new(file.clone());
        assert!(store.load(&peer_a).is_none());

        let mut hint_a = DirectPathHint::new(
            PathKind::PhysicalBypass,
            "[::ffff:116.207.111.111]:24695".parse().unwrap(),
            "birthday_host",
            18.4,
        );
        hint_a.updated_at = 2_000;
        store.save(&peer_a, hint_a.clone());

        let mut hint_b = DirectPathHint::new(
            PathKind::System,
            "[240e:36a:8320:1f00::1]:51768".parse().unwrap(),
            "ipv6_direct",
            9.2,
        );
        hint_b.updated_at = 2_001;
        store.save(&peer_b, hint_b.clone());

        let reloaded = FileDirectPathStore::new(file.clone());
        let loaded_a = reloaded.load(&peer_a).unwrap();
        assert_eq!(loaded_a.kind, PathKind::PhysicalBypass);
        assert_eq!(loaded_a.peer_addr, "116.207.111.111:24695".parse().unwrap());
        assert!(loaded_a.used_birthday());
        assert_eq!(loaded_a.rtt_ms, 18.4);

        let loaded_b = reloaded.load(&peer_b).unwrap();
        assert_eq!(loaded_b.kind, PathKind::System);
        assert!(!loaded_b.used_birthday());

        // Corrupt file on disk must degrade gracefully without panicking.
        fs::write(&file, b"{not-valid-json").unwrap();
        let corrupt = FileDirectPathStore::new(file);
        assert!(corrupt.load(&peer_a).is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
