use std::path::{Path, PathBuf};
use std::sync::Mutex;

use airhand_link::net::{MemoryTrust, TrustStore, format_fingerprint, parse_fingerprint};
use tracing::{info, warn};

pub struct FileTrust {
    path: PathBuf,
    mem: MemoryTrust,
    write_lock: Mutex<()>,
}

impl FileTrust {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            mem: MemoryTrust::default(),
            write_lock: Mutex::new(()),
        }
    }

    fn read(&self, server: &str) -> Option<[u8; 32]> {
        let text = std::fs::read_to_string(&self.path).ok()?;
        let (saved, fp) = text.trim().rsplit_once(char::is_whitespace)?;
        if saved.trim() != server {
            return None;
        }
        parse_fingerprint(fp).ok()?
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;

    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let parent = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("server-trust");

    for _ in 0..16 {
        let tmp = parent.join(format!(".{name}.tmp.{:016x}", rand::random::<u64>()));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = match opts.open(&tmp) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let res = (|| -> std::io::Result<()> {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            f.write_all(bytes)?;
            f.sync_all()?;
            Ok(())
        })();
        drop(f);
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        return Ok(());
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "failed to create unique temporary file",
    ))
}

impl TrustStore for FileTrust {
    fn load(&self, server: &str) -> Option<[u8; 32]> {
        let fp = self.mem.load(server).or_else(|| self.read(server))?;
        self.mem.save(server, fp);
        Some(fp)
    }

    fn save(&self, server: &str, fp: [u8; 32]) {
        self.mem.save(server, fp);
        let line = format!("{server} {}\n", format_fingerprint(&fp));
        let written = {
            let _g = self.write_lock.lock().unwrap();
            write_atomic(&self.path, line.as_bytes())
        };
        match written {
            Ok(()) => info!(
                "remembered the relay server's certificate fingerprint in {}",
                self.path.display()
            ),
            Err(e) => warn!(
                "can't save the relay server's certificate fingerprint to {} ({e}); it's only remembered until restart",
                self.path.display()
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_per_server_across_restarts() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir()
            .join(format!("airhand-web-trust-{}-{nanos}", std::process::id()))
            .join("server-trust.txt");
        let a = FileTrust::new(path.clone());
        assert_eq!(a.load("relay:4433"), None);
        a.save("relay:4433", [7; 32]);
        let b = FileTrust::new(path.clone());
        assert_eq!(b.load("relay:4433"), Some([7; 32]));
        assert_eq!(b.load("other:4433"), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
