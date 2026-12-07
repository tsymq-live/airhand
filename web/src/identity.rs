use std::path::Path;

use airhand_link::secure::{Identity, hex, unhex32};
use tracing::{info, warn};

pub fn load(path: Option<&Path>) -> Identity {
    let Some(path) = path else {
        warn!(
            "AIRHAND_WEB_IDENTITY is not set: the console's end-to-end identity is only kept until restart (computers it paired with will ask for the pairing code again)"
        );
        return Identity::generate();
    };
    if let Ok(text) = std::fs::read_to_string(path) {
        match unhex32(&text) {
            Some(k) => return Identity::from_private(k),
            None => warn!(
                "{} isn't a valid identity, creating a new one",
                path.display()
            ),
        }
    }
    let id = Identity::generate();
    match save(path, &hex(id.private())) {
        Ok(()) => info!(
            "created the console's end-to-end identity in {}",
            path.display()
        ),
        Err(e) => warn!(
            "can't save the console's identity to {} ({e}); it's only kept until restart",
            path.display()
        ),
    }
    id
}

fn save(path: &Path, text: &str) -> std::io::Result<()> {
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
        .unwrap_or("identity");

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
            f.write_all(text.as_bytes())?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembered_across_restarts() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("airhand-web-id-{}-{nanos}", std::process::id()));
        let path = dir.join("controller-key.txt");
        let a = load(Some(&path));
        let b = load(Some(&path));
        assert_eq!(a.public(), b.public());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
