use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use tracing::{debug, warn};

use super::{Asset, Channel, GhRelease, UpdateProblem, sum_of};

pub(super) const DIR_PREFIX: &str = "airhand-plus-update-";
pub(super) const MAX_SIZE: u64 = 512 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Manual,
    #[cfg(windows)]
    WindowsAllUsers,
    #[cfg(target_os = "macos")]
    App(PathBuf),
    #[cfg(target_os = "linux")]
    Deb(PathBuf),
}

impl Target {
    #[cfg_attr(not(windows), allow(unused_variables))]
    pub fn detect(service_mode: bool) -> Target {
        #[cfg(windows)]
        {
            if cfg!(debug_assertions) {
                Target::Manual
            } else if service_mode {
                Target::WindowsAllUsers
            } else {
                Target::Manual
            }
        }
        #[cfg(target_os = "macos")]
        {
            match crate::login_item::bundle() {
                Some(app)
                    if app.parent().is_some()
                        && !app.to_string_lossy().contains("/AppTranslocation/") =>
                {
                    Target::App(app)
                }
                _ => Target::Manual,
            }
        }
        #[cfg(target_os = "linux")]
        {
            let exe = std::env::current_exe().and_then(|p| p.canonicalize());
            match exe {
                Ok(exe)
                    if exe == Path::new("/usr/bin/airhand-plus")
                        && Path::new("/usr/bin/dpkg").exists() =>
                {
                    Target::Deb(exe)
                }
                _ => Target::Manual,
            }
        }
    }

    pub fn can_install(&self) -> bool {
        !matches!(self, Target::Manual)
    }
}

fn agent_with_roots(roots: ureq::tls::RootCerts) -> ureq::Agent {
    use ureq::tls::TlsConfig;
    let _ = rustls::crypto::ring::default_provider().install_default();
    let proxy = crate::config::proxy_config()
        .to_ureq_proxy("https://api.github.com")
        .unwrap_or_else(|e| {
            warn!("ignoring invalid updater proxy configuration: {e:#}");
            None
        });
    ureq::Agent::config_builder()
        .https_only(true)
        .proxy(proxy)
        .user_agent(format!(
            "AirhandPlus/{} ({})",
            crate::config::VERSION,
            std::env::consts::OS
        ))
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .tls_config(TlsConfig::builder().root_certs(roots).build())
        .build()
        .new_agent()
}

pub(super) fn agent() -> ureq::Agent {
    agent_with_roots(ureq::tls::RootCerts::PlatformVerifier)
}

fn is_ca_fallback_error(err: &ureq::Error) -> bool {
    let rustls_err = match err {
        ureq::Error::Rustls(e) => Some(e),
        ureq::Error::Io(e) => e.get_ref().and_then(|inner| inner.downcast_ref::<rustls::Error>()),
        _ => None,
    };
    matches!(
        rustls_err,
        Some(
            rustls::Error::InvalidCertificate(_)
                | rustls::Error::FailedToGetCurrentTime
                | rustls::Error::General(_)
                | rustls::Error::Other(_)
        )
    )
}

fn call_with_webpki_fallback(
    primary: &ureq::Agent,
    url: &str,
    mut send: impl FnMut(&ureq::Agent) -> Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    match send(primary) {
        Ok(r) => Ok(r),
        Err(err) if is_ca_fallback_error(&err) => {
            warn!(
                url = %url,
                error = %err,
                "updater platform CA verification failed, retrying with bundled WebPKI roots"
            );
            let fallback = agent_with_roots(ureq::tls::RootCerts::WebPki);
            send(&fallback)
        }
        Err(err) => Err(err),
    }
}

fn describe(e: ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(c @ (403 | 429)) => {
            format!("GitHub refused the request (HTTP {c}, rate limited?), try again later")
        }
        ureq::Error::StatusCode(c) => format!("GitHub answered HTTP {c}"),
        e => e.to_string(),
    }
}

pub(super) fn fetch_manifest(agent: &ureq::Agent, url: &str) -> Result<String, UpdateProblem> {
    let mut response = call_with_webpki_fallback(agent, url, |a| a.get(url).call())
        .map_err(|e| UpdateProblem::Network { detail: describe(e) })?;
    response.body_mut().with_config().limit(1 << 20).read_to_string()
        .map_err(|_| UpdateProblem::Corrupted)
}

pub(super) fn releases(
    agent: &ureq::Agent,
    repo: &str,
    channel: Channel,
    proxy: &str,
) -> Result<Vec<GhRelease>, String> {
    let url = match channel {
        Channel::Stable => format!("{proxy}https://api.github.com/repos/{repo}/releases/latest"),
        Channel::Prerelease => format!("{proxy}https://api.github.com/repos/{repo}/releases?per_page=30"),
    };
    let resp = call_with_webpki_fallback(agent, &url, |a| {
        a.get(&url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .call()
    });
    let mut resp = match resp {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(404)) if channel == Channel::Stable && proxy.is_empty() => return Ok(Vec::new()),
        Err(e) => return Err(describe(e)),
    };
    let text = resp
        .body_mut()
        .with_config()
        .limit(8 << 20)
        .read_to_string()
        .map_err(describe)?;
    let parsed = match channel {
        Channel::Stable => serde_json::from_str::<GhRelease>(&text).map(|r| vec![r]),
        Channel::Prerelease => serde_json::from_str::<Vec<GhRelease>>(&text),
    };
    parsed.map_err(|e| format!("unexpected answer from GitHub: {e}"))
}

pub(super) fn download_root() -> PathBuf {
    #[cfg(target_os = "linux")]
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
    {
        return dir;
    }
    std::env::temp_dir()
}

fn new_download_dir() -> std::io::Result<PathBuf> {
    let dir = download_root().join(format!("{DIR_PREFIX}{:016x}", rand::random::<u64>()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir(&dir)?;
    Ok(dir)
}

/// 已经校验过的安装包。即使校验值来自 SHA256SUMS.txt，重试时也不用再联网取一次。
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Download {
    pub(super) path: PathBuf,
    pub(super) asset: Asset,
    pub(super) expected: [u8; 32],
}

impl Download {
    /// 用户上次没有授权：只复用同一个发布文件，而且要重新校验磁盘上的内容。
    pub(super) fn reuse(self, asset: &Asset) -> Option<Self> {
        let dir = self.path.parent()?;
        if !dir.symlink_metadata().ok()?.is_dir() {
            return None;
        }
        if self.asset == *asset && self.verify().unwrap_or(false) {
            debug!("reusing {}", self.path.display());
            return Some(self);
        }
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_dir(dir);
        None
    }

    fn verify(&self) -> std::io::Result<bool> {
        let meta = self.path.symlink_metadata()?;
        if !meta.is_file()
            || meta.len() > MAX_SIZE
            || (self.asset.size != 0 && meta.len() != self.asset.size)
        {
            return Ok(false);
        }
        let file = std::fs::File::open(&self.path)?;
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        let read = std::io::copy(&mut file.take(meta.len() + 1), &mut hasher)?;
        let got: [u8; 32] = hasher.finalize().into();
        Ok(read == meta.len() && got == self.expected)
    }
}

pub(super) fn download(
    agent: &ureq::Agent,
    asset: &Asset,
    mut progress: impl FnMut(u64, u64),
) -> Result<(PathBuf, [u8; 32]), UpdateProblem> {
    use sha2::{Digest, Sha256};
    use std::ffi::OsStr;

    if asset.name.is_empty()
        || Path::new(&asset.name).file_name() != Some(OsStr::new(&asset.name))
    {
        return Err(UpdateProblem::Corrupted);
    }

    let net = |e: ureq::Error| UpdateProblem::Network {
        detail: describe(e),
    };
    let io = |e: std::io::Error| UpdateProblem::Install {
        detail: format!("can't save the download: {e}"),
    };
    let expected = match super::release_pubkey_bytes() {
        Some(pubkey) => {
            let (Some(sums_url), Some(sig_url)) = (&asset.sums, &asset.sums_sig) else {
                warn!("refusing update without signed SHA256SUMS.txt");
                return Err(UpdateProblem::Corrupted);
            };
            let mut r = call_with_webpki_fallback(agent, sums_url, |a| a.get(sums_url).call())
                .map_err(net)?;
            let sums_bytes = r
                .body_mut()
                .with_config()
                .limit(1 << 20)
                .read_to_vec()
                .map_err(net)?;
            let mut sr = call_with_webpki_fallback(agent, sig_url, |a| a.get(sig_url).call())
                .map_err(net)?;
            let sig_bytes = sr
                .body_mut()
                .with_config()
                .limit(4096)
                .read_to_vec()
                .map_err(net)?;
            if !super::verify_sums_signature(&pubkey, &sums_bytes, &sig_bytes) {
                warn!("SHA256SUMS.txt signature verification failed");
                return Err(UpdateProblem::Corrupted);
            }
            let sums_text =
                std::str::from_utf8(&sums_bytes).map_err(|_| UpdateProblem::Corrupted)?;
            let from_sums = sum_of(sums_text, &asset.name).ok_or(UpdateProblem::Corrupted)?;
            if let Some(asset_hash) = asset.sha256
                && asset_hash != from_sums
            {
                warn!("asset digest does not match signed SHA256SUMS.txt");
                return Err(UpdateProblem::Corrupted);
            }
            from_sums
        }
        None => match (asset.sha256, &asset.sums) {
            (Some(h), _) => h,
            (None, Some(url)) => {
                let mut r =
                    call_with_webpki_fallback(agent, url, |a| a.get(url).call()).map_err(net)?;
                let text = r
                    .body_mut()
                    .with_config()
                    .limit(1 << 20)
                    .read_to_string()
                    .map_err(net)?;
                sum_of(&text, &asset.name).ok_or(UpdateProblem::Corrupted)?
            }
            (None, None) => return Err(UpdateProblem::Corrupted),
        },
    };

    struct DirGuard(Option<PathBuf>);
    impl Drop for DirGuard {
        fn drop(&mut self) {
            if let Some(d) = self.0.take() {
                let _ = std::fs::remove_dir_all(d);
            }
        }
    }

    let dir = new_download_dir().map_err(io)?;
    let mut guard = DirGuard(Some(dir));
    let path = guard.0.as_ref().unwrap().join(&asset.name);
    let resp = call_with_webpki_fallback(agent, &asset.url, |a| a.get(&asset.url).call())
        .map_err(net)?;
    let total = resp
        .body()
        .content_length()
        .filter(|&n| n > 0)
        .unwrap_or(asset.size);
    if total > MAX_SIZE {
        return Err(UpdateProblem::Corrupted);
    }
    let mut reader = resp.into_body().into_reader();
    let mut file = std::fs::File::create(&path).map_err(io)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut received = 0u64;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(UpdateProblem::Network {
                    detail: format!("download interrupted: {e}"),
                });
            }
        };
        received += n as u64;
        if received > MAX_SIZE {
            return Err(UpdateProblem::Corrupted);
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(io)?;
        progress(received, total.max(received));
    }
    file.sync_all().map_err(io)?;
    drop(file);
    let got: [u8; 32] = hasher.finalize().into();
    if got != expected || (asset.size != 0 && received != asset.size) {
        warn!(
            received,
            size = asset.size,
            "the download doesn't match the published checksum"
        );
        return Err(UpdateProblem::Corrupted);
    }
    guard.0 = None;
    debug!("downloaded {}", path.display());
    Ok((path, expected))
}

pub(super) fn sweep(target: &Target) {
    let remove = |dir: &Path, prefixes: &[&str]| {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in rd.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if prefixes.iter().any(|p| name.starts_with(p)) {
                let path = entry.path();
                match std::fs::remove_dir_all(&path) {
                    Ok(()) => debug!("removed {}", path.display()),
                    Err(e) => debug!("can't remove {}: {e}", path.display()),
                }
            }
        }
    };
    remove(&download_root(), &[DIR_PREFIX]);
    #[cfg(target_os = "macos")]
    if let Target::App(app) = target
        && let Some(parent) = app.parent()
    {
        remove(parent, &[macos::STAGED, macos::OLD]);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = target;
}

#[cfg(any(windows, target_os = "macos"))]
fn hash_file_sha256(file: &mut std::fs::File) -> std::io::Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    use std::io::Seek;

    file.seek(std::io::SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(hasher.finalize().into())
}

pub(super) enum Done {
    #[cfg_attr(windows, allow(dead_code))]
    Restart,
    #[cfg_attr(not(windows), allow(dead_code))]
    InstallerExited,
}

#[cfg_attr(not(any(windows, target_os = "macos", target_os = "linux")), allow(unused_variables))]
pub(super) fn install(
    target: &Target,
    file: &Path,
    expected: &[u8; 32],
) -> Result<Done, UpdateProblem> {
    match target {
        Target::Manual => Err(UpdateProblem::Install {
            detail: "this copy of Airhand Plus can't update itself".into(),
        }),
        #[cfg(windows)]
        Target::WindowsAllUsers => windows::run_installer(file, expected),
        #[cfg(target_os = "macos")]
        Target::App(app) => macos::replace(app, file, expected),
        #[cfg(target_os = "linux")]
        Target::Deb(exe) => linux::install(exe, file, expected),
    }
}

pub fn open_url(url: &str) {
    if !url.starts_with("https://github.com/") {
        return;
    }
    launch_url(url.to_string());
}

pub fn open_external_url(url: &str) -> anyhow::Result<()> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        anyhow::bail!("refusing to open non-http(s) URL");
    }
    if trimmed
        .chars()
        .any(|c| c.is_ascii_control() || c.is_whitespace())
    {
        anyhow::bail!("URL contains whitespace or control characters");
    }
    launch_url(trimmed.to_string());
    Ok(())
}

fn launch_url(url: String) {
    std::thread::spawn(move || {
        #[cfg(windows)]
        windows::open(&url);
        #[cfg(target_os = "macos")]
        let r = std::process::Command::new("/usr/bin/open")
            .arg(&url)
            .status();
        #[cfg(target_os = "linux")]
        let r = std::process::Command::new("xdg-open").arg(&url).status();
        #[cfg(not(windows))]
        if let Err(e) = r {
            warn!("can't open {url}: {e}");
        }
    });
}

#[cfg(unix)]
fn after_exit(script: &str, args: &[&std::ffi::OsStr]) -> Result<(), UpdateProblem> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(script)
        .arg("sh")
        .arg(std::process::id().to_string())
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid 是异步信号安全的
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn().map(drop).map_err(|e| UpdateProblem::Install {
        detail: format!("can't schedule the restart: {e}"),
    })
}

#[cfg(any(windows, test))]
const WINDOWS_UPDATE_ARGS: &str = "/S /UPDATE";

#[cfg(windows)]
mod windows {
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;

    use tracing::{info, warn};
    use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED};
    use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
    };
    use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
    use windows::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
        ShellExecuteW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};
    use windows::core::{HSTRING, PCWSTR, w};

    use super::{Done, UpdateProblem};

    const ERROR_ELEVATION_REQUIRED: u32 = 740;

    pub(super) fn run_installer(file: &Path, expected: &[u8; 32]) -> Result<Done, UpdateProblem> {
        let mut locked_file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(file)
            .map_err(|e| UpdateProblem::Install {
                detail: format!("can't lock the installer for verification: {e}"),
            })?;
        let got = super::hash_file_sha256(&mut locked_file).map_err(|_| UpdateProblem::Corrupted)?;
        if &got != expected {
            warn!("installer hash mismatch before launch");
            return Err(UpdateProblem::Corrupted);
        }
        if let Ok(self_exe) = std::env::current_exe()
            && crate::winsvc::ipc::verify_authenticode(&self_exe)
            && !crate::winsvc::ipc::verify_authenticode(file)
        {
            warn!("downloaded installer failed Authenticode verification");
            return Err(UpdateProblem::Corrupted);
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        }
        let path = HSTRING::from(file.as_os_str());
        let params = HSTRING::from(super::WINDOWS_UPDATE_ARGS);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(path.as_ptr()),
            lpParameters: PCWSTR(params.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
            drop(locked_file);
            if e.code() == ERROR_CANCELLED.to_hresult() {
                return Err(UpdateProblem::Declined);
            }
            return Err(UpdateProblem::Install {
                detail: format!("can't start the installer: {e}"),
            });
        }
        info!("the installer is running");
        if info.hProcess.is_invalid() {
            drop(locked_file);
            return Ok(Done::InstallerExited);
        }
        let mut code = 0u32;
        unsafe {
            WaitForSingleObject(info.hProcess, INFINITE);
            let _ = GetExitCodeProcess(info.hProcess, &mut code);
            let _ = CloseHandle(info.hProcess);
        }
        drop(locked_file);
        match code {
            0 => Ok(Done::InstallerExited),
            ERROR_ELEVATION_REQUIRED => Err(UpdateProblem::Declined),
            c => {
                warn!(code = c, "the installer failed");
                Err(UpdateProblem::Install {
                    detail: format!("the installer exited with code {c}"),
                })
            }
        }
    }

    pub(super) fn open(url: &str) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let r = ShellExecuteW(
                None,
                w!("open"),
                &HSTRING::from(url),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
            if r.0 as usize <= 32 {
                warn!("can't open {url} ({})", r.0 as usize);
            }
        }
    }
}

#[cfg(any(target_os = "macos", test))]
fn parse_designated_requirement(stdout: &str) -> Option<String> {
    stdout.lines().find_map(|line| {
        let trimmed = line.trim();
        let without_hash = trimmed.strip_prefix('#').map_or(trimmed, str::trim_start);
        let expr = without_hash.strip_prefix("designated =>")?.trim();
        (!expr.is_empty()).then(|| expr.to_owned())
    })
}

#[cfg(any(target_os = "macos", test))]
fn is_ad_hoc_requirement(req: &str) -> bool {
    req.contains("cdhash")
}

#[cfg(any(target_os = "macos", test))]
fn is_signature_downgrade(current: Option<&str>, staged: Option<&str>) -> bool {
    let Some(c) = current else {
        return false;
    };
    if is_ad_hoc_requirement(c) {
        return false;
    }
    match staged {
        None => true,
        Some(s) => is_ad_hoc_requirement(s),
    }
}

#[cfg(any(target_os = "macos", test))]
fn requirements_go_stale(current: Option<&str>, staged: Option<&str>) -> bool {
    match (current, staged) {
        (Some(a), Some(b)) => a != b,
        _ => true,
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use tracing::{info, warn};

    use super::{
        Done, UpdateProblem, after_exit, is_signature_downgrade, parse_designated_requirement,
        requirements_go_stale,
    };

    pub(super) const STAGED: &str = ".AirhandPlus-update-";
    pub(super) const OLD: &str = ".AirhandPlus-old-";

    fn failed(what: &str, e: impl std::fmt::Display) -> UpdateProblem {
        UpdateProblem::Install {
            detail: format!("{what}: {e}"),
        }
    }

    fn run(cmd: &mut Command) -> Result<(), UpdateProblem> {
        let out = cmd.output().map_err(|e| failed(&format!("{cmd:?}"), e))?;
        if out.status.success() {
            return Ok(());
        }
        Err(failed(
            &format!("{cmd:?}"),
            format!(
                "{} {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        ))
    }

    fn writable(p: &Path) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else {
            return false;
        };
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    }

    fn find_app(mnt: &Path) -> Result<PathBuf, UpdateProblem> {
        let app = std::fs::read_dir(mnt)
            .map_err(|e| failed("can't read the disk image", e))?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension() == Some(OsStr::new("app")))
            .ok_or_else(|| failed("the disk image", "no app inside"))?;
        let out = Command::new("/usr/bin/plutil")
            .args(["-extract", "CFBundleIdentifier", "raw", "-o", "-"])
            .arg(app.join("Contents/Info.plist"))
            .output()
            .map_err(|e| failed("plutil", e))?;
        let id = String::from_utf8_lossy(&out.stdout);
        if id.trim() != crate::config::BUNDLE_ID {
            return Err(failed(
                "the disk image",
                format!("unexpected app {}", id.trim()),
            ));
        }
        Ok(app)
    }

    pub(super) fn replace(
        app: &Path,
        dmg: &Path,
        expected: &[u8; 32],
    ) -> Result<Done, UpdateProblem> {
        let parent = app.parent().ok_or(UpdateProblem::NoPermission)?;
        if !writable(parent) || !writable(app) {
            return Err(UpdateProblem::NoPermission);
        }
        let mut dmg_file = std::fs::File::open(dmg).map_err(|e| failed("disk image", e))?;
        let got = super::hash_file_sha256(&mut dmg_file)
            .map_err(|e| failed("hash disk image", e))?;
        if &got != expected {
            return Err(UpdateProblem::Corrupted);
        }
        drop(dmg_file);
        let work = dmg
            .parent()
            .ok_or_else(|| failed("download", "no folder"))?;
        let mnt = work.join("mnt");
        std::fs::create_dir(&mnt).map_err(|e| failed("mount point", e))?;
        run(Command::new("/usr/bin/hdiutil")
            .args([
                "attach",
                "-nobrowse",
                "-noautoopen",
                "-readonly",
                "-quiet",
                "-mountpoint",
            ])
            .arg(&mnt)
            .arg(dmg))?;
        let tag = format!("{:016x}", rand::random::<u64>());
        let staged = parent.join(format!("{STAGED}{tag}.app"));
        let copied = find_app(&mnt)
            .and_then(|src| run(Command::new("/usr/bin/ditto").arg(src).arg(&staged)));
        let _ = Command::new("/usr/bin/hdiutil")
            .args(["detach", "-quiet", "-force"])
            .arg(&mnt)
            .status();
        if let Err(e) = copied {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(e);
        }
        if codesign_valid(app) && !codesign_valid(&staged) {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(UpdateProblem::Corrupted);
        }
        if let Some(team) = team_identifier(app)
            && team_identifier(&staged).as_deref() != Some(team.as_str())
        {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(UpdateProblem::Corrupted);
        }
        let current_req = requirement(app);
        let staged_req = requirement(&staged);
        if is_signature_downgrade(current_req.as_deref(), staged_req.as_deref()) {
            warn!(
                current = ?current_req,
                staged = ?staged_req,
                "refusing macOS update that downgrades from a certificate signature to ad-hoc/unsigned"
            );
            let _ = std::fs::remove_dir_all(&staged);
            return Err(UpdateProblem::Corrupted);
        }
        let stale = requirements_go_stale(current_req.as_deref(), staged_req.as_deref());
        let old = parent.join(format!("{OLD}{tag}.app"));
        if let Err(e) = std::fs::rename(app, &old) {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(if e.kind() == std::io::ErrorKind::PermissionDenied {
                UpdateProblem::NoPermission
            } else {
                failed("can't move the old version aside", e)
            });
        }
        if let Err(e) = std::fs::rename(&staged, app) {
            let _ = std::fs::rename(&old, app);
            let _ = std::fs::remove_dir_all(&staged);
            return Err(failed("can't put the new version in place", e));
        }
        info!(stale, "replaced {}", app.display());
        let reset = if stale {
            OsStr::new(crate::config::BUNDLE_ID)
        } else {
            OsStr::new("")
        };
        after_exit(
            r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; [ -z "$4" ] || /usr/bin/tccutil reset All "$4"; rm -rf "$2"; exec /usr/bin/open "$3""#,
            &[old.as_os_str(), app.as_os_str(), reset],
        )?;
        Ok(Done::Restart)
    }

    fn codesign_valid(app: &Path) -> bool {
        Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(app)
            .output()
            .is_ok_and(|o| o.status.success())
    }

    fn team_identifier(app: &Path) -> Option<String> {
        let out = Command::new("/usr/bin/codesign")
            .args(["-dv", "--verbose=2"])
            .arg(app)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        stderr.lines().find_map(|line| {
            let team = line.trim().strip_prefix("TeamIdentifier=")?.trim();
            (!team.is_empty() && team != "not set").then(|| team.to_owned())
        })
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn permissions_go_stale(app: &Path, new: &Path) -> bool {
        requirements_go_stale(requirement(app).as_deref(), requirement(new).as_deref())
    }

    fn requirement(app: &Path) -> Option<String> {
        let out = Command::new("/usr/bin/codesign")
            .args(["-d", "-r-"])
            .arg(app)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        parse_designated_requirement(&String::from_utf8_lossy(&out.stdout))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn make_app(dir: &Path, name: &str, marker: &str, sign: bool) -> PathBuf {
            let app = dir.join(name);
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(
                app.join("Contents/Info.plist"),
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>app.airhandplus.update-test</string>
<key>CFBundleExecutable</key><string>x</string><key>CFBundleShortVersionString</key><string>{marker}</string></dict></plist>"#
                ),
            )
            .unwrap();
            let exe = app.join("Contents/MacOS/x");
            if sign {
                std::fs::copy("/usr/bin/true", &exe).unwrap();
                run(Command::new("/usr/bin/codesign")
                    .args(["-s", "-", "-f"])
                    .arg(&app))
                .unwrap();
            } else {
                std::fs::write(&exe, "#!/bin/sh\n").unwrap();
            }
            app
        }

        #[test]
        fn ad_hoc_permissions_go_stale_across_versions() {
            let dir =
                std::env::temp_dir().join(format!("airhand-update-test-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let a = make_app(&dir, "A.app", "1.0", true);
            let b = make_app(&dir, "B.app", "2.0", true);
            let unsigned = make_app(&dir, "C.app", "3.0", false);
            assert!(requirement(&a).is_some_and(|r| r.contains("cdhash")));
            assert!(permissions_go_stale(&a, &b));
            assert!(!permissions_go_stale(&a, &a));
            assert!(requirement(&unsigned).is_none());
            assert!(permissions_go_stale(&a, &unsigned));
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
}

#[cfg(test)]
mod macos_signature_tests {
    use super::*;

    const ADHOC_V1: &str = r#"cdhash H"001ea6d426ca1fac813381682e7c4df1e5881590""#;
    const ADHOC_V2: &str = r#"cdhash H"346096e3570266cf57cfd9d14ad4d89f67e3bdbd""#;
    const SELF_SIGNED_A: &str =
        r#"identifier "app.airhandplus.client" and certificate leaf = H"1f6e11350e43b6fb8194f46a62cf96215967f08c""#;
    const SELF_SIGNED_B: &str =
        r#"identifier "app.airhandplus.client" and certificate leaf = H"8f91f55ba1b09414250a4eba77c5370be81ae910""#;
    const DEV_ID_A: &str = r#"identifier "app.airhandplus.client" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] /* exists */ and certificate leaf[field.1.2.840.113635.100.6.1.13] /* exists */ and certificate leaf[subject.OU] = TEAM123456"#;

    #[test]
    fn parses_explicit_and_implicit_designated_requirements() {
        assert_eq!(
            parse_designated_requirement(&format!("designated => {SELF_SIGNED_A}\n")),
            Some(SELF_SIGNED_A.to_string())
        );
        assert_eq!(
            parse_designated_requirement(&format!("Executable=/Applications/Airhand Plus.app/Contents/MacOS/airhand-plus\n# designated => {ADHOC_V1}\n")),
            Some(ADHOC_V1.to_string())
        );
        assert_eq!(
            parse_designated_requirement(&format!("  #   designated =>   {DEV_ID_A}  \n")),
            Some(DEV_ID_A.to_string())
        );
        assert_eq!(parse_designated_requirement(""), None);
        assert_eq!(parse_designated_requirement("designated =>   \n"), None);
        assert_eq!(parse_designated_requirement("Executable=/usr/bin/true\n"), None);
    }

    #[test]
    fn detects_when_tcc_permissions_go_stale() {
        assert!(requirements_go_stale(Some(ADHOC_V1), Some(ADHOC_V2)));
        assert!(requirements_go_stale(Some(ADHOC_V1), Some(SELF_SIGNED_A)));
        assert!(!requirements_go_stale(Some(SELF_SIGNED_A), Some(SELF_SIGNED_A)));
        assert!(requirements_go_stale(Some(SELF_SIGNED_A), Some(SELF_SIGNED_B)));
        assert!(requirements_go_stale(Some(SELF_SIGNED_A), Some(DEV_ID_A)));
        assert!(!requirements_go_stale(Some(DEV_ID_A), Some(DEV_ID_A)));
        assert!(requirements_go_stale(None, Some(SELF_SIGNED_A)));
        assert!(requirements_go_stale(Some(SELF_SIGNED_A), None));
    }

    #[test]
    fn rejects_downgrade_from_certificate_signed_to_adhoc_or_unsigned() {
        assert!(!is_signature_downgrade(Some(ADHOC_V1), Some(ADHOC_V2)));
        assert!(!is_signature_downgrade(Some(ADHOC_V1), Some(SELF_SIGNED_A)));
        assert!(!is_signature_downgrade(Some(ADHOC_V1), Some(DEV_ID_A)));
        assert!(!is_signature_downgrade(Some(SELF_SIGNED_A), Some(SELF_SIGNED_A)));
        assert!(!is_signature_downgrade(Some(SELF_SIGNED_A), Some(DEV_ID_A)));
        assert!(!is_signature_downgrade(Some(DEV_ID_A), Some(DEV_ID_A)));
        assert!(!is_signature_downgrade(None, Some(ADHOC_V1)));
        assert!(is_signature_downgrade(Some(SELF_SIGNED_A), Some(ADHOC_V1)));
        assert!(is_signature_downgrade(Some(SELF_SIGNED_A), None));
        assert!(is_signature_downgrade(Some(DEV_ID_A), Some(ADHOC_V1)));
        assert!(is_signature_downgrade(Some(DEV_ID_A), None));
    }
}

#[cfg(test)]
mod windows_update_tests {
    use super::WINDOWS_UPDATE_ARGS;

    #[test]
    fn windows_update_args_use_silent_update_mode() {
        let args: Vec<&str> = WINDOWS_UPDATE_ARGS.split_whitespace().collect();
        assert!(args.contains(&"/S"));
        assert!(args.contains(&"/UPDATE"));
        assert!(!args.contains(&"/P"));
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::path::Path;
    use std::process::Command;

    use tracing::info;

    use super::{Done, UpdateProblem, after_exit};

    const PKEXEC_DISMISSED: i32 = 126;
    const PKEXEC_NOT_AUTHORIZED: i32 = 127;

    pub(super) fn install(
        exe: &Path,
        deb: &Path,
        expected: &[u8; 32],
    ) -> Result<Done, UpdateProblem> {
        let expected_hex: String = expected.iter().map(|b| format!("{b:02x}")).collect();
        let script = if Path::new("/usr/bin/apt-get").exists() {
            r#"[ -f "$1" ] && [ ! -L "$1" ]
d="$(mktemp -d /tmp/airhand-update-root.XXXXXX)"
trap 'rm -rf "$d"' EXIT
chmod 0700 "$d"
cp -- "$1" "$d/pkg.deb"
got="$(sha256sum "$d/pkg.deb" | awk '{print $1}')"
[ "$got" = "$2" ]
/usr/bin/apt-get install -y "$d/pkg.deb""#
        } else {
            r#"[ -f "$1" ] && [ ! -L "$1" ]
d="$(mktemp -d /tmp/airhand-update-root.XXXXXX)"
trap 'rm -rf "$d"' EXIT
chmod 0700 "$d"
cp -- "$1" "$d/pkg.deb"
got="$(sha256sum "$d/pkg.deb" | awk '{print $1}')"
[ "$got" = "$2" ]
/usr/bin/dpkg -i "$d/pkg.deb""#
        };
        let mut cmd = Command::new("pkexec");
        cmd.args(["/bin/sh", "-eu", "-c", script, "sh"])
            .arg(deb)
            .arg(&expected_hex);
        let status = cmd.status().map_err(|e| UpdateProblem::Install {
            detail: format!("can't run pkexec: {e}"),
        })?;
        match status.code() {
            Some(0) => {}
            Some(PKEXEC_DISMISSED) => return Err(UpdateProblem::Declined),
            Some(PKEXEC_NOT_AUTHORIZED) => {
                return Err(UpdateProblem::Install {
                    detail: "pkexec: not authorized (is a polkit authentication agent running?)"
                        .into(),
                });
            }
            _ => {
                return Err(UpdateProblem::Install {
                    detail: format!("installing the package failed ({status})"),
                });
            }
        }
        info!("the new package is installed");
        after_exit(
            r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; exec "$2""#,
            &[exe.as_os_str()],
        )?;
        Ok(Done::Restart)
    }
}
