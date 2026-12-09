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
    match crate::fs_util::write_atomic(path, hex(id.private()).as_bytes(), true) {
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
