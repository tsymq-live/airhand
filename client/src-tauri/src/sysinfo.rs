use std::fmt::Write as _;
use std::sync::OnceLock;

use sha2::{Digest, Sha256};

pub fn host_identity() -> (String, String) {
    static CACHE: OnceLock<(String, String)> = OnceLock::new();
    CACHE.get_or_init(|| (hostname(), os_name())).clone()
}

pub fn machine_id() -> Option<String> {
    static CACHE: OnceLock<Option<String>> = OnceLock::new();
    CACHE
        .get_or_init(|| raw_machine_id().as_deref().and_then(hash_machine_id))
        .clone()
}

fn hash_machine_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut hasher = Sha256::new();
    hasher.update(b"airhand-machine-id:v1:");
    hasher.update(trimmed.to_ascii_lowercase().as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    Some(out)
}

fn hostname() -> String {
    #[cfg(target_os = "macos")]
    if let Some(name) = mac_computer_name() {
        return name;
    }
    for key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(v) = std::env::var(key)
            && !v.trim().is_empty()
        {
            return v;
        }
    }
    #[cfg(unix)]
    for path in ["/proc/sys/kernel/hostname", "/etc/hostname"] {
        if let Ok(v) = std::fs::read_to_string(path)
            && !v.trim().is_empty()
        {
            return v.trim().to_string();
        }
    }
    String::new()
}

#[cfg(windows)]
fn reg_sz(subkey: &str, name: &str) -> Option<String> {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::{HSTRING, PCWSTR};

    let key = HSTRING::from(subkey);
    let name = HSTRING::from(name);
    let mut buf = [0u16; 256];
    let mut len = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    if ok.is_err() {
        return None;
    }
    let n = (len as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buf[..n.min(buf.len())]))
}

#[cfg(windows)]
fn raw_machine_id() -> Option<String> {
    reg_sz(r"SOFTWARE\Microsoft\Cryptography", "MachineGuid")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(windows)]
pub fn windows_build() -> u32 {
    static BUILD: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *BUILD.get_or_init(|| {
        reg_sz(
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
            "CurrentBuild",
        )
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
    })
}

#[cfg(windows)]
fn os_name() -> String {
    let subkey = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build = windows_build();
    let product = reg_sz(subkey, "ProductName").unwrap_or_else(|| "Windows".into());
    let product = if build >= 22000 {
        product.replace("Windows 10", "Windows 11")
    } else {
        product
    };
    match reg_sz(subkey, "DisplayVersion") {
        Some(v) => format!("{product} {v}"),
        None => product,
    }
}

#[cfg(target_os = "linux")]
fn os_name() -> String {
    let release = std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
        .unwrap_or_default();
    parse_os_release(&release).unwrap_or_else(|| "Linux".into())
}

#[cfg(target_os = "linux")]
fn raw_machine_id() -> Option<String> {
    for path in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
        if let Ok(v) = std::fs::read_to_string(path)
            && !v.trim().is_empty()
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn parse_os_release(text: &str) -> Option<String> {
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(|v| v.trim().trim_matches(['"', '\'']).to_string())
            .filter(|v| !v.is_empty())
    };
    field("PRETTY_NAME").or_else(|| field("NAME"))
}

#[cfg(target_os = "macos")]
fn mac_computer_name() -> Option<String> {
    use objc2_core_foundation::{CFRetained, CFString};

    #[link(name = "SystemConfiguration", kind = "framework")]
    unsafe extern "C" {
        fn SCDynamicStoreCopyComputerName(
            store: *const std::ffi::c_void,
            encoding: *mut u32,
        ) -> *mut CFString;
    }
    let name = std::ptr::NonNull::new(unsafe {
        SCDynamicStoreCopyComputerName(std::ptr::null(), std::ptr::null_mut())
    })
    .map(|p| unsafe { CFRetained::from_raw(p) })?;
    let name = name.to_string();
    (!name.trim().is_empty()).then_some(name)
}

#[cfg(target_os = "macos")]
fn raw_machine_id() -> Option<String> {
    unsafe extern "C" {
        fn gethostuuid(id: *mut u8, wait: *const libc::timespec) -> libc::c_int;
    }
    let mut id = [0u8; 16];
    let wait = libc::timespec {
        tv_sec: 1,
        tv_nsec: 0,
    };
    let rc = unsafe { gethostuuid(id.as_mut_ptr(), &wait) };
    if rc != 0 {
        return None;
    }
    let mut out = String::with_capacity(32);
    for b in id {
        let _ = write!(&mut out, "{b:02x}");
    }
    Some(out)
}

#[cfg(target_os = "macos")]
fn os_name() -> String {
    let v = objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion();
    if v.patchVersion > 0 {
        format!(
            "macOS {}.{}.{}",
            v.majorVersion, v.minorVersion, v.patchVersion
        )
    } else {
        format!("macOS {}.{}", v.majorVersion, v.minorVersion)
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn os_name() -> String {
    std::env::consts::OS.to_string()
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn raw_machine_id() -> Option<String> {
    None
}

#[cfg(all(test, target_os = "macos"))]
mod mac_tests {
    #[test]
    fn identity() {
        let (name, os) = super::host_identity();
        println!("{name:?} / {os:?}");
        assert!(!name.is_empty());
        assert!(os.starts_with("macOS "), "{os}");
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn os_release() {
        let ubuntu = "NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\nID=ubuntu\n";
        assert_eq!(
            super::parse_os_release(ubuntu).as_deref(),
            Some("Ubuntu 24.04.1 LTS")
        );
        assert_eq!(
            super::parse_os_release("NAME=Fedora\nVERSION=40").as_deref(),
            Some("Fedora")
        );
        assert_eq!(
            super::parse_os_release("NAME='Arch Linux'").as_deref(),
            Some("Arch Linux")
        );
        assert_eq!(super::parse_os_release(""), None);
    }
}

#[cfg(test)]
mod machine_id_tests {
    #[test]
    fn hash_machine_id_is_stable_and_normalized() {
        assert_eq!(super::hash_machine_id(""), None);
        assert_eq!(super::hash_machine_id("   "), None);
        let a = super::hash_machine_id("  A1B2-C3D4  ").unwrap();
        let b = super::hash_machine_id("a1b2-c3d4").unwrap();
        assert_eq!(a, b);
        assert_eq!(a.len(), 64);
        assert_ne!(a, super::hash_machine_id("other-machine").unwrap());
    }
}
