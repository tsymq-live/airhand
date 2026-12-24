//! A link contains only an opaque local id. Pairing, lock checks and connection
//! credentials stay on the ordinary session path.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize, IPersistFile,
        },
        UI::Shell::{IShellLinkW, ShellLink},
    },
    core::{HSTRING, Interface},
};

#[derive(Serialize, Deserialize)]
struct Target {
    code: String,
    host_key: String,
    title: String,
}

impl Target {
    fn valid(&self) -> bool {
        self.code.len() == 6
            && self.code.bytes().all(|b| b.is_ascii_digit())
            && !self.host_key.is_empty()
            && self.host_key.len() <= 512
            && !self.title.trim().is_empty()
            && self.title.len() <= 4096
    }
}

fn directory() -> Result<PathBuf> {
    let base =
        std::env::var_os("LOCALAPPDATA").ok_or_else(|| anyhow::anyhow!("missing local profile"))?;
    Ok(PathBuf::from(base).join("Airhand Plus").join("AppLinks"))
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn write_link(path: &Path, id: &str) -> Result<()> {
    // Called on a dedicated thread, independent of the WebView's COM apartment.
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = Apartment;
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(std::env::current_exe()?.as_path()))?;
        link.SetArguments(&HSTRING::from(format!("--app-shortcut {id}")))?;
        let file: IPersistFile = link.cast()?;
        file.Save(&HSTRING::from(path), true)?;
    }
    Ok(())
}

pub fn create(desktop: PathBuf, code: String, host_key: String, title: String) -> Result<()> {
    let target = Target {
        code,
        host_key,
        title,
    };
    ensure!(target.valid());
    let dir = directory()?;
    fs::create_dir_all(&dir)?;
    let id = format!("{:032x}", rand::random::<u128>());
    let data = dir.join(format!("{id}.json"));
    let label: String = target
        .title
        .chars()
        .filter(|c| !c.is_control() && !"<>:\"/\\|?*".contains(*c))
        .take(48)
        .collect();
    let name = format!("Airhand - {}", label.trim());
    fs::write(&data, serde_json::to_vec(&target)?)?;
    let result = (|| {
        for n in 1..=100 {
            let suffix = if n == 1 {
                String::new()
            } else {
                format!(" ({n})")
            };
            let path = desktop.join(format!("{name}{suffix}.lnk"));
            match fs::File::create_new(&path) {
                Ok(file) => drop(file),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
            let result = write_link(&path, &id);
            if result.is_err() {
                let _ = fs::remove_file(path);
            }
            return result;
        }
        anyhow::bail!("too many shortcuts with this title")
    })();
    if result.is_err() {
        let _ = fs::remove_file(data);
    }
    result
}

// The single-instance event carries no payload. Queue only a validated link id
// before signalling it, and discard abandoned requests after 30 seconds.
pub fn enqueue() -> bool {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("--app-shortcut") {
        return false;
    }
    let (Some(id), Ok(dir)) = (args.next(), directory()) else {
        return false;
    };
    valid_id(&id)
        && dir.join(format!("{id}.json")).is_file()
        && fs::write(dir.join(format!("{id}.open")), []).is_ok()
}

pub fn pending() -> Vec<serde_json::Value> {
    let Ok(dir) = directory() else {
        return vec![];
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return vec![];
    };
    entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let id = name.to_str()?.strip_suffix(".open")?;
            if !valid_id(id) {
                return None;
            }
            let time = e.metadata().ok()?.modified().ok()?;
            fs::remove_file(e.path()).ok()?;
            if time.elapsed().ok()? > Duration::from_secs(30) {
                return None;
            }
            let data = dir.join(format!("{id}.json"));
            if fs::metadata(&data).ok()?.len() > 32768 {
                return None;
            }
            let t: Target = serde_json::from_slice(&fs::read(data).ok()?).ok()?;
            t.valid().then(|| {
                serde_json::json!({
                    "kind":"desktop", "code":t.code,
                    "opts":{"application":true, "hostKey":t.host_key, "shortcutTitle":t.title}
                })
            })
        })
        .collect()
}
