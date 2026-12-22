mod install;
mod manifest;

// A legacy Ed25519 trust anchor takes precedence. Never silently replace it.
pub fn proxy_enabled() -> bool {
    manifest::PUBLIC_KEY.is_some() && RELEASE_PUBKEY.is_none()
}

pub fn normalize_proxy(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return Some(String::new());
    }
    let rest = value.strip_prefix("https://")?;
    let authority = rest.split('/').next()?;
    if value.len() > 512
        || authority.is_empty()
        || authority.ends_with(':')
        || !rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:[]/_~".contains(&b))
        || rest.split('/').any(|part| matches!(part, "." | ".."))
    {
        return None;
    }
    let url = tauri::Url::parse(value).ok()?;
    if !url.has_host() || url.port() == Some(0) || url.path().contains([':', '[', ']']) {
        return None;
    }
    let prefix = format!("{}/", value.trim_end_matches('/'));
    (prefix.len() <= 512).then_some(prefix)
}

fn checked_release(agent: &ureq::Agent, repo: &str, channel: Channel, current: &Version, proxy: &str)
    -> Result<Option<Release>, UpdateProblem>
{
    if !proxy.is_empty() && (!proxy_enabled() || normalize_proxy(proxy).as_deref() != Some(proxy)) {
        return Err(UpdateProblem::Corrupted);
    }
    let list = install::releases(agent, repo, channel, proxy)
        .map_err(|detail| UpdateProblem::Network { detail })?;
    let Some(candidate) = pick(list, channel, current, repo, ASSET_SUFFIX) else { return Ok(None) };
    if !proxy_enabled() { return Ok(Some(candidate)); }
    let url = format!("{proxy}https://github.com/{repo}/releases/download/v{}/Airhand-update.json", candidate.version);
    let text = install::fetch_manifest(agent, &url)?;
    manifest::verify(&text, manifest::PUBLIC_KEY.ok_or(UpdateProblem::Corrupted)?, repo,
        &candidate, ASSET_SUFFIX, proxy).map(Some).ok_or(UpdateProblem::Corrupted)
}


use std::sync::mpsc;
use std::time::{Duration, Instant};

use semver::Version;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::status::StatusHub;

pub use install::{Target, open_external_url, open_url};

pub const REPO: Option<&str> = match option_env!("AIRHAND_UPDATE_REPO") {
    Some(r) if !r.is_empty() => Some(r),
    _ => None,
};

pub const RELEASE_PUBKEY: Option<&str> = match option_env!("AIRHAND_UPDATE_PUBKEY") {
    Some(k) if !k.is_empty() => Some(k),
    _ => None,
};

const _: () = assert!(
    match REPO {
        Some(r) => repo_is_valid(r),
        None => true,
    },
    "AIRHAND_UPDATE_REPO must be a GitHub repository like sqlpxc/airhand"
);

const _: () = assert!(
    match RELEASE_PUBKEY {
        Some(k) => pubkey_is_valid(k),
        None => true,
    },
    "AIRHAND_UPDATE_PUBKEY must be a 64-character hex Ed25519 public key"
);

const fn repo_is_valid(s: &str) -> bool {
    let b = s.as_bytes();
    let (mut i, mut slashes, mut part) = (0, 0, 0);
    while i < b.len() {
        let c = b[i];
        if c == b'/' {
            if part == 0 {
                return false;
            }
            slashes += 1;
            part = 0;
        } else if c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c == b'.' {
            part += 1;
        } else {
            return false;
        }
        i += 1;
    }
    slashes == 1 && part > 0
}

const fn pubkey_is_valid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 64 {
        return false;
    }
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_hexdigit() {
            return false;
        }
        i += 1;
    }
    true
}

pub(crate) fn release_pubkey_bytes() -> Option<[u8; 32]> {
    RELEASE_PUBKEY.and_then(|s| airhand_link::secure::unhex32(&s.to_ascii_lowercase()))
}

pub const ASSET_SUFFIX: &str = if cfg!(windows) {
    "windows-x64-setup.exe"
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    "macos-arm64.dmg"
} else if cfg!(target_os = "macos") {
    "macos-x64.dmg"
} else if cfg!(target_arch = "aarch64") {
    "linux-arm64.deb"
} else {
    "linux-x64.deb"
};

const FIRST_CHECK: Duration = Duration::from_secs(60);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Channel {
    #[default]
    Stable,
    Prerelease,
}

impl Channel {
    pub fn code(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Prerelease => "prerelease",
        }
    }

    pub fn from_code(code: &str) -> Option<Channel> {
        match code.trim() {
            "stable" => Some(Channel::Stable),
            "prerelease" => Some(Channel::Prerelease),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub version: String,
    pub prerelease: bool,
    pub page: String,
    #[serde(skip)]
    pub asset: Asset,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: Option<[u8; 32]>,
    pub sums: Option<String>,
    pub sums_sig: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available {
        release: Release,
    },
    Downloading {
        release: Release,
        received: u64,
        total: u64,
    },
    Installing {
        release: Release,
    },
    Failed {
        problem: UpdateProblem,
        release: Option<Release>,
    },
}

impl UpdateState {
    pub fn release(&self) -> Option<&Release> {
        match self {
            UpdateState::Available { release }
            | UpdateState::Downloading { release, .. }
            | UpdateState::Installing { release } => Some(release),
            UpdateState::Failed { release, .. } => release.as_ref(),
            UpdateState::Idle | UpdateState::Checking | UpdateState::UpToDate => None,
        }
    }

    pub fn busy(&self) -> bool {
        matches!(
            self,
            UpdateState::Checking
                | UpdateState::Downloading { .. }
                | UpdateState::Installing { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum UpdateProblem {
    /// 连不上 GitHub、GitHub 回答了错误（`detail`：技术信息，英文）
    Network { detail: String },
    /// 下载下来的文件和发布时记下的校验值对不上（或者没有校验值）：不装
    Corrupted,
    /// 用户在系统的提示里没有允许（Windows 的用户账户控制、Linux 的管理员密码）
    Declined,
    /// 没有权限换掉现在的 Airhand（macOS：放在了普通用户写不了的地方）
    NoPermission,
    /// 安装失败（`detail`：技术信息，英文）
    Install { detail: String },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    pub enabled: bool,
    pub current: String,
    pub channel: Channel,
    pub auto_check: bool,
    pub proxy: Option<String>,
    pub can_install: bool,
    #[serde(flatten)]
    pub state: UpdateState,
}

#[derive(Debug, Deserialize)]
pub struct GhRelease {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
pub struct GhAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub digest: Option<String>,
}

pub fn parse_tag(tag: &str) -> Option<Version> {
    Version::parse(tag.trim().strip_prefix('v')?).ok()
}

fn parse_digest(d: &str) -> Option<[u8; 32]> {
    let hex = d.trim().strip_prefix("sha256:")?;
    airhand_link::secure::unhex32(&hex.to_ascii_lowercase())
}

pub fn pick(
    releases: Vec<GhRelease>,
    channel: Channel,
    current: &Version,
    repo: &str,
    suffix: &str,
) -> Option<Release> {
    let download = format!("https://github.com/{repo}/releases/download/");
    let page = format!("https://github.com/{repo}/releases/");
    releases
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let v = parse_tag(&r.tag_name)?;
            let pre = r.prerelease || !v.pre.is_empty();
            if (channel == Channel::Stable && pre) || v <= *current {
                return None;
            }
            let name = format!("AirhandPlus_{v}_{suffix}");
            let a = r.assets.iter().find(|a| a.name == name)?;
            if !a.browser_download_url.starts_with(&download) {
                return None;
            }
            let sums = r
                .assets
                .iter()
                .find(|a| {
                    a.name == "SHA256SUMS.txt" && a.browser_download_url.starts_with(&download)
                })
                .map(|a| a.browser_download_url.clone());
            let sums_sig = r
                .assets
                .iter()
                .find(|a| {
                    a.name == "SHA256SUMS.txt.sig"
                        && a.browser_download_url.starts_with(&download)
                })
                .map(|a| a.browser_download_url.clone());
            let release = Release {
                version: v.to_string(),
                prerelease: pre,
                page: if r.html_url.starts_with(&page) {
                    r.html_url.clone()
                } else {
                    format!("https://github.com/{repo}/releases/tag/{}", r.tag_name)
                },
                asset: Asset {
                    name,
                    url: a.browser_download_url.clone(),
                    size: a.size,
                    sha256: a.digest.as_deref().and_then(parse_digest),
                    sums,
                    sums_sig,
                },
            };
            Some((v, release))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, r)| r)
}

pub fn sum_of(sums: &str, name: &str) -> Option<[u8; 32]> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.trim().split_once(char::is_whitespace)?;
        (file.trim().trim_start_matches('*') == name)
            .then(|| airhand_link::secure::unhex32(&hash.to_ascii_lowercase()))
            .flatten()
    })
}

pub fn verify_sums_signature(pubkey: &[u8; 32], sums: &[u8], sig_raw: &[u8]) -> bool {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use ring::signature::{ED25519, UnparsedPublicKey};

    let mut decoded = [0u8; 64];
    let sig_bytes: &[u8] = if sig_raw.len() == 64 {
        sig_raw
    } else if let Ok(text) = std::str::from_utf8(sig_raw) {
        let trimmed = text.trim();
        if trimmed.len() == 128 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            for (i, chunk) in trimmed.as_bytes().as_chunks::<2>().0.iter().enumerate() {
                let Ok(s) = std::str::from_utf8(chunk) else {
                    return false;
                };
                let Ok(b) = u8::from_str_radix(s, 16) else {
                    return false;
                };
                decoded[i] = b;
            }
            &decoded
        } else if let Ok(v) = STANDARD.decode(trimmed)
            && v.len() == 64
        {
            decoded.copy_from_slice(&v);
            &decoded
        } else {
            return false;
        }
    } else {
        return false;
    };
    UnparsedPublicKey::new(&ED25519, pubkey)
        .verify(sums, sig_bytes)
        .is_ok()
}

enum Cmd {
    Check { manual: bool },
    Install,
    Recheck,
    Auto,
}

pub struct Updater {
    tx: mpsc::Sender<Cmd>,
    hub: StatusHub,
}

impl Updater {
    pub fn check(&self) {
        let _ = self.tx.send(Cmd::Check { manual: true });
    }

    pub fn install(&self) {
        let st = self.hub.borrow().update.clone();
        let no_permission = matches!(
            st.state,
            UpdateState::Failed {
                problem: UpdateProblem::NoPermission,
                ..
            }
        );
        if !st.can_install || no_permission {
            open_url(&page_of(st.state.release()));
            return;
        }
        let _ = self.tx.send(Cmd::Install);
    }

    pub fn set_proxy(&self, value: &str) -> bool {
        let Some(proxy) = normalize_proxy(value) else { return false };
        if !proxy_enabled() || self.hub.borrow().update.state.busy() { return false; }
        self.hub.send_modify(|s| {
            s.update.proxy = Some(proxy);
            s.update.state = UpdateState::Idle;
        });
        self.check();
        true
    }

    pub fn set_channel(&self, channel: Channel) {
        let changed = self.hub.send_if_modified(|s| {
            let changed = s.update.channel != channel;
            s.update.channel = channel;
            changed
        });
        if changed {
            info!(channel = channel.code(), "update channel changed");
            let _ = self.tx.send(Cmd::Recheck);
        }
    }

    pub fn set_auto_check(&self, on: bool) {
        let changed = self.hub.send_if_modified(|s| {
            let changed = s.update.auto_check != on;
            s.update.auto_check = on;
            changed
        });
        if changed {
            info!(on, "automatic update check changed");
            let _ = self.tx.send(Cmd::Auto);
        }
    }

    pub fn open_page(&self) {
        let st = self.hub.borrow().update.clone();
        open_url(&page_of(st.state.release()));
    }
}

fn page_of(release: Option<&Release>) -> String {
    match (release, REPO) {
        (Some(r), _) => r.page.clone(),
        (None, Some(repo)) => format!("https://github.com/{repo}/releases"),
        (None, None) => String::new(),
    }
}

pub fn initial(target: &Target) -> UpdateStatus {
    let s = crate::config::settings();
    UpdateStatus {
        enabled: REPO.is_some(),
        current: crate::config::VERSION.to_string(),
        channel: s.update_channel,
        auto_check: s.check_updates,
        proxy: proxy_enabled().then(|| s.update_proxy.clone()),
        can_install: target.can_install(),
        state: UpdateState::Idle,
    }
}

pub fn start(
    hub: StatusHub,
    target: Target,
    restart: impl Fn() + Send + 'static,
) -> Option<Updater> {
    let repo = REPO?;
    let (tx, rx) = mpsc::channel();
    let worker = Worker {
        hub: hub.clone(),
        repo,
        target,
        restart: Box::new(restart),
    };
    let spawned = std::thread::Builder::new()
        .name("airhand-plus-update".into())
        .spawn(move || worker.run(rx));
    if let Err(e) = spawned {
        warn!("can't start the updater: {e}");
        return None;
    }
    Some(Updater { tx, hub })
}

struct Worker {
    hub: StatusHub,
    repo: &'static str,
    target: Target,
    restart: Box<dyn Fn() + Send>,
}

impl Worker {
    fn run(self, rx: mpsc::Receiver<Cmd>) {
        let mut next = Instant::now() + FIRST_CHECK;
        let mut swept = false;
        let mut declined = None;
        loop {
            let auto = self.hub.borrow().update.auto_check;
            let wait = if auto {
                next.saturating_duration_since(Instant::now())
            } else {
                CHECK_EVERY
            };
            let cmd = match rx.recv_timeout(wait) {
                Ok(cmd) => Some(cmd),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            };
            if !swept && (cmd.is_some() || Instant::now() >= next) {
                swept = true;
                install::sweep(&self.target);
            }
            match cmd {
                Some(Cmd::Check { manual }) => {
                    if self.hub.borrow().update.state == UpdateState::Idle { declined = None; }
                    self.check(manual);
                }
                Some(Cmd::Install) => self.install(&mut declined),
                Some(Cmd::Recheck) => {
                    let st = self.hub.borrow().update.clone();
                    if !st.state.busy() {
                        if st.auto_check || st.state != UpdateState::Idle {
                            self.check(false);
                        } else {
                            self.set(UpdateState::Idle);
                        }
                    }
                }
                Some(Cmd::Auto) => next = next.min(Instant::now() + Duration::from_secs(5)),
                None if auto => {
                    next = Instant::now() + CHECK_EVERY;
                    if !self.hub.borrow().update.state.busy() {
                        self.check(false);
                    }
                }
                None => {}
            }
        }
    }

    fn set(&self, state: UpdateState) {
        self.hub.send_if_modified(|s| {
            let changed = s.update.state != state;
            s.update.state = state;
            changed
        });
    }

    fn check(&self, manual: bool) {
        let before = self.hub.borrow().update.state.clone();
        if matches!(
            before,
            UpdateState::Downloading { .. } | UpdateState::Installing { .. }
        ) {
            return;
        }
        let channel = self.hub.borrow().update.channel;
        self.set(UpdateState::Checking);
        let current = Version::parse(crate::config::VERSION).expect("CARGO_PKG_VERSION is semver");
        let agent = install::agent();
        let proxy = self.hub.borrow().update.proxy.clone().unwrap_or_default();
        match checked_release(&agent, self.repo, channel, &current, &proxy) {
            Ok(found) => {
                match &found {
                    Some(r) => info!(version = r.version, "a new version is available"),
                    None => info!(channel = channel.code(), "Airhand Plus is up to date"),
                }
                if self.hub.borrow().update.channel != channel {
                    return;
                }
                self.set(match found {
                    Some(release) => UpdateState::Available { release },
                    None => UpdateState::UpToDate,
                });
            }
            Err(problem) => {
                warn!(?problem, "checking for updates failed");
                let kept = !manual && matches!(&problem, UpdateProblem::Network { .. })
                    && matches!(
                        before,
                        UpdateState::Available { .. } | UpdateState::UpToDate
                    );
                self.set(if kept {
                    before
                } else {
                    UpdateState::Failed {
                        problem,
                        release: None,
                    }
                });
            }
        }
    }

    fn install(&self, declined: &mut Option<install::Download>) {
        let mut release = self.hub.borrow().update.state.release().cloned();
        if self.hub.borrow().update.state.busy() {
            return;
        }
        if release.is_none() {
            self.check(true);
            match &self.hub.borrow().update.state {
                UpdateState::Available { release: r } => release = Some(r.clone()),
                _ => return,
            }
        }
        let Some(release) = release else { return };
        info!(version = release.version, "downloading the update");
        let total = release.asset.size;
        self.set(UpdateState::Downloading {
            release: release.clone(),
            received: 0,
            total,
        });
        let mut shown = (0u64, Instant::now());
        let progress = |received: u64, total: u64| {
            let step = (total / 100).max(256 * 1024);
            if received < total
                && (received < shown.0 + step || shown.1.elapsed() < Duration::from_millis(300))
            {
                return;
            }
            shown = (received, Instant::now());
            self.set(UpdateState::Downloading {
                release: release.clone(),
                received,
                total,
            });
        };
        let failed = |problem: UpdateProblem| {
            warn!(?problem, "updating failed");
            self.set(UpdateState::Failed {
                problem,
                release: Some(release.clone()),
            });
        };
        struct CleanupDir(Option<std::path::PathBuf>);
        impl Drop for CleanupDir {
            fn drop(&mut self) {
                if let Some(dir) = self.0.take() {
                    let _ = std::fs::remove_dir_all(dir);
                }
            }
        }

        let (file, expected) = match declined.take().and_then(|d| d.reuse(&release.asset)) {
            Some(saved) => (saved.path, saved.expected),
            None => match install::download(&install::agent(), &release.asset, progress) {
                Ok(res) => res,
                Err(p) => return failed(p),
            },
        };
        let mut cleanup = CleanupDir(file.parent().map(std::path::PathBuf::from));
        info!(version = release.version, "installing the update");
        self.set(UpdateState::Installing {
            release: release.clone(),
        });
        match install::install(&self.target, &file, &expected) {
            Ok(install::Done::Restart) => {
                info!("the new version is in place, restarting");
                (self.restart)();
            }
            Ok(install::Done::InstallerExited) => {
                info!("the installer finished");
                self.check(false);
            }
            Err(UpdateProblem::Declined) => {
                cleanup.0 = None;
                *declined = Some(install::Download {
                    path: file,
                    asset: release.asset.clone(),
                    expected,
                });
                failed(UpdateProblem::Declined);
            }
            Err(p) => failed(p),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPO: &str = "sqlpxc/airhand";
    const SUFFIX: &str = "windows-x64-setup.exe";

    fn release(tag: &str, prerelease: bool, with_asset: bool) -> GhRelease {
        let v = tag.trim_start_matches('v');
        let mut assets = vec![GhAsset {
            name: "SHA256SUMS.txt".into(),
            browser_download_url: format!(
                "https://github.com/{REPO}/releases/download/{tag}/SHA256SUMS.txt"
            ),
            size: 100,
            digest: None,
        }];
        if with_asset {
            assets.push(GhAsset {
                name: format!("AirhandPlus_{v}_{SUFFIX}"),
                browser_download_url: format!(
                    "https://github.com/{REPO}/releases/download/{tag}/AirhandPlus_{v}_{SUFFIX}"
                ),
                size: 4_000_000,
                digest: Some(format!("sha256:{}", "AB".repeat(32))),
            });
        }
        GhRelease {
            tag_name: tag.into(),
            draft: false,
            prerelease,
            html_url: format!("https://github.com/{REPO}/releases/tag/{tag}"),
            assets,
        }
    }

    fn list() -> Vec<GhRelease> {
        vec![
            release("v0.4.1-rc.4", true, true),
            release("v0.4.1-rc.10", true, true),
            release("v0.4.0", false, true),
            release("v0.4.0-rc.5", true, true),
            release("v0.3.1", false, true),
        ]
    }

    fn picked(list: Vec<GhRelease>, channel: Channel, current: &str) -> Option<String> {
        pick(
            list,
            channel,
            &Version::parse(current).unwrap(),
            REPO,
            SUFFIX,
        )
        .map(|r| r.version)
    }

    #[test]
    fn stable_channel_only_takes_releases() {
        assert_eq!(
            picked(list(), Channel::Stable, "0.3.1"),
            Some("0.4.0".into())
        );
        assert_eq!(picked(list(), Channel::Stable, "0.4.0"), None);
        assert_eq!(picked(list(), Channel::Stable, "0.4.1-rc.4"), None);
    }

    #[test]
    fn prerelease_channel_takes_the_newest() {
        assert_eq!(
            picked(list(), Channel::Prerelease, "0.4.0"),
            Some("0.4.1-rc.10".into())
        );
        assert_eq!(picked(list(), Channel::Prerelease, "0.4.1-rc.10"), None);
        let mut l = list();
        l.push(release("v0.4.1", false, true));
        assert_eq!(
            picked(l, Channel::Prerelease, "0.4.1-rc.10"),
            Some("0.4.1".into())
        );
    }

    #[test]
    fn skips_drafts_odd_tags_and_releases_without_the_installer() {
        let mut draft = release("v0.5.0", false, true);
        draft.draft = true;
        let unmarked = release("v0.4.2-rc.1", false, true);
        let l = vec![
            draft,
            unmarked,
            release("nightly", false, true),
            release("v0.4.3", false, false),
            release("v0.4.1", false, true),
        ];
        assert_eq!(picked(l, Channel::Stable, "0.4.0"), Some("0.4.1".into()));
    }

    #[test]
    fn asset_must_come_from_the_repo() {
        let mut r = release("v0.4.1", false, true);
        r.assets[1].browser_download_url = "https://example.com/Airhand.exe".into();
        assert_eq!(picked(vec![r], Channel::Stable, "0.4.0"), None);
    }

    #[test]
    fn picked_release_details() {
        let r = pick(
            vec![release("v0.4.1", false, true)],
            Channel::Stable,
            &Version::parse("0.4.0").unwrap(),
            REPO,
            SUFFIX,
        )
        .unwrap();
        assert!(!r.prerelease);
        assert_eq!(
            r.page,
            format!("https://github.com/{REPO}/releases/tag/v0.4.1")
        );
        assert_eq!(r.asset.name, "AirhandPlus_0.4.1_windows-x64-setup.exe");
        assert_eq!(r.asset.size, 4_000_000);
        assert_eq!(r.asset.sha256, Some([0xab; 32]));
        assert!(r.asset.sums.unwrap().ends_with("/v0.4.1/SHA256SUMS.txt"));
    }

    #[test]
    fn github_json() {
        let json = r#"[{"tag_name":"v0.4.1-rc.4","draft":false,"prerelease":true,
            "html_url":"https://github.com/sqlpxc/airhand/releases/tag/v0.4.1-rc.4","published_at":"2026-11-28T10:09:12Z",
            "assets":[{"name":"AirhandPlus_0.4.1-rc.4_windows-x64-setup.exe","size":4331010,
            "digest":"sha256:eb9901c6be1e4a137095007aeeeb9d3d52a24fd02f3a6c13054db6291d13e714",
            "browser_download_url":"https://github.com/sqlpxc/airhand/releases/download/v0.4.1-rc.4/AirhandPlus_0.4.1-rc.4_windows-x64-setup.exe"}]}]"#;
        let list: Vec<GhRelease> = serde_json::from_str(json).unwrap();
        let r = pick(
            list,
            Channel::Prerelease,
            &Version::parse("0.4.0").unwrap(),
            REPO,
            SUFFIX,
        )
        .unwrap();
        assert_eq!(r.version, "0.4.1-rc.4");
        assert!(r.prerelease);
        assert_eq!(r.asset.sha256.unwrap()[..2], [0xeb, 0x99]);
    }

    #[test]
    fn sums_file() {
        let sums = format!(
            "{}  AirhandPlus_0.4.1_android.apk\n{}  AirhandPlus_0.4.1_windows-x64-setup.exe\n",
            "11".repeat(32),
            "CD".repeat(32)
        );
        assert_eq!(
            sum_of(&sums, "AirhandPlus_0.4.1_windows-x64-setup.exe"),
            Some([0xcd; 32])
        );
        assert_eq!(sum_of(&sums, "AirhandPlus_0.4.1_linux-x64.deb"), None);
        assert_eq!(
            sum_of(&format!("{} *a.deb", "22".repeat(32)), "a.deb"),
            Some([0x22; 32])
        );
    }

    #[test]
    fn repo_names() {
        assert!(repo_is_valid("sqlpxc/airhand"));
        assert!(repo_is_valid("a-b_c/d.e"));
        for bad in [
            "", "airhand", "/airhand", "sqlpxc/", "a/b/c", "a/b?c", "a b/c",
        ] {
            assert!(!repo_is_valid(bad), "{bad}");
        }
    }

    #[test]
    fn channel_codes() {
        for c in [Channel::Stable, Channel::Prerelease] {
            assert_eq!(Channel::from_code(c.code()), Some(c));
        }
        assert_eq!(Channel::from_code("beta"), None);
        assert_eq!(Channel::default(), Channel::Stable);
    }

    #[test]
    #[ignore]
    fn live() {
        let agent = install::agent();
        let old = Version::parse("0.3.0").unwrap();
        for channel in [Channel::Stable, Channel::Prerelease] {
            let list = install::releases(&agent, REPO, channel, "").unwrap();
            assert!(!list.is_empty(), "{channel:?}");
            let r = pick(list, channel, &old, REPO, ASSET_SUFFIX).unwrap();
            println!(
                "{channel:?}: {} {} {:?}",
                r.version,
                r.asset.url,
                r.asset.sha256.is_some()
            );
            assert_eq!(
                r.prerelease,
                !Version::parse(&r.version).unwrap().pre.is_empty()
            );
        }
        let list = install::releases(&agent, REPO, Channel::Prerelease, "").unwrap();
        let r = pick(list, Channel::Prerelease, &old, REPO, ASSET_SUFFIX).unwrap();
        let mut last = 0;
        let (file, _) = install::download(&agent, &r.asset, |got, total| {
            assert!(got >= last && got <= total);
            last = got;
        })
        .unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().len(), r.asset.size);
        let mut by_sums = r.asset.clone();
        by_sums.sha256 = None;
        let (again, _) = install::download(&agent, &by_sums, |_, _| {}).unwrap();
        let mut wrong = r.asset.clone();
        wrong.sha256 = Some([0; 32]);
        assert_eq!(
            install::download(&agent, &wrong, |_, _| {}),
            Err(UpdateProblem::Corrupted)
        );
        for f in [file, again] {
            std::fs::remove_dir_all(f.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn status_json() {
        let st = UpdateStatus {
            enabled: true,
            current: "0.4.0".into(),
            channel: Channel::Prerelease,
            auto_check: true,
            proxy: None,
            can_install: true,
            state: UpdateState::Failed {
                problem: UpdateProblem::Network {
                    detail: "timeout".into(),
                },
                release: None,
            },
        };
        let v = serde_json::to_value(&st).unwrap();
        assert_eq!(v["state"], "failed");
        assert_eq!(v["channel"], "prerelease");
        assert_eq!(v["autoCheck"], true);
        assert_eq!(v["problem"]["kind"], "network");
        assert_eq!(v["problem"]["detail"], "timeout");
    }

    #[test]
    fn verify_sums_signature_accepts_valid_and_rejects_tampered() {
        use base64::Engine;
        use ring::signature::{Ed25519KeyPair, KeyPair};

        let kp = Ed25519KeyPair::from_seed_unchecked(&[0x42; 32]).unwrap();
        let pubkey: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();
        let sums = b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  app.deb\n";
        let sig = kp.sign(sums);

        assert!(verify_sums_signature(&pubkey, sums, sig.as_ref()));

        let hex_sig: String = sig.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        assert!(verify_sums_signature(
            &pubkey,
            sums,
            format!("  {} \n", hex_sig.to_ascii_uppercase()).as_bytes()
        ));

        let b64_sig = base64::engine::general_purpose::STANDARD.encode(sig.as_ref());
        assert!(verify_sums_signature(&pubkey, sums, b64_sig.as_bytes()));

        assert!(!verify_sums_signature(&pubkey, b"tampered", sig.as_ref()));
        let mut wrong_key = pubkey;
        wrong_key[0] ^= 0xff;
        assert!(!verify_sums_signature(&wrong_key, sums, sig.as_ref()));
        let mut bad_sig = sig.as_ref().to_vec();
        bad_sig[0] ^= 0xff;
        assert!(!verify_sums_signature(&pubkey, sums, &bad_sig));
        assert!(!verify_sums_signature(&pubkey, sums, b"not-a-signature"));
    }

    #[test]
    fn pick_populates_sums_sig_only_from_repo() {
        let mut good = release("v0.5.0", false, true);
        good.assets.push(GhAsset {
            name: "SHA256SUMS.txt.sig".into(),
            browser_download_url: format!(
                "https://github.com/{REPO}/releases/download/v0.5.0/SHA256SUMS.txt.sig"
            ),
            size: 64,
            digest: None,
        });
        let picked = pick(
            vec![good],
            Channel::Stable,
            &Version::parse("0.4.0").unwrap(),
            REPO,
            SUFFIX,
        )
        .unwrap();
        assert!(
            picked
                .asset
                .sums_sig
                .as_deref()
                .is_some_and(|u| u.ends_with("/v0.5.0/SHA256SUMS.txt.sig"))
        );

        let mut evil = release("v0.5.0", false, true);
        evil.assets.push(GhAsset {
            name: "SHA256SUMS.txt.sig".into(),
            browser_download_url: "https://evil.example.com/SHA256SUMS.txt.sig".into(),
            size: 64,
            digest: None,
        });
        let picked_evil = pick(
            vec![evil],
            Channel::Stable,
            &Version::parse("0.4.0").unwrap(),
            REPO,
            SUFFIX,
        )
        .unwrap();
        assert!(picked_evil.asset.sums_sig.is_none());
    }
}
