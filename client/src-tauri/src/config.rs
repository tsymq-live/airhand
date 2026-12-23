//! 配置。
//!
//! * 中转服务器地址和证书指纹的**默认值编译进程序**：构建时用环境变量覆盖，或者修改下面的默认值：
//!
//!   ```powershell
//!   $env:AIRHAND_SERVER="relay.example.com:4433"
//!   $env:AIRHAND_SERVER_FP="<服务器日志中打印的证书 SHA-256 指纹>"
//!   npm run tauri build
//!   ```
//!
//! * **配置文件 `config.toml`**（见 [`Settings`]）：服务器地址和指纹可以手动改，也可以在控制台里改（[`set_server`]，
//!   马上生效：被控端和控制台用新的设置重新连接，见 [`watch_link`]）；还保存着服务器分配的控制码
//!   （固定不变，见 `airhand_proto::signal` 的"固定控制码"）、控制台的"我的设备"（见 [`crate::devices`]），
//!   Windows 上还有开机自动启动（macOS 上是登录时自动启动的记录，见 [`autostart_default_pending`]），
//!   托盘菜单、控制台里选的界面语言（`language`，见 [`crate::i18n`]），托盘菜单或设置里切换的结束远程后锁屏（`lock_on_end`，默认关）、允许远程终端（`remote_terminal`）、不自动睡眠（`prevent_sleep`，macOS）、远程控制时暂停隔空投送（`pause_awdl`，macOS），
//!   托盘菜单、控制台里选的更新通道和要不要自动检查更新（`update_channel`、`check_updates`，见 [`crate::update`]）。所有数据都只在这一个文件里。位置（见 [`path`]）：
//!   * Windows：程序所在目录（安装目录）。为所有用户安装时文件由系统服务里的被控端维护（见 [`crate::winsvc`]），
//!     托盘进程没有写权限，控制台保存设备时经命名管道交给它写；
//!   * macOS：`~/Library/Application Support/app.airhandplus.client/`；Linux：`~/.config/airhand-plus/`。只有本账户能读写（600）。
//! * 文件由 Airhand Plus 维护，手动修改的内容和注释都会保留；手动改了设置要重新启动 Airhand Plus 才生效。
//! * 文件不存在时（第一次运行、被删掉了）按默认配置重新生成：启动时检查一次，运行中每隔几秒检查一次（[`keep_file`]），
//!   控制码、服务器设置、开机自动启动、界面语言、我的设备、记下的服务器指纹从删掉之前的内容接着用，不会丢。
//! * 没有设置服务器证书指纹时，第一次连上服务器时记下它的指纹（`[server_trust]`，见 [`FileTrust`]），
//!   之后证书变了就拒绝连接。
//! * 端到端加密（见 `airhand_proto::handshake`）：本机作为被控端的身份密钥和配对码（`[host]`）、配对过的控制端
//!   （`[[paired]]`）、控制台的身份密钥（`[controller]`，Windows 上每个账户一把），也都在这个文件里，
//!   密钥和配对码加密保存（见 [`secret`]）。

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, RwLock};
use std::time::Duration;

use airhand_link::LinkConfig;
use airhand_link::net::{MemoryTrust, Trust, TrustStore, format_fingerprint, parse_fingerprint};
use airhand_link::secure::Identity;
use airhand_proto::signal::Reclaim;
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use toml_edit::{DocumentMut, Item};
use tracing::{error, info, warn};

use crate::client_settings::{
    CustomHotkeyRule, DisplaySettings, GamepadSettings, HotkeyPassthroughSettings,
    KeyboardSettings, MacKeymapSettings, PairingRefresh, ProxyConfig, ProxyMode,
    StoredSecurityConfig, now_unix_secs,
};
use crate::i18n::Lang;

pub const DEFAULT_SERVER: &str = match option_env!("AIRHAND_SERVER") {
    Some(v) => v,
    None => "airhand.rw2.cc:4433",
};

pub const DEFAULT_SERVER_FP: &str = match option_env!("AIRHAND_SERVER_FP") {
    Some(v) => v,
    None => "",
};

const _: () = assert!(
    fingerprint_is_valid(DEFAULT_SERVER_FP),
    "AIRHAND_SERVER_FP must be the 64 hex digit fingerprint printed in the server log (`:` and spaces are allowed)"
);

const fn fingerprint_is_valid(s: &str) -> bool {
    let b = s.as_bytes();
    let (mut i, mut digits) = (0, 0);
    while i < b.len() {
        if b[i].is_ascii_hexdigit() {
            digits += 1;
        } else if !(b[i] == b':' || b[i].is_ascii_whitespace()) {
            return false;
        }
        i += 1;
    }
    digits == 0 || digits == 64
}

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg_attr(test, allow(dead_code))]
pub const FILE_NAME: &str = "config.toml";

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) const BUNDLE_ID: &str = "app.airhandplus.client";

static FROZEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const KEEP_CHECK: Duration = if cfg!(test) {
    Duration::from_millis(50)
} else {
    Duration::from_secs(3)
};

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HwEncoderPref {
    #[default]
    Auto,
    Vaapi,
    Nvenc,
    Software,
}

#[cfg(target_os = "linux")]
impl HwEncoderPref {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "vaapi" => Some(Self::Vaapi),
            "nvenc" => Some(Self::Nvenc),
            "software" | "cpu" | "off" => Some(Self::Software),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Vaapi => "vaapi",
            Self::Nvenc => "nvenc",
            Self::Software => "software",
        }
    }
}

/// 防窥策略。保留旧版的权限开关：即使同时写了自动开启，禁止也优先。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrivacyPolicy {
    Disabled,
    #[default]
    Manual,
    Automatic,
}

impl PrivacyPolicy {
    fn from_doc(doc: &DocumentMut) -> Self {
        if doc.get("privacy_mode").and_then(Item::as_bool) == Some(false) {
            Self::Disabled
        } else if doc.get("privacy_on_start").and_then(Item::as_bool) == Some(true) {
            Self::Automatic
        } else {
            Self::Manual
        }
    }

    pub const fn from_flags(privacy_mode: bool, privacy_on_start: bool) -> Self {
        if !privacy_mode {
            Self::Disabled
        } else if privacy_on_start {
            Self::Automatic
        } else {
            Self::Manual
        }
    }

    pub const fn is_allowed(self) -> bool {
        !matches!(self, Self::Disabled)
    }

    pub const fn is_automatic(self) -> bool {
        matches!(self, Self::Automatic)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub server: String,
    pub server_fp: String,
    pub autostart: bool,
    pub language: Option<Lang>,
    pub privacy_policy: PrivacyPolicy,
    #[cfg(windows)]
    pub privacy_saver: bool,
    /// 仅隐私屏保：允许 USB HID 就绪时放开本机键鼠。必须在被控端明确选择。
    #[cfg(windows)]
    pub privacy_saver_usb: bool,
    pub lock_on_end: bool,
    pub remote_terminal: bool,
    pub terminal_shell: Option<String>,
    pub prevent_sleep: bool,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub pause_awdl: bool,
    pub update_channel: crate::update::Channel,
    pub check_updates: bool,
    pub update_proxy: String,
    #[cfg(target_os = "linux")]
    pub hw_encoder: HwEncoderPref,
    #[cfg(target_os = "linux")]
    pub vaapi_device: Option<String>,
    pub display: DisplaySettings,
    pub keyboard: KeyboardSettings,
    pub gamepad: GamepadSettings,
    pub security: StoredSecurityConfig,
    pub proxy: ProxyConfig,
    pub pairing_updated_at: u64,
    pub gpu: crate::host::gpu::GpuPreference,
    saved_code: Option<(i64, String)>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            server: DEFAULT_SERVER.to_string(),
            server_fp: DEFAULT_SERVER_FP.to_string(),
            autostart: true,
            language: None,
            privacy_policy: PrivacyPolicy::Manual,
            #[cfg(windows)]
            privacy_saver: crate::host::virtual_display::saver::supported(),
            #[cfg(windows)]
            privacy_saver_usb: false,
            lock_on_end: false,
            remote_terminal: true,
            terminal_shell: None,
            prevent_sleep: false,
            pause_awdl: false,
            update_channel: crate::update::Channel::Stable,
            check_updates: true,
            update_proxy: String::new(),
            #[cfg(target_os = "linux")]
            hw_encoder: HwEncoderPref::Auto,
            #[cfg(target_os = "linux")]
            vaapi_device: None,
            display: DisplaySettings::default(),
            keyboard: KeyboardSettings::default(),
            gamepad: GamepadSettings::default(),
            security: StoredSecurityConfig::default(),
            proxy: ProxyConfig::default(),
            pairing_updated_at: 0,
            gpu: crate::host::gpu::GpuPreference::Auto,
            saved_code: None,
        }
    }
}

impl Settings {
    pub fn code(&self) -> Option<Reclaim> {
        let (code, secret) = self.saved_code.as_ref()?;
        match (u32::try_from(*code), secret::open(secret)) {
            (Ok(code), Ok(secret)) => Some(Reclaim { code, secret }),
            (_, Err(e)) => {
                warn!("can't use the saved control code ({e:#}), getting a new one");
                None
            }
            _ => {
                warn!("invalid saved control code {code}, getting a new one");
                None
            }
        }
    }
}

pub fn path() -> Option<PathBuf> {
    #[cfg(all(windows, not(test)))]
    {
        let exe = std::env::current_exe().ok()?;
        Some(exe.parent()?.join(FILE_NAME))
    }
    #[cfg(all(not(windows), not(test)))]
    {
        let base = dirs::config_dir()?;
        #[cfg(target_os = "macos")]
        let dir = base.join(BUNDLE_ID);
        #[cfg(not(target_os = "macos"))]
        let dir = base.join("airhand-plus");
        Some(dir.join(FILE_NAME))
    }
    #[cfg(test)]
    TEST_PATH.with(|p| p.borrow().clone())
}

#[cfg(test)]
thread_local! {
    static TEST_PATH: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}
#[cfg(test)]
static STOP_KEEPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn read_text() -> Option<String> {
    std::fs::read_to_string(path()?).ok()
}

pub fn persistent() -> bool {
    path().is_some()
}

pub fn settings() -> &'static Settings {
    static SETTINGS: LazyLock<Settings> = LazyLock::new(|| {
        let Some(path) = path() else {
            return Settings::default();
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => parse(&text).unwrap_or_else(|e| {
                error!("{}: {e:#}; using the defaults", path.display());
                Settings::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Settings::default(),
            Err(e) => {
                error!("can't read {}: {e}; using the defaults", path.display());
                Settings::default()
            }
        }
    });
    &SETTINGS
}

fn parse(text: &str) -> Result<Settings> {
    let doc: DocumentMut = text.parse()?;
    let mut s = Settings::default();
    if let Some(v) = doc.get("server").and_then(|v| v.as_str())
        && !v.trim().is_empty()
    {
        s.server = v.trim().to_string();
    }
    if let Some(v) = doc.get("server_fp").and_then(|v| v.as_str()) {
        s.server_fp = v.to_string();
    }
    if let Some(v) = doc.get("autostart").and_then(|v| v.as_bool()) {
        s.autostart = v;
    }
    s.privacy_policy = PrivacyPolicy::from_doc(&doc);
    #[cfg(windows)]
    if let Some(v) = doc.get("privacy_saver").and_then(|v| v.as_bool()) {
        s.privacy_saver = v;
    }
    #[cfg(windows)]
    if let Some(v) = doc.get("privacy_saver_usb").and_then(|v| v.as_bool()) {
        s.privacy_saver_usb = v;
    }
    if let Some(v) = doc.get("lock_on_end").and_then(|v| v.as_bool()) {
        s.lock_on_end = v;
    }
    if let Some(v) = doc.get("remote_terminal").and_then(|v| v.as_bool()) {
        s.remote_terminal = v;
    }
    if let Some(v) = doc.get("terminal_shell").and_then(|v| v.as_str())
        && !v.trim().is_empty()
    {
        s.terminal_shell = Some(v.trim().to_string());
    }
    if let Some(v) = doc.get("prevent_sleep").and_then(|v| v.as_bool()) {
        s.prevent_sleep = v;
    }
    if let Some(v) = doc.get("pause_awdl").and_then(|v| v.as_bool()) {
        s.pause_awdl = v;
    }
    if let Some(v) = doc.get("update_channel").and_then(|v| v.as_str()) {
        match crate::update::Channel::from_code(v) {
            Some(c) => s.update_channel = c,
            None => warn!("config.toml: unknown update_channel {v:?}, using the stable channel"),
        }
    }
    s.update_proxy = doc.get("update_proxy").and_then(Item::as_str)
        .and_then(crate::update::normalize_proxy).unwrap_or_default();
    if let Some(v) = doc.get("check_updates").and_then(|v| v.as_bool()) {
        s.check_updates = v;
    }
    if let Some(v) = doc.get("language").and_then(|v| v.as_str()) {
        s.language = Lang::from_code(v);
        if s.language.is_none() {
            warn!("config.toml: unknown language {v:?}, following the system language");
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(v) = doc.get("hw_encoder").and_then(|v| v.as_str()) {
            match HwEncoderPref::parse(v) {
                Some(p) => s.hw_encoder = p,
                None => warn!("config.toml: unknown hw_encoder {v:?}, using auto"),
            }
        }
        if let Some(v) = doc.get("vaapi_device").and_then(|v| v.as_str())
            && !v.trim().is_empty()
        {
            s.vaapi_device = Some(v.trim().to_string());
        }
    }
    if let Some(v) = doc.get("gpu").and_then(|v| v.as_str()) {
        s.gpu = crate::host::gpu::GpuPreference::parse_config_str(v);
    }
    if let Some(t) = doc.get("code").and_then(|v| v.as_table_like()) {
        let code = t.get("code").and_then(|v| v.as_integer());
        let secret = t.get("secret").and_then(|v| v.as_str());
        if let (Some(code), Some(secret)) = (code, secret) {
            s.saved_code = Some((code, secret.to_string()));
        }
    }
    if let Some(t) = doc.get("host").and_then(Item::as_table_like)
        && let Some(ts) = t.get("pairing_updated_at").and_then(Item::as_integer)
        && ts >= 0
    {
        s.pairing_updated_at = ts as u64;
    }
    s.display = parse_display(&doc);
    s.keyboard = parse_keyboard(&doc);
    s.gamepad = parse_gamepad(&doc);
    s.security = parse_security(&doc);
    s.proxy = parse_proxy(&doc);
    Ok(s)
}

static PROXY: LazyLock<RwLock<ProxyConfig>> =
    LazyLock::new(|| RwLock::new(settings().proxy.clone()));

static DISPLAY_CACHE: LazyLock<RwLock<DisplaySettings>> =
    LazyLock::new(|| RwLock::new(settings().display.clone()));

static KEYBOARD_CACHE: LazyLock<RwLock<KeyboardSettings>> =
    LazyLock::new(|| RwLock::new(settings().keyboard.clone()));

static GAMEPAD_CACHE: LazyLock<RwLock<GamepadSettings>> =
    LazyLock::new(|| RwLock::new(settings().gamepad.clone()));

static SECURITY_CACHE: LazyLock<RwLock<StoredSecurityConfig>> =
    LazyLock::new(|| RwLock::new(settings().security.clone()));

static PAIRING_UPDATED_AT: LazyLock<std::sync::atomic::AtomicU64> =
    LazyLock::new(|| std::sync::atomic::AtomicU64::new(settings().pairing_updated_at));

pub fn proxy_config() -> ProxyConfig {
    PROXY.read().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn display_settings() -> DisplaySettings {
    DISPLAY_CACHE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub fn keyboard_settings() -> KeyboardSettings {
    KEYBOARD_CACHE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub fn gamepad_settings() -> GamepadSettings {
    GAMEPAD_CACHE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub fn security_config() -> StoredSecurityConfig {
    SECURITY_CACHE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub fn pairing_updated_at() -> u64 {
    PAIRING_UPDATED_AT.load(std::sync::atomic::Ordering::Acquire)
}

static LINK: LazyLock<watch::Sender<Arc<LinkConfig>>> = LazyLock::new(|| {
    let s = settings();
    watch::Sender::new(new_link_with_proxy(&s.server, &s.server_fp, &s.proxy))
});

fn direct_hints_path() -> Option<PathBuf> {
    #[cfg(all(windows, not(test)))]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return Some(
                PathBuf::from(local)
                    .join("Airhand Plus")
                    .join("direct-hints.json"),
            );
        }
        Some(path()?.parent()?.join("direct-hints.json"))
    }
    #[cfg(all(not(windows), not(test)))]
    {
        Some(path()?.parent()?.join("direct-hints.json"))
    }
    #[cfg(test)]
    {
        None
    }
}

static DIRECT_HINTS: LazyLock<Arc<dyn airhand_link::direct::DirectPathStore>> =
    LazyLock::new(|| match direct_hints_path() {
        Some(p) => Arc::new(airhand_link::direct::FileDirectPathStore::new(p)),
        None => Arc::new(airhand_link::direct::MemoryDirectPathStore::default()),
    });

fn new_link(server: &str, fp: &str) -> Arc<LinkConfig> {
    let proxy = proxy_config();
    new_link_with_proxy(server, fp, &proxy)
}

fn new_link_with_proxy(server: &str, fp: &str, proxy: &ProxyConfig) -> Arc<LinkConfig> {
    let (name, os) = crate::sysinfo::host_identity();
    let socks5 = proxy.to_socks5_for_link(server);
    Arc::new(
        LinkConfig::new(server, fp, name.clone(), os.clone())
            .map(|l| {
                l.with_store(Arc::new(FileTrust::default()))
                    .with_socks5_proxy(socks5.clone())
                    .with_smart_tun_routing(proxy.smart_tun_routing)
                    .with_physical_only(proxy.physical_only)
                    .with_app_version(env!("CARGO_PKG_VERSION"))
                    .with_direct_path_store(Arc::clone(&DIRECT_HINTS))
            })
            .unwrap_or_else(|e| {
                error!("config.toml: invalid server_fp ({e:#}), refusing to connect");
                LinkConfig {
                    server: server.to_string(),
                    trust: Trust::Pinned([0; 32]),
                    name,
                    os,
                    auth_token: None,
                    socks5_proxy: socks5,
                    smart_tun_routing: proxy.smart_tun_routing,
                    physical_only: proxy.physical_only,
                    app_version: Some(env!("CARGO_PKG_VERSION").to_string()),
                    direct_hints: Arc::clone(&DIRECT_HINTS),
                }
            }),
    )
}

pub fn set_proxy(cfg: &ProxyConfig) -> Result<()> {
    save_proxy(cfg)?;
    apply_proxy(cfg);
    Ok(())
}

pub fn apply_proxy(cfg: &ProxyConfig) {
    *PROXY.write().unwrap_or_else(|e| e.into_inner()) = cfg.clone();
    LINK.send_if_modified(|link| {
        let next_socks = cfg.to_socks5_for_link(&link.server);
        if link.socks5_proxy == next_socks && link.smart_tun_routing == cfg.smart_tun_routing && link.physical_only == cfg.physical_only {
            return false;
        }
        info!(
            socks5 = next_socks.is_some(),
            smart_tun = cfg.smart_tun_routing,
            physical_only = cfg.physical_only,
            "Proxy or smart TUN routing settings changed, rebuilding relay link"
        );
        let choice = ServerChoice::of(link);
        *link = new_link_with_proxy(&choice.server, &choice.fingerprint, cfg);
        true
    });
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn apply_display(d: &DisplaySettings) {
    *DISPLAY_CACHE.write().unwrap_or_else(|e| e.into_inner()) = d.sanitized();
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn apply_keyboard(k: &KeyboardSettings) {
    *KEYBOARD_CACHE.write().unwrap_or_else(|e| e.into_inner()) = k.sanitized();
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn apply_gamepad(g: &GamepadSettings) {
    *GAMEPAD_CACHE.write().unwrap_or_else(|e| e.into_inner()) = g.sanitized();
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn apply_security(sec: &StoredSecurityConfig) {
    *SECURITY_CACHE.write().unwrap_or_else(|e| e.into_inner()) = sec.sanitized();
}

pub fn link() -> Arc<LinkConfig> {
    LINK.borrow().clone()
}

pub fn watch_link() -> watch::Receiver<Arc<LinkConfig>> {
    LINK.subscribe()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerChoice {
    pub server: String,
    pub fingerprint: String,
}

impl ServerChoice {
    pub fn new(server: &str, fingerprint: &str) -> Result<Self> {
        let server = server.trim();
        check_server(server)?;
        let fingerprint = parse_fingerprint(fingerprint)?
            .map(|fp| format_fingerprint(&fp))
            .unwrap_or_default();
        Ok(Self {
            server: server.to_string(),
            fingerprint,
        })
    }

    pub fn of(link: &LinkConfig) -> Self {
        Self {
            server: link.server.clone(),
            fingerprint: match &link.trust {
                Trust::Pinned(fp) => format_fingerprint(fp),
                Trust::FirstUse(_) => String::new(),
            },
        }
    }
}

fn check_server(s: &str) -> Result<()> {
    let Some((host, port)) = s.rsplit_once(':') else {
        bail!("the server address must be host:port, got {s:?}");
    };
    if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("invalid server host {host:?}");
    }
    if port.is_empty()
        || !port.bytes().all(|b| b.is_ascii_digit())
        || !port.parse::<u16>().is_ok_and(|p| p != 0)
    {
        bail!("invalid server port {port:?}");
    }
    let bracketed = host.starts_with('[');
    if bracketed != host.ends_with(']') || (!bracketed && host.contains(':')) {
        bail!("write IPv6 server addresses in brackets, like [2001:db8::1]:4433");
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerConfig {
    pub server: String,
    pub fingerprint: String,
    pub remembered: Option<String>,
    pub default_server: String,
    pub default_fingerprint: String,
}

pub fn server_config() -> ServerConfig {
    let link = link();
    let now = ServerChoice::of(&link);
    let remembered = match &link.trust {
        Trust::FirstUse(store) => store.load(&link.server).map(|fp| format_fingerprint(&fp)),
        Trust::Pinned(_) => None,
    };
    ServerConfig {
        server: now.server,
        fingerprint: now.fingerprint,
        remembered,
        default_server: DEFAULT_SERVER.trim().to_string(),
        default_fingerprint: default_fingerprint(),
    }
}

fn default_fingerprint() -> String {
    parse_fingerprint(DEFAULT_SERVER_FP)
        .ok()
        .flatten()
        .map(|fp| format_fingerprint(&fp))
        .unwrap_or_default()
}

pub fn set_server(c: &ServerChoice) -> Result<()> {
    edit(|doc| {
        put_server(doc, c);
        Ok(())
    })?;
    apply_server(c);
    Ok(())
}

pub fn apply_server(c: &ServerChoice) -> bool {
    LINK.send_if_modified(|link| {
        if ServerChoice::of(link) == *c {
            return false;
        }
        info!(
            server = %c.server,
            pinned = !c.fingerprint.is_empty(),
            "relay server settings changed"
        );
        *link = new_link(&c.server, &c.fingerprint);
        true
    })
}

fn put_server(doc: &mut DocumentMut, c: &ServerChoice) {
    if c.server == DEFAULT_SERVER.trim() {
        remove_setting(doc, "server");
    } else {
        put_setting(doc, "server", toml_edit::value(&c.server), server_note);
    }
    if c.fingerprint == default_fingerprint() {
        remove_setting(doc, "server_fp");
    } else {
        put_setting(
            doc,
            "server_fp",
            toml_edit::value(&c.fingerprint),
            server_fp_note,
        );
    }
}

fn server_note() -> String {
    tr!(
        "# 中转服务器地址 host:port（UDP），在控制台里修改时记下（点标签栏右侧的服务器状态）。删掉这一项就用编译进程序的地址\n",
        "# Relay server address host:port (UDP), saved when you change it in the console (click the server status on the right of the tab bar). Delete this line to use the address built into the program\n"
    )
}

fn server_fp_note() -> String {
    tr!(
        "# 中转服务器证书的 SHA-256 指纹，在控制台里修改时记下。\"\" 表示不固定：第一次连接时记住服务器的证书。删掉这一项就用编译进程序的指纹\n",
        "# SHA-256 fingerprint of the relay server certificate, saved when you change it in the console. \"\" means no fixed fingerprint: the server's certificate is remembered on the first connection. Delete this line to use the built-in fingerprint\n"
    )
}

pub fn pinned() -> bool {
    link().pinned()
}

#[derive(Default)]
struct FileTrust(MemoryTrust);

impl TrustStore for FileTrust {
    fn load(&self, server: &str) -> Option<[u8; 32]> {
        let fp = read_text()
            .as_deref()
            .and_then(|t| saved_trust(t, server))
            .or_else(|| self.0.load(server))?;
        self.0.save(server, fp);
        Some(fp)
    }

    fn save(&self, server: &str, fp: [u8; 32]) {
        self.0.save(server, fp);
        if let Err(e) = edit(|doc| {
            put_trust(doc, server, &fp);
            Ok(())
        }) {
            info!("can't save the server certificate fingerprint ({e:#}), keeping it in memory");
        }
    }
}

fn saved_trust(text: &str, server: &str) -> Option<[u8; 32]> {
    let doc: DocumentMut = text.parse().ok()?;
    let t = doc.get("server_trust")?.as_table_like()?;
    if t.get("server")?.as_str()?.trim() != server {
        return None;
    }
    parse_fingerprint(t.get("fp")?.as_str()?).ok()?
}

fn put_trust(doc: &mut DocumentMut, server: &str, fp: &[u8; 32]) {
    let item = doc.entry("server_trust").or_insert_with(|| {
        let mut t = toml_edit::Table::new();
        t.decor_mut().set_prefix(format!("\n{}", trust_comment()));
        Item::Table(t)
    });
    if !item.is_table() {
        *item = Item::Table(toml_edit::Table::new());
    }
    item["server"] = toml_edit::value(server);
    item["fp"] = toml_edit::value(format_fingerprint(fp));
}

fn trust_comment() -> String {
    tr!(
        "# 第一次连上中转服务器时记下的证书指纹（没有设置 server_fp 时使用）：之后服务器的证书变了就拒绝连接，防止有人冒充服务器。\n# 服务器确实换了证书时，删掉这一段（或者写上新的 server_fp），然后重新启动 Airhand Plus\n",
        "# Certificate fingerprint remembered on the first connection to the relay server (used when server_fp isn't set): if the server's certificate changes later, Airhand Plus refuses to connect, so nobody can impersonate the server.\n# If the server really got a new certificate, delete this section (or set the new server_fp) and restart Airhand Plus\n"
    )
}

fn template() -> String {
    let fp = if DEFAULT_SERVER_FP.is_empty() {
        tr!(
            "（未设置，第一次连接时记住服务器的证书）",
            "(none, the server's certificate is remembered on the first connection)"
        )
    } else {
        DEFAULT_SERVER_FP.to_string()
    };
    let server = DEFAULT_SERVER;
    #[cfg(not(windows))]
    {
        template_user(server, &fp)
    }
    #[cfg(windows)]
    {
        template_windows(server, &fp)
    }
}

#[cfg(windows)]
fn template_windows(server: &str, fp: &str) -> String {
    tr!(
        r#"# Airhand Plus 配置文件。修改后要重新启动 Airhand Plus 才生效（托盘菜单"退出"，然后再打开 Airhand Plus）。
# 这个文件由 Airhand Plus 维护（保存控制码、开机自动启动、界面语言、控制台的"我的设备"），手动修改的内容和注释都会保留。
# 不小心删掉了也没关系：Airhand Plus 会按默认配置重新生成，控制码和我的设备不会丢。

# 中转服务器地址 host:port（UDP）。不设置时使用编译进程序的地址：{server}
# 服务器地址和下面的证书指纹也可以在控制台里修改（点标签栏右侧的服务器状态），马上生效
# server = "relay.example.com:4433"

# 中转服务器证书的 SHA-256 指纹（服务器日志里打印的 64 位十六进制，可以用 : 或空格分隔）。
# 设为 "" 表示不固定指纹：第一次连接时记住服务器的证书（下面的 [server_trust]），之后证书变了就拒绝连接。不设置时使用编译进程序的指纹：{fp}
# server_fp = ""

# 开机自动启动。为所有用户安装时：开机后被控端服务自动运行（登录之前也能被控制），登录后显示托盘图标；
# 仅为当前用户安装时：这个用户登录后自动打开 Airhand Plus。托盘菜单里也可以切换
autostart = true

# 控制码：第一次连上服务器时由服务器分配，之后一直使用同一个（重启、掉线、升级都不变）。
# 托盘菜单"更换控制码"会换一个新的；删掉 code 和 secret 则下次启动时重新分配。
# secret 是取回这个控制码的凭据，用 Windows DPAPI 加密过，只有这台电脑上的 Airhand Plus 能解开
[code]
"#,
        r#"# Airhand Plus configuration. Restart Airhand Plus after editing it (tray menu "Quit", then open Airhand Plus again).
# Airhand Plus maintains this file (it saves the control code, the autostart setting, the UI language and the console's "My devices"); your edits and comments are kept.
# If it gets deleted by accident, Airhand Plus recreates it with the default settings, keeping the control code and your devices.

# Relay server address host:port (UDP). Without it the address built into the program is used: {server}
# The address and the certificate fingerprint below can also be changed in the console (click the server status on the right of the tab bar), taking effect right away
# server = "relay.example.com:4433"

# SHA-256 fingerprint of the relay server certificate (the 64 hex digits printed in the server log, `:` and spaces are allowed).
# "" means no fixed fingerprint: the server's certificate is remembered on the first connection ([server_trust] below) and a different one is refused later. Without it the built-in fingerprint is used: {fp}
# server_fp = ""

# Start with Windows. Installed for all users: the host service runs after boot (the computer can be controlled before anyone signs in),
# and the tray icon shows up after signing in. Installed just for one user: Airhand Plus opens when that user signs in. Can also be changed in the tray menu
autostart = true

# Control code: assigned by the server the first time, then always the same (across restarts, disconnects and upgrades).
# "Change control code" in the tray menu gets a new one; delete code and secret to get a new one at the next start.
# secret proves to the server that this computer owns the code. It's encrypted with Windows DPAPI, only Airhand Plus on this computer can read it
[code]
"#
    )
}

#[cfg(not(windows))]
fn template_user(server: &str, fp: &str) -> String {
    let quit = if cfg!(target_os = "macos") {
        tr!(
            "菜单栏图标的菜单里选\"退出\"",
            "\"Quit\" in the menu bar icon's menu"
        )
    } else {
        tr!("托盘菜单\"退出\"", "tray menu \"Quit\"")
    };
    tr!(
        r#"# Airhand Plus 配置文件。修改后要重新启动 Airhand Plus 才生效（{quit}，然后再打开 Airhand Plus）。
# 这个文件由 Airhand Plus 维护（保存控制码、界面语言和控制台的"我的设备"），手动修改的内容和注释都会保留。
# 不小心删掉了也没关系：Airhand Plus 会按默认配置重新生成，控制码和我的设备不会丢。
# 里面的控制码能用来控制电脑，所以只有你的账户能读写这个文件（权限 600），不要发给别人。

# 中转服务器地址 host:port（UDP）。不设置时使用编译进程序的地址：{server}
# 服务器地址和下面的证书指纹也可以在控制台里修改（点标签栏右侧的服务器状态），马上生效
# server = "relay.example.com:4433"

# 中转服务器证书的 SHA-256 指纹（服务器日志里打印的 64 位十六进制，可以用 : 或空格分隔）。
# 设为 "" 表示不固定指纹：第一次连接时记住服务器的证书（下面的 [server_trust]），之后证书变了就拒绝连接。不设置时使用编译进程序的指纹：{fp}
# server_fp = ""

# 本机的控制码：第一次连上服务器时由服务器分配，之后一直使用同一个（重启、掉线、升级都不变）。
# 菜单里"更换控制码"会换一个新的；删掉 code 和 secret 则下次启动时重新分配。
# secret 是取回这个控制码的凭据
[code]
"#,
        r#"# Airhand Plus configuration. Restart Airhand Plus after editing it ({quit}, then open Airhand Plus again).
# Airhand Plus maintains this file (it saves the control code, the UI language and the console's "My devices"); your edits and comments are kept.
# If it gets deleted by accident, Airhand Plus recreates it with the default settings, keeping the control code and your devices.
# The control codes in it can be used to control computers, so only your account can read and write it (mode 600). Don't share it.

# Relay server address host:port (UDP). Without it the address built into the program is used: {server}
# The address and the certificate fingerprint below can also be changed in the console (click the server status on the right of the tab bar), taking effect right away
# server = "relay.example.com:4433"

# SHA-256 fingerprint of the relay server certificate (the 64 hex digits printed in the server log, `:` and spaces are allowed).
# "" means no fixed fingerprint: the server's certificate is remembered on the first connection ([server_trust] below) and a different one is refused later. Without it the built-in fingerprint is used: {fp}
# server_fp = ""

# This computer's control code: assigned by the server the first time, then always the same (across restarts, disconnects and upgrades).
# "Change control code" in the menu gets a new one; delete code and secret to get a new one at the next start.
# secret proves to the server that this computer owns the code
[code]
"#
    )
}

fn devices_comment() -> String {
    #[cfg(windows)]
    let how = tr!(
        "code 用你的 Windows 账户加密过，别的账户、别的电脑解不开；手动添加时直接写 6 位数字。",
        "code is encrypted with your Windows account; other accounts and computers can't read it. To add one by hand, just write the 6 digits."
    );
    #[cfg(not(windows))]
    let how = tr!(
        "code 是对方的控制码，有了它就能控制那台电脑。",
        "code is the remote computer's control code: anyone who has it can control that computer."
    );
    tr!(
        "# 我的设备：控制台连接过的电脑，连上时自动保存（\"新建连接\"页里的\"我的设备\"，最多 50 台）。\n# {how}\n",
        "# My devices: computers the console has connected to, saved automatically (\"My devices\" on the New connection page, up to 50).\n# {how}\n"
    )
}

static LAST: Mutex<Option<String>> = Mutex::new(None);

fn last() -> MutexGuard<'static, Option<String>> {
    LAST.lock().unwrap_or_else(|e| e.into_inner())
}

fn regenerate(before: Option<&str>) -> Result<DocumentMut> {
    let mut doc: DocumentMut = template().parse()?;
    let Some(old) = before.and_then(|t| t.parse::<DocumentMut>().ok()) else {
        return Ok(doc);
    };
    if let Some(v) = old
        .get("server")
        .and_then(Item::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        put_setting(&mut doc, "server", toml_edit::value(v), server_note);
    }
    if let Some(v) = old.get("server_fp").and_then(Item::as_str) {
        put_setting(&mut doc, "server_fp", toml_edit::value(v), server_fp_note);
    }
    if let Some(on) = old.get("autostart").and_then(Item::as_bool)
        && (doc.contains_key("autostart") || cfg!(target_os = "macos"))
    {
        put_autostart(&mut doc, on);
    }
    if let Some(lang) = old
        .get("language")
        .and_then(Item::as_str)
        .and_then(Lang::from_code)
    {
        put_language(&mut doc, lang);
    }
    if let Some(on) = old.get("lock_on_end").and_then(Item::as_bool) {
        put_lock_on_end(&mut doc, on);
    }
    if let Some(on) = old.get("remote_terminal").and_then(Item::as_bool) {
        put_remote_terminal(&mut doc, on);
    }
    if old.contains_key("privacy_mode") || old.contains_key("privacy_on_start") {
        put_privacy_policy(&mut doc, PrivacyPolicy::from_doc(&old));
    }
    #[cfg(windows)]
    if let Some(on) = old.get("privacy_saver").and_then(Item::as_bool) {
        put_privacy_saver(&mut doc, on);
    }
    #[cfg(windows)]
    if let Some(on) = old.get("privacy_saver_usb").and_then(Item::as_bool) {
        put_privacy_saver_usb(&mut doc, on);
    }
    if let Some(on) = old.get("prevent_sleep").and_then(Item::as_bool) {
        put_prevent_sleep(&mut doc, on);
    }
    if let Some(on) = old.get("pause_awdl").and_then(Item::as_bool) {
        put_pause_awdl(&mut doc, on);
    }
    if let Some(c) = old
        .get("update_channel")
        .and_then(Item::as_str)
        .and_then(crate::update::Channel::from_code)
    {
        put_update_channel(&mut doc, c);
    }
    if let Some(proxy) = old.get("update_proxy").and_then(Item::as_str).and_then(crate::update::normalize_proxy) {
        doc["update_proxy"] = toml_edit::value(proxy);
    }
    if let Some(on) = old.get("check_updates").and_then(Item::as_bool) {
        put_check_updates(&mut doc, on);
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(v) = old
            .get("hw_encoder")
            .and_then(Item::as_str)
            .and_then(HwEncoderPref::parse)
        {
            put_setting(
                &mut doc,
                "hw_encoder",
                toml_edit::value(v.as_str()),
                hw_encoder_note,
            );
        }
        if let Some(v) = old.get("vaapi_device").and_then(Item::as_str)
            && !v.trim().is_empty()
        {
            put_setting(
                &mut doc,
                "vaapi_device",
                toml_edit::value(v.trim()),
                vaapi_device_note,
            );
        }
    }
    if let Some(v) = old.get("gpu").and_then(Item::as_str) {
        let pref = crate::host::gpu::GpuPreference::parse_config_str(v);
        if pref != crate::host::gpu::GpuPreference::Auto {
            put_gpu(&mut doc, &pref);
        }
    }
    if let (Some(from), Some(to)) = (
        old.get("code").and_then(Item::as_table_like),
        doc.get_mut("code").and_then(Item::as_table_like_mut),
    ) {
        for (k, v) in from.iter() {
            to.insert(k, v.clone());
        }
    }
    if let Some((server, fp)) = old.get("server_trust").and_then(|t| {
        let server = t.get("server")?.as_str()?.to_string();
        let fp = parse_fingerprint(t.get("fp")?.as_str()?).ok()??;
        Some((server, fp))
    }) {
        put_trust(&mut doc, &server, &fp);
    }
    for key in [
        "host",
        "controller",
        "account",
        "display",
        "keyboard",
        "gamepad",
        "security",
        "proxy",
    ] {
        if let Some(item) = old.get(key).filter(|i| i.is_table()) {
            doc[key] = item.clone();
        }
    }
    if let Some(item) = old.get("paired").filter(|i| i.is_array_of_tables()) {
        doc["paired"] = item.clone();
    }
    if let Some(item) = old.get("device").filter(|i| i.is_array_of_tables()) {
        doc["device"] = item.clone();
    }
    Ok(doc)
}

fn edit(f: impl FnOnce(&mut DocumentMut) -> Result<()>) -> Result<()> {
    match path() {
        Some(path) => edit_at(&path, f),
        None => Ok(()),
    }
}

fn edit_at(path: &Path, f: impl FnOnce(&mut DocumentMut) -> Result<()>) -> Result<()> {
    let mut last = last();
    if FROZEN.load(std::sync::atomic::Ordering::Acquire) {
        return Ok(());
    }
    let mut doc = match std::fs::read_to_string(path) {
        Ok(text) => text.parse::<DocumentMut>().map_err(|e| {
            anyhow::anyhow!("{} isn't valid TOML, leaving it alone: {e}", path.display())
        })?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => regenerate(last.as_deref())?,
        Err(e) => return Err(e.into()),
    };
    f(&mut doc)?;
    let text = doc.to_string();
    write(path, &text)?;
    *last = Some(text);
    Ok(())
}

pub(crate) fn write(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("toml.tmp");
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let _ = std::fs::remove_file(&tmp);
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
    }
    #[cfg(not(unix))]
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn ensure_file() -> Result<()> {
    let Some(path) = path() else {
        return Ok(());
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            if text.parse::<DocumentMut>().is_ok() {
                *last() = Some(text);
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            edit(|_| Ok(()))?;
            info!("created {}", path.display());
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

pub fn keep_file() {
    let Some(path) = path() else {
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("airhand-config".into())
        .spawn(move || {
            let mut seen = None;
            loop {
                std::thread::sleep(KEEP_CHECK);
                #[cfg(test)]
                if STOP_KEEPING.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                if FROZEN.load(std::sync::atomic::Ordering::Acquire) {
                    return;
                }
                match std::fs::metadata(&path) {
                    Ok(m) => {
                        let modified = m.modified().ok();
                        if modified != seen {
                            seen = modified;
                            let mut last = last();
                            if let Ok(text) = std::fs::read_to_string(&path)
                                && text.parse::<DocumentMut>().is_ok()
                            {
                                *last = Some(text);
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        seen = None;
                        match edit_at(&path, |_| Ok(())) {
                            Ok(()) => info!("{} was deleted, recreated it", path.display()),
                            Err(e) => warn!("can't recreate {}: {e:#}", path.display()),
                        }
                    }
                    Err(_) => {}
                }
            }
        });
    if let Err(e) = spawned {
        warn!("can't watch the configuration file: {e}");
    }
}

#[cfg(any(target_os = "macos", windows))]
pub fn freeze() {
    let _wait = last();
    FROZEN.store(true, std::sync::atomic::Ordering::Release);
}

pub fn save_code(code: Option<Reclaim>) -> Result<()> {
    edit(|doc| {
        let table = doc
            .entry("code")
            .or_insert(toml_edit::table())
            .as_table_mut()
            .ok_or_else(|| anyhow::anyhow!("`code` in config.toml must be a table"))?;
        match code {
            Some(r) => {
                table["code"] = toml_edit::value(i64::from(r.code));
                table["secret"] = toml_edit::value(secret::seal(&r.secret)?);
            }
            None => {
                table.remove("code");
                table.remove("secret");
            }
        }
        Ok(())
    })
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn save_autostart(on: bool) -> Result<()> {
    save_setting("autostart", toml_edit::value(on), autostart_note)
}

#[cfg(target_os = "macos")]
pub fn autostart_default_pending() -> bool {
    read_text()
        .and_then(|t| t.parse::<DocumentMut>().ok())
        .is_some_and(|doc| !doc.contains_key("autostart"))
}

fn put_autostart(doc: &mut DocumentMut, on: bool) {
    put_setting(doc, "autostart", toml_edit::value(on), autostart_note);
}

pub fn save_language(lang: Lang) -> Result<()> {
    save_setting("language", toml_edit::value(lang.code()), language_note)
}

fn put_language(doc: &mut DocumentMut, lang: Lang) {
    put_setting(
        doc,
        "language",
        toml_edit::value(lang.code()),
        language_note,
    );
}

pub fn save_lock_on_end(on: bool) -> Result<()> {
    save_setting("lock_on_end", toml_edit::value(on), lock_on_end_note)
}

fn put_lock_on_end(doc: &mut DocumentMut, on: bool) {
    put_setting(doc, "lock_on_end", toml_edit::value(on), lock_on_end_note);
}

fn lock_on_end_note() -> String {
    tr!(
        "# 远程控制结束后锁屏（控制端断开；断线的话等它重连 30 秒），防窥模式也随之退出。在托盘菜单或设置里切换\"结束远程后锁屏\"时记下\n",
        "# Lock the screen when the remote control ends (the controller disconnects; if it dropped, after 30 seconds for it to reconnect), which also ends privacy mode. Off by default. Saved when you switch \"Lock screen when remote control ends\" in the tray menu or Settings\n"
    )
}

pub fn save_remote_terminal(on: bool) -> Result<()> {
    save_setting(
        "remote_terminal",
        toml_edit::value(on),
        remote_terminal_note,
    )
}

fn put_remote_terminal(doc: &mut DocumentMut, on: bool) {
    put_setting(
        doc,
        "remote_terminal",
        toml_edit::value(on),
        remote_terminal_note,
    );
}

fn remote_terminal_note() -> String {
    tr!(
        "# 允许远程终端：配对过的控制端不看画面，以登录的用户的身份在这台电脑上开命令行终端。在托盘菜单\"允许远程终端\"里切换时记下。\n# 终端里跑什么 shell 可以用 terminal_shell 改（Windows 是一整条命令行，macOS / Linux 是 shell 的路径），重新启动后生效\n",
        "# Allow remote terminal: paired controllers can open a command-line terminal on this computer as the signed-in user, without the screen. Saved when you switch \"Allow remote terminal\" in the tray menu.\n# Change the shell with terminal_shell (a whole command line on Windows, the shell's path on macOS / Linux); takes effect after a restart\n"
    )
}

pub fn save_prevent_sleep(on: bool) -> Result<()> {
    save_setting("prevent_sleep", toml_edit::value(on), prevent_sleep_note)
}

fn put_prevent_sleep(doc: &mut DocumentMut, on: bool) {
    put_setting(
        doc,
        "prevent_sleep",
        toml_edit::value(on),
        prevent_sleep_note,
    );
}

fn prevent_sleep_note() -> String {
    tr!(
        "# 不自动睡眠（macOS）：Airhand Plus 作为被控端运行、接着外接电源时，电脑不因为空闲而睡眠，一直能被连接（显示器照常熄灭）。在菜单栏图标的菜单\"不自动睡眠\"里切换时记下\n",
        "# Prevent automatic sleeping (macOS): while Airhand Plus runs as a host on a power adapter, the computer doesn't sleep when idle, so it can always be reached (the display still turns off). Saved when you switch \"Prevent automatic sleeping\" in the menu bar icon's menu\n"
    )
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn save_pause_awdl(on: bool) -> Result<()> {
    save_setting("pause_awdl", toml_edit::value(on), pause_awdl_note)
}

fn put_pause_awdl(doc: &mut DocumentMut, on: bool) {
    put_setting(doc, "pause_awdl", toml_edit::value(on), pause_awdl_note);
}

fn pause_awdl_note() -> String {
    tr!(
        "# 远程控制时暂停隔空投送（macOS）：用 Wi-Fi 联网、被远程控制或者控制别的电脑时暂停 AWDL（隔空投送、隔空播放、随航、通用控制等用的 Wi-Fi 直连），远程控制不再周期性地卡顿，结束后恢复。要装一个小组件，在菜单栏图标的菜单\"远程控制时暂停隔空投送\"里打开、关掉时记下\n",
        "# Pause AirDrop during remote control (macOS): while on Wi-Fi and being controlled or controlling another computer, pause AWDL (the Wi-Fi peer-to-peer link of AirDrop, AirPlay, Sidecar, Universal Control and the like) so remote control doesn't stutter now and then; it resumes afterwards. Needs a small helper; saved when you switch \"Pause AirDrop during remote control\" in the menu bar icon's menu\n"
    )
}

pub fn save_update(channel: crate::update::Channel, check: bool, proxy: Option<String>) -> Result<()> {
    edit(|doc| {
        if let Some(value) = proxy {
            anyhow::ensure!(crate::update::proxy_enabled(), "signed updates disabled");
            let prefix = crate::update::normalize_proxy(&value).ok_or_else(|| anyhow::anyhow!("invalid update proxy"))?;
            doc["update_proxy"] = toml_edit::value(prefix);
        }
        put_update_channel(doc, channel);
        put_check_updates(doc, check);
        Ok(())
    })
}

fn put_update_channel(doc: &mut DocumentMut, channel: crate::update::Channel) {
    put_setting(
        doc,
        "update_channel",
        toml_edit::value(channel.code()),
        update_channel_note,
    );
}

fn put_check_updates(doc: &mut DocumentMut, on: bool) {
    put_setting(
        doc,
        "check_updates",
        toml_edit::value(on),
        check_updates_note,
    );
}

fn update_channel_note() -> String {
    tr!(
        "# 更新通道：\"stable\"（正式版，默认）或 \"prerelease\"（预发布版：也升级到正在测试的 -rc 版本，新功能来得早，可能不稳定）。在托盘菜单、控制台的设置里切换时记下。只往新版本升级：换回正式版不会降级\n",
        "# Update channel: \"stable\" (releases, the default) or \"prerelease\" (also the -rc versions being tested: new features sooner, possibly unstable). Saved when you switch it in the tray menu or the console's settings. Updates only go forward: switching back to stable doesn't downgrade\n"
    )
}

fn check_updates_note() -> String {
    tr!(
        "# 自动检查更新（启动后和每 6 小时问一次 GitHub）。发现新版本只提示，点了\"更新\"才下载安装。在托盘菜单、控制台的设置里切换时记下\n",
        "# Check for updates automatically (asks GitHub after starting and every 6 hours). A new version is only announced; it's downloaded and installed when you click \"Update\". Saved when you switch it in the tray menu or the console's settings\n"
    )
}

fn language_note() -> String {
    tr!(
        "# 界面语言：\"zh\"（简体中文）或 \"en\"（English），在托盘菜单或控制台里切换时记下。删掉这一项就跟随系统语言\n",
        "# UI language: \"zh\" (Simplified Chinese) or \"en\" (English), saved when you switch it in the tray menu or the console. Delete this line to follow the system language\n"
    )
}

#[cfg(target_os = "linux")]
fn hw_encoder_note() -> String {
    tr!(
        "# Linux 硬件编码后端：\"auto\"（默认）、\"vaapi\"、\"nvenc\" 或 \"software\"，修改后需重启 Airhand Plus\n",
        "# Linux hardware encoder backend: \"auto\" (default), \"vaapi\", \"nvenc\" or \"software\" (restart Airhand Plus after changing)\n"
    )
}

#[cfg(target_os = "linux")]
fn vaapi_device_note() -> String {
    tr!(
        "# Linux VA-API 指定渲染节点（如 \"/dev/dri/renderD128\"），修改后需重启 Airhand Plus\n",
        "# Linux VA-API render node override (e.g. \"/dev/dri/renderD128\"; restart Airhand Plus after changing)\n"
    )
}

pub fn save_gpu(pref: &crate::host::gpu::GpuPreference) -> Result<()> {
    edit(|doc| {
        if *pref == crate::host::gpu::GpuPreference::Auto {
            remove_setting(doc, "gpu");
        } else {
            put_gpu(doc, pref);
        }
        clear_legacy_linux_gpu(doc);
        Ok(())
    })
}

fn put_gpu(doc: &mut DocumentMut, pref: &crate::host::gpu::GpuPreference) {
    put_setting(
        doc,
        "gpu",
        toml_edit::value(pref.to_config_str()),
        gpu_note,
    );
}

fn clear_legacy_linux_gpu(doc: &mut DocumentMut) {
    remove_setting(doc, "hw_encoder");
    remove_setting(doc, "vaapi_device");
}

fn gpu_note() -> String {
    tr!(
        "# 编码显卡偏好：\"auto\"（默认自动选择）、\"software\"（仅 CPU 软件编码），或指定显卡 ID（在托盘菜单或控制台设置里切换，可用 AIRHAND_GPU 覆盖）\n",
        "# Encoding GPU preference: \"auto\" (default), \"software\" (CPU only), or a specific GPU ID (saved from the tray menu or console settings; overridable via AIRHAND_GPU)\n"
    )
}

fn put_setting(doc: &mut DocumentMut, key: &str, value: Item, note: fn() -> String) {
    if let Some(item) = doc.get_mut(key) {
        *item = value;
        return;
    }
    let note = note();
    let has_values = doc.iter().any(|(_, item)| item.is_value());
    let mut prefix = format!("\n{note}");
    if !has_values
        && let Some((_, item)) = doc.iter_mut().find(|(_, item)| item.is_table())
        && let Some(table) = item.as_table_mut()
    {
        let old = table
            .decor()
            .prefix()
            .and_then(|p| p.as_str())
            .unwrap_or_default()
            .to_string();
        let (head, tail) = old
            .rfind("\n\n")
            .map_or((old.as_str(), ""), |i| old.split_at(i + 1));
        prefix = format!("{head}\n{note}");
        table
            .decor_mut()
            .set_prefix(format!("\n{}", tail.trim_start_matches('\n')));
    }
    doc.insert(key, value);
    if let Some(mut key) = doc.as_table_mut().key_mut(key) {
        key.leaf_decor_mut().set_prefix(prefix);
    }
}

fn save_setting(key: &str, value: Item, note: fn() -> String) -> Result<()> {
    edit(|doc| {
        put_setting(doc, key, value, note);
        Ok(())
    })
}

fn remove_setting(doc: &mut DocumentMut, key: &str) {
    let first = doc
        .iter()
        .find(|(_, item)| item.is_value())
        .is_some_and(|(k, _)| k == key);
    let prefix = doc
        .as_table()
        .key(key)
        .and_then(|k| k.leaf_decor().prefix())
        .and_then(|p| p.as_str())
        .unwrap_or_default()
        .to_string();
    if doc.remove(key).is_none() || !first {
        return;
    }
    let Some(i) = prefix.rfind("\n\n") else {
        return;
    };
    let head = &prefix[..=i];
    if head.trim().is_empty() {
        return;
    }
    let join = |old: &str| format!("{head}\n{}", old.trim_start_matches('\n'));
    let next_value = doc
        .iter()
        .find(|(_, item)| item.is_value())
        .map(|(k, _)| k.to_string());
    if let Some(next) = next_value {
        if let Some(mut k) = doc.as_table_mut().key_mut(&next) {
            let old = k
                .leaf_decor()
                .prefix()
                .and_then(|p| p.as_str())
                .unwrap_or_default()
                .to_string();
            k.leaf_decor_mut().set_prefix(join(&old));
        }
    } else if let Some(table) = doc
        .iter_mut()
        .find(|(_, item)| item.is_table())
        .and_then(|(_, item)| item.as_table_mut())
    {
        let old = table
            .decor()
            .prefix()
            .and_then(|p| p.as_str())
            .unwrap_or_default()
            .to_string();
        table.decor_mut().set_prefix(join(&old));
    }
}

fn autostart_note() -> String {
    tr!(
        "# 登录时自动启动（\"系统设置 → 通用 → 登录项\"里的\"登录时打开\"）。第一次从\"应用程序\"文件夹运行时默认打开。\n# 以系统设置为准：在菜单栏图标的菜单里切换、或者在系统设置里改，这里都会跟着更新；只改这一项不起作用\n",
        "# Open at login (\"Open at Login\" in System Settings → General → Login Items). Turned on the first time Airhand Plus runs from the Applications folder.\n# System Settings is what counts: switch it in the menu bar icon's menu or in System Settings and this line follows; editing only this line has no effect\n"
    )
}

pub fn save_devices(list: &[crate::devices::Device]) -> Result<()> {
    edit(|doc| {
        put_devices(doc, list);
        Ok(())
    })
}

fn put_devices(doc: &mut DocumentMut, list: &[crate::devices::Device]) {
    let mut arr = toml_edit::ArrayOfTables::new();
    for t in list
        .iter()
        .take(crate::devices::MAX_IN_FILE)
        .filter_map(crate::devices::to_table)
    {
        arr.push(t);
    }
    if let Some(first) = arr.get_mut(0) {
        first
            .decor_mut()
            .set_prefix(format!("\n{}", devices_comment()));
    }
    doc.remove("device");
    if !arr.is_empty() {
        doc.insert("device", Item::ArrayOfTables(arr));
    }
}

pub use airhand_link::host::{Paired, PairingState};

#[derive(Debug, Default)]
pub struct HostSecurity {
    pub key: Option<[u8; 32]>,
    pub pairing: PairingState,
}
fn host_comment() -> String {
    tr!(
        "# 本机作为被控端的端到端加密身份（key）和配对码（pairing），由 Airhand Plus 维护，都是加密保存的。\n# 删掉 key 会生成新的身份：连过本机的控制端会提示本机的身份变了\n",
        "# This computer's end-to-end encryption identity as a host (key) and its pairing code (pairing). Maintained by Airhand Plus, stored encrypted.\n# Deleting key creates a new identity: controllers that connected before will warn that this computer's identity changed\n"
    )
}

fn paired_comment() -> String {
    tr!(
        "# 配对过的控制端（它们的公钥）：不用配对码就能连本机。删掉一项就是忘掉那个控制端\n",
        "# Paired controllers (their public keys): they can connect without the pairing code. Delete an entry to forget that controller\n"
    )
}

pub fn host_security() -> HostSecurity {
    let Some(doc) = read_text().and_then(|t| t.parse::<DocumentMut>().ok()) else {
        return HostSecurity::default();
    };
    host_security_in(&doc)
}

fn host_security_in(doc: &DocumentMut) -> HostSecurity {
    let mut s = HostSecurity::default();
    if let Some(t) = doc.get("host").and_then(Item::as_table_like) {
        let open = |k: &str, kind| {
            let text = t.get(k)?.as_str()?;
            match secret::open_bytes(text, kind) {
                Ok(b) => Some(b),
                Err(e) => {
                    warn!("config.toml: can't read [host] {k} ({e:#})");
                    None
                }
            }
        };
        s.key = open("key", secret::Kind::HostKey).and_then(|b| <[u8; 32]>::try_from(b).ok());
        s.pairing.code = open("pairing", secret::Kind::Pairing)
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|p| airhand_proto::parse_pairing(&p))
            .unwrap_or_default();
        s.pairing.locked = t
            .get("pairing_locked")
            .and_then(Item::as_bool)
            .unwrap_or(false);
        s.pairing.failures = t
            .get("pairing_failures")
            .and_then(Item::as_integer)
            .map(|n| n.clamp(0, u32::MAX as i64) as u32)
            .unwrap_or(0);
    }
    if let Some(arr) = doc.get("paired").and_then(Item::as_array_of_tables) {
        s.pairing.paired = arr
            .iter()
            .filter_map(|t| {
                let key = t.get("key")?.as_str()?.trim().to_ascii_lowercase();
                airhand_link::secure::unhex32(&key)?;
                Some(Paired {
                    key,
                    name: t
                        .get("name")
                        .and_then(Item::as_str)
                        .unwrap_or_default()
                        .chars()
                        .take(64)
                        .collect(),
                    since: match t.get("since") {
                        Some(Item::Value(toml_edit::Value::Datetime(d))) => {
                            crate::devices::to_millis(d.value()).unwrap_or(0)
                        }
                        _ => 0,
                    },
                })
            })
            .collect();
    }
    s
}

pub fn save_host_key(key: &[u8; 32]) -> Result<()> {
    let sealed = secret::seal_bytes(key, secret::Kind::HostKey)?;
    edit(|doc| {
        host_table(doc)?["key"] = toml_edit::value(sealed);
        Ok(())
    })
}

pub fn save_pairing_state(s: &PairingState) -> Result<()> {
    let sealed = secret::seal_bytes(s.code.as_bytes(), secret::Kind::Pairing)?;
    let now = now_unix_secs();
    edit(|doc| {
        let code_changed = host_security_in(doc).pairing.code != s.code;
        let t = host_table(doc)?;
        t["pairing"] = toml_edit::value(sealed);
        t["pairing_locked"] = toml_edit::value(s.locked);
        if s.failures > 0 {
            t["pairing_failures"] = toml_edit::value(i64::from(s.failures));
        } else {
            t.remove("pairing_failures");
        }
        if code_changed || !t.contains_key("pairing_updated_at") {
            t["pairing_updated_at"] = toml_edit::value(i64::try_from(now).unwrap_or(i64::MAX));
            PAIRING_UPDATED_AT.store(now, std::sync::atomic::Ordering::Release);
        } else if let Some(existing) = t.get("pairing_updated_at").and_then(Item::as_integer)
            && existing >= 0
        {
            PAIRING_UPDATED_AT.store(existing as u64, std::sync::atomic::Ordering::Release);
        }
        put_paired(doc, &s.paired);
        Ok(())
    })
}

pub fn save_privacy_policy(policy: PrivacyPolicy) -> Result<()> {
    edit(|doc| {
        put_privacy_policy(doc, policy);
        Ok(())
    })
}

fn put_privacy_policy(doc: &mut DocumentMut, policy: PrivacyPolicy) {
    let allowed = policy.is_allowed();
    let automatic = policy.is_automatic();
    put_setting(doc, "privacy_mode", toml_edit::value(allowed), || {
        tr!(
            "# 允许防窥模式（设置 → 安全设置）。false 同时禁止手动和自动开启\n",
            "# Allow privacy mode (Settings → Security). false blocks both manual and automatic activation\n"
        )
    });
    put_setting(doc, "privacy_on_start", toml_edit::value(automatic), || {
        tr!(
            "# 每次开始远程桌面控制时自动尝试开启防窥，默认关闭\n",
            "# Try to start privacy mode when remote desktop control begins. Off by default\n"
        )
    });
}

#[cfg(windows)]
pub fn save_privacy_saver(on: bool) -> Result<()> {
    edit(|doc| {
        put_privacy_saver(doc, on);
        Ok(())
    })
}

#[cfg(windows)]
fn put_privacy_saver(doc: &mut DocumentMut, on: bool) {
    put_setting(doc, "privacy_saver", toml_edit::value(on), || {
        tr!(
            "# Windows 防窥方式：true 隐私屏保（Windows 10 2004 起默认），false 物理屏幕隔离（虚拟显示器）。在设置 → 安全设置里切换\n",
            "# Windows privacy method: true for privacy screen (default since Windows 10 2004), false for physical display isolation (virtual display). Set in Settings → Security\n"
        )
    });
}

#[cfg(windows)]
pub fn save_privacy_saver_usb(on: bool) -> Result<()> {
    edit(|doc| {
        put_privacy_saver_usb(doc, on);
        Ok(())
    })
}

#[cfg(windows)]
fn put_privacy_saver_usb(doc: &mut DocumentMut, on: bool) {
    put_setting(doc, "privacy_saver_usb", toml_edit::value(on), || {
        tr!(
            "# 隐私屏保优先使用 USB HID 键鼠（默认关闭）。使用时本机键盘鼠标也能操作\n",
            "# Prefer USB HID with the privacy screen (off by default). The local keyboard and mouse also work while in use\n"
        )
    });
}

fn parse_display(doc: &DocumentMut) -> DisplaySettings {
    let Some(t) = doc.get("display").and_then(Item::as_table_like) else {
        return DisplaySettings::default();
    };
    let mut d = DisplaySettings::default();
    if let Some(v) = t.get("enhance").and_then(Item::as_str) {
        d.enhance = v.to_string();
    }
    if let Some(v) = t.get("local_cursor").and_then(Item::as_bool) {
        d.local_cursor = v;
    }
    if let Some(v) = t.get("system_cursor").and_then(Item::as_bool) {
        d.system_cursor = v;
    }
    if let Some(v) = t.get("play_remote_sound").and_then(Item::as_bool) {
        d.play_remote_sound = v;
    }
    if let Some(v) = t.get("software_cursor").and_then(Item::as_bool) {
        d.software_cursor = v;
    }
    if let Some(v) = t.get("scroll_style").and_then(Item::as_str) {
        d.scroll_style = v.to_string();
    }
    d.sanitized()
}

pub fn save_display(d: &DisplaySettings) -> Result<()> {
    let clean = d.sanitized();
    edit(|doc| write_display_in_doc(doc, &clean))?;
    *DISPLAY_CACHE.write().unwrap_or_else(|e| e.into_inner()) = clean;
    Ok(())
}

fn write_display_in_doc(doc: &mut DocumentMut, clean: &DisplaySettings) -> Result<()> {
    let item = doc.entry("display").or_insert_with(|| Item::Table(toml_edit::Table::new()));
    let t = item
        .as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("`display` in config.toml must be a table"))?;
    t["enhance"] = toml_edit::value(&clean.enhance);
    t["local_cursor"] = toml_edit::value(clean.local_cursor);
    t["system_cursor"] = toml_edit::value(clean.system_cursor);
    t["play_remote_sound"] = toml_edit::value(clean.play_remote_sound);
    t["software_cursor"] = toml_edit::value(clean.software_cursor);
    t["scroll_style"] = toml_edit::value(&clean.scroll_style);
    Ok(())
}

fn parse_keyboard(doc: &DocumentMut) -> KeyboardSettings {
    let Some(t) = doc.get("keyboard").and_then(Item::as_table_like) else {
        return KeyboardSettings::default();
    };
    let mut k = KeyboardSettings::default();
    if let Some(p) = t.get("passthrough").and_then(Item::as_table_like) {
        let mut pt = HotkeyPassthroughSettings::default();
        if let Some(v) = p.get("enabled").and_then(Item::as_bool) {
            pt.enabled = v;
        }
        if let Some(v) = p.get("alt_tab").and_then(Item::as_bool) {
            pt.alt_tab = v;
        }
        if let Some(v) = p.get("meta_key").and_then(Item::as_bool) {
            pt.meta_key = v;
        }
        if let Some(v) = p.get("alt_f4").and_then(Item::as_bool) {
            pt.alt_f4 = v;
        }
        if let Some(v) = p.get("print_screen").and_then(Item::as_bool) {
            pt.print_screen = v;
        }
        if let Some(v) = p.get("ctrl_shift_esc").and_then(Item::as_bool) {
            pt.ctrl_shift_esc = v;
        }
        if let Some(v) = p.get("f11").and_then(Item::as_bool) {
            pt.f11 = v;
        }
        if let Some(v) = p.get("spotlight").and_then(Item::as_bool) {
            pt.spotlight = v;
        }
        if let Some(v) = p.get("escape").and_then(Item::as_bool) {
            pt.escape = v;
        }
        if let Some(v) = p.get("console_tab_switch").and_then(Item::as_bool) {
            pt.console_tab_switch = v;
        }
        if let Some(v) = p.get("console_tab_manage").and_then(Item::as_bool) {
            pt.console_tab_manage = v;
        }
        k.passthrough = pt;
    }
    if let Some(m) = t.get("mac").and_then(Item::as_table_like) {
        let mut mac = MacKeymapSettings::default();
        if let Some(v) = m.get("remote_preset").and_then(Item::as_str) {
            mac.remote_preset = v.to_string();
        }
        if let Some(v) = m.get("remote_ctrl").and_then(Item::as_str) {
            mac.remote_ctrl = v.to_string();
        }
        if let Some(v) = m.get("remote_alt").and_then(Item::as_str) {
            mac.remote_alt = v.to_string();
        }
        if let Some(v) = m.get("remote_meta").and_then(Item::as_str) {
            mac.remote_meta = v.to_string();
        }
        if let Some(v) = m.get("remote_caps_lock").and_then(Item::as_str) {
            mac.remote_caps_lock = v.to_string();
        }
        if let Some(v) = m.get("local_mac_cmd_mode").and_then(Item::as_str) {
            mac.local_mac_cmd_mode = v.to_string();
        }
        if let Some(v) = m.get("local_mac_opt_mode").and_then(Item::as_str) {
            mac.local_mac_opt_mode = v.to_string();
        }
        k.mac = mac;
    }
    if let Some(arr) = t.get("custom_hotkeys").and_then(Item::as_array_of_tables) {
        k.custom_hotkeys = arr
            .iter()
            .filter_map(|row| {
                Some(CustomHotkeyRule {
                    id: row.get("id").and_then(Item::as_str).unwrap_or("").to_string(),
                    code: row.get("code")?.as_str()?.to_string(),
                    ctrl: row.get("ctrl").and_then(Item::as_bool).unwrap_or(false),
                    alt: row.get("alt").and_then(Item::as_bool).unwrap_or(false),
                    shift: row.get("shift").and_then(Item::as_bool).unwrap_or(false),
                    meta: row.get("meta").and_then(Item::as_bool).unwrap_or(false),
                    action: row
                        .get("action")
                        .and_then(Item::as_str)
                        .unwrap_or("passthrough")
                        .to_string(),
                    enabled: row.get("enabled").and_then(Item::as_bool).unwrap_or(true),
                })
            })
            .collect();
    }
    k.sanitized()
}

pub fn save_keyboard(k: &KeyboardSettings) -> Result<()> {
    let clean = k.sanitized();
    edit(|doc| write_keyboard_in_doc(doc, &clean))?;
    *KEYBOARD_CACHE.write().unwrap_or_else(|e| e.into_inner()) = clean;
    Ok(())
}

fn write_keyboard_in_doc(doc: &mut DocumentMut, clean: &KeyboardSettings) -> Result<()> {
    let item = doc.entry("keyboard").or_insert_with(|| Item::Table(toml_edit::Table::new()));
    let kt = item
        .as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("`keyboard` in config.toml must be a table"))?;

    let pt_item = kt
        .entry("passthrough")
        .or_insert_with(|| Item::Table(toml_edit::Table::new()));
    let pt = pt_item
        .as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("`keyboard.passthrough` must be a table"))?;
    pt["enabled"] = toml_edit::value(clean.passthrough.enabled);
    pt["alt_tab"] = toml_edit::value(clean.passthrough.alt_tab);
    pt["meta_key"] = toml_edit::value(clean.passthrough.meta_key);
    pt["alt_f4"] = toml_edit::value(clean.passthrough.alt_f4);
    pt["print_screen"] = toml_edit::value(clean.passthrough.print_screen);
    pt["ctrl_shift_esc"] = toml_edit::value(clean.passthrough.ctrl_shift_esc);
    pt["f11"] = toml_edit::value(clean.passthrough.f11);
    pt["spotlight"] = toml_edit::value(clean.passthrough.spotlight);
    pt["escape"] = toml_edit::value(clean.passthrough.escape);
    pt["console_tab_switch"] = toml_edit::value(clean.passthrough.console_tab_switch);
    pt["console_tab_manage"] = toml_edit::value(clean.passthrough.console_tab_manage);

    let mac_item = kt
        .entry("mac")
        .or_insert_with(|| Item::Table(toml_edit::Table::new()));
    let mac = mac_item
        .as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("`keyboard.mac` must be a table"))?;
    mac["remote_preset"] = toml_edit::value(&clean.mac.remote_preset);
    mac["remote_ctrl"] = toml_edit::value(&clean.mac.remote_ctrl);
    mac["remote_alt"] = toml_edit::value(&clean.mac.remote_alt);
    mac["remote_meta"] = toml_edit::value(&clean.mac.remote_meta);
    mac["remote_caps_lock"] = toml_edit::value(&clean.mac.remote_caps_lock);
    mac["local_mac_cmd_mode"] = toml_edit::value(&clean.mac.local_mac_cmd_mode);
    mac["local_mac_opt_mode"] = toml_edit::value(&clean.mac.local_mac_opt_mode);

    kt.remove("custom_hotkeys");
    if !clean.custom_hotkeys.is_empty() {
        let mut arr = toml_edit::ArrayOfTables::new();
        for rule in &clean.custom_hotkeys {
            let mut row = toml_edit::Table::new();
            row["id"] = toml_edit::value(&rule.id);
            row["code"] = toml_edit::value(&rule.code);
            row["ctrl"] = toml_edit::value(rule.ctrl);
            row["alt"] = toml_edit::value(rule.alt);
            row["shift"] = toml_edit::value(rule.shift);
            row["meta"] = toml_edit::value(rule.meta);
            row["action"] = toml_edit::value(&rule.action);
            row["enabled"] = toml_edit::value(rule.enabled);
            arr.push(row);
        }
        kt.insert("custom_hotkeys", Item::ArrayOfTables(arr));
    }
    Ok(())
}

fn parse_gamepad(doc: &DocumentMut) -> GamepadSettings {
    let Some(t) = doc.get("gamepad").and_then(Item::as_table_like) else {
        return GamepadSettings::default();
    };
    let mut g = GamepadSettings::default();
    if let Some(v) = t.get("rumble_enabled").and_then(Item::as_bool) {
        g.rumble_enabled = v;
    }
    if let Some(v) = t.get("rumble_intensity").and_then(Item::as_integer) {
        g.rumble_intensity = v.clamp(0, 255) as u8;
    }
    if let Some(v) = t.get("deadzone").and_then(Item::as_integer) {
        g.deadzone = v.clamp(0, 255) as u8;
    }
    g.sanitized()
}

pub fn save_gamepad(g: &GamepadSettings) -> Result<()> {
    let clean = g.sanitized();
    edit(|doc| write_gamepad_in_doc(doc, &clean))?;
    *GAMEPAD_CACHE.write().unwrap_or_else(|e| e.into_inner()) = clean;
    Ok(())
}

fn write_gamepad_in_doc(doc: &mut DocumentMut, clean: &GamepadSettings) -> Result<()> {
    let item = doc.entry("gamepad").or_insert_with(|| Item::Table(toml_edit::Table::new()));
    let t = item
        .as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("`gamepad` in config.toml must be a table"))?;
    t["rumble_enabled"] = toml_edit::value(clean.rumble_enabled);
    t["rumble_intensity"] = toml_edit::value(i64::from(clean.rumble_intensity));
    t["deadzone"] = toml_edit::value(i64::from(clean.deadzone));
    Ok(())
}

#[cfg(target_os = "linux")]
pub mod wayland;

fn parse_security(doc: &DocumentMut) -> StoredSecurityConfig {
    let Some(t) = doc.get("security").and_then(Item::as_table_like) else {
        return StoredSecurityConfig::default();
    };
    let mut s = StoredSecurityConfig::default();
    if let Some(v) = t.get("allow_remote_control").and_then(Item::as_bool) {
        s.allow_remote_control = v;
    }
    if let Some(v) = t.get("pairing_refresh").and_then(Item::as_str)
        && let Some(r) = PairingRefresh::from_code(v)
    {
        s.pairing_refresh = r;
    }
    s.remember_wayland = t.get("remember_wayland").and_then(Item::as_bool).unwrap_or(false);
    s.native_wlr = t.get("native_wlr").and_then(Item::as_bool).unwrap_or(false);
    s.force_view_only = t.get("force_view_only").and_then(Item::as_bool).unwrap_or(false);
    s.host_route = match t.get("host_route").and_then(Item::as_str) {
        Some("relayOnly") => airhand_link::direct::HostRoute::RelayOnly,
        Some("preferDirect") => airhand_link::direct::HostRoute::PreferDirect,
        _ => airhand_link::direct::HostRoute::Auto,
    };
    s.disable_usb_input = t.get("disable_usb_input").and_then(Item::as_bool).unwrap_or(false);
    if let Some(v) = t.get("allow_clipboard_sync").and_then(Item::as_bool) {
        s.allow_clipboard_sync = v;
    }
    if let Some(v) = t.get("dnd_enabled").and_then(Item::as_bool) {
        s.dnd_enabled = v;
    }
    if let Some(v) = t.get("dnd_start").and_then(Item::as_str) {
        s.dnd_start = v.to_string();
    }
    if let Some(v) = t.get("dnd_end").and_then(Item::as_str) {
        s.dnd_end = v.to_string();
    }
    if let Some(v) = t.get("app_lock_enabled").and_then(Item::as_bool) {
        s.app_lock_enabled = v;
    }
    if let Some(v) = t.get("auto_lock_minutes").and_then(Item::as_integer)
        && v >= 0
    {
        s.auto_lock_minutes = (v as u64).min(1440) as u32;
    }
    if let Some(v) = t.get("app_lock_on_open").and_then(Item::as_bool) {
        s.app_lock_on_open = v;
    }
    if let Some(v) = t.get("app_lock_password_hash").and_then(Item::as_str)
        && !v.trim().is_empty()
    {
        s.app_lock_password_hash = Some(v.trim().to_string());
    }
    s.sanitized()
}

pub fn save_security(sec: &StoredSecurityConfig) -> Result<()> {
    let clean = sec.sanitized();
    edit(|doc| write_security_in_doc(doc, &clean))?;
    *SECURITY_CACHE.write().unwrap_or_else(|e| e.into_inner()) = clean;
    Ok(())
}

fn apply_lock_password_hash(
    mut next: StoredSecurityConfig,
    hash: Option<&str>,
) -> StoredSecurityConfig {
    let had_password = next.app_lock_password_hash.is_some();
    next.app_lock_password_hash = hash.map(str::to_string);
    if next.app_lock_password_hash.is_none() {
        next.app_lock_enabled = false;
        next.app_lock_on_open = false;
    } else if !had_password {
        next.app_lock_enabled = true;
    }
    next.sanitized()
}

pub fn save_lock_password_hash(hash: Option<&str>) -> Result<StoredSecurityConfig> {
    let clean = apply_lock_password_hash(security_config(), hash);
    save_security(&clean)?;
    Ok(clean)
}

fn write_security_in_doc(doc: &mut DocumentMut, clean: &StoredSecurityConfig) -> Result<()> {
    #[cfg(target_os = "linux")]
    if !clean.remember_wayland { wayland::clear(doc); }
    let item = doc.entry("security").or_insert_with(|| Item::Table(toml_edit::Table::new()));
    let t = item
        .as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("`security` in config.toml must be a table"))?;
    t["allow_remote_control"] = toml_edit::value(clean.allow_remote_control);
    t["pairing_refresh"] = toml_edit::value(clean.pairing_refresh.as_str());
    t["remember_wayland"] = toml_edit::value(clean.remember_wayland);
    t["native_wlr"] = toml_edit::value(clean.native_wlr);
    t["force_view_only"] = toml_edit::value(clean.force_view_only);
    t["host_route"] = toml_edit::value(match clean.host_route {
        airhand_link::direct::HostRoute::Auto => "auto",
        airhand_link::direct::HostRoute::PreferDirect => "preferDirect",
        airhand_link::direct::HostRoute::RelayOnly => "relayOnly",
    });
    t["disable_usb_input"] = toml_edit::value(clean.disable_usb_input);
    t["allow_clipboard_sync"] = toml_edit::value(clean.allow_clipboard_sync);
    t["dnd_enabled"] = toml_edit::value(clean.dnd_enabled);
    t["dnd_start"] = toml_edit::value(&clean.dnd_start);
    t["dnd_end"] = toml_edit::value(&clean.dnd_end);
    t["app_lock_enabled"] = toml_edit::value(clean.app_lock_enabled);
    t["auto_lock_minutes"] = toml_edit::value(i64::from(clean.auto_lock_minutes));
    t["app_lock_on_open"] = toml_edit::value(clean.app_lock_on_open);
    if let Some(hash) = &clean.app_lock_password_hash {
        t["app_lock_password_hash"] = toml_edit::value(hash);
    } else {
        t.remove("app_lock_password_hash");
    }
    Ok(())
}

fn parse_proxy(doc: &DocumentMut) -> ProxyConfig {
    let Some(t) = doc.get("proxy").and_then(Item::as_table_like) else {
        return ProxyConfig::default();
    };
    let mut p = ProxyConfig::default();
    if let Some(v) = t.get("mode").and_then(Item::as_str)
        && let Some(m) = ProxyMode::from_code(v)
    {
        p.mode = m;
    }
    if let Some(v) = t.get("host").and_then(Item::as_str) {
        p.host = v.trim().to_string();
    }
    if let Some(v) = t.get("port").and_then(Item::as_integer)
        && (0..=65535).contains(&v)
    {
        p.port = v as u16;
    }
    if let Some(v) = t.get("username").and_then(Item::as_str) {
        p.username = v.trim().to_string();
    }
    if let Some(sealed) = t.get("password").and_then(Item::as_str)
        && !sealed.trim().is_empty()
    {
        match secret::open_bytes(sealed, secret::Kind::ProxyPassword)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
        {
            Some(pw) => p.password = pw,
            None => warn!("config.toml: can't decrypt [proxy].password, treating as empty"),
        }
    }
    if let Some(v) = t.get("no_proxy").and_then(Item::as_str) {
        p.no_proxy = v.trim().to_string();
    }
    if let Some(v) = t.get("physical_only").and_then(Item::as_bool) {
        p.physical_only = v;
    }
    if let Some(v) = t.get("smart_tun_routing").and_then(Item::as_bool) {
        p.smart_tun_routing = v;
    }
    p
}

fn write_proxy_in_doc(doc: &mut DocumentMut, cfg: &ProxyConfig, sealed: Option<&str>) -> Result<()> {
    let item = doc.entry("proxy").or_insert_with(|| Item::Table(toml_edit::Table::new()));
    let t = item
        .as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("`proxy` in config.toml must be a table"))?;
    t["mode"] = toml_edit::value(cfg.mode.as_str());
    t["host"] = toml_edit::value(&cfg.host);
    t["port"] = toml_edit::value(i64::from(cfg.port));
    t["username"] = toml_edit::value(&cfg.username);
    if let Some(s) = sealed {
        t["password"] = toml_edit::value(s);
    } else {
        t.remove("password");
    }
    t["no_proxy"] = toml_edit::value(&cfg.no_proxy);
    t["smart_tun_routing"] = toml_edit::value(cfg.smart_tun_routing);
    t["physical_only"] = toml_edit::value(cfg.physical_only);
    Ok(())
}

pub fn save_proxy(cfg: &ProxyConfig) -> Result<()> {
    let sealed = if cfg.password.is_empty() {
        None
    } else {
        Some(secret::seal_bytes(
            cfg.password.as_bytes(),
            secret::Kind::ProxyPassword,
        )?)
    };
    edit(|doc| write_proxy_in_doc(doc, cfg, sealed.as_deref()))?;
    Ok(())
}

fn put_paired(doc: &mut DocumentMut, list: &[Paired]) {
    let mut arr = toml_edit::ArrayOfTables::new();
    for p in list.iter().take(airhand_link::host::pairing::MAX_PAIRED) {
        let mut t = toml_edit::Table::new();
        t["key"] = toml_edit::value(&p.key);
        t["name"] = toml_edit::value(&p.name);
        if let Some(dt) = crate::devices::from_millis(p.since) {
            t["since"] = toml_edit::value(dt);
        }
        arr.push(t);
    }
    if let Some(first) = arr.get_mut(0) {
        first
            .decor_mut()
            .set_prefix(format!("\n{}", paired_comment()));
    }
    #[cfg(target_os = "linux")]
    wayland::keep_grants(doc, &mut arr);
    doc.remove("paired");
    if !arr.is_empty() {
        doc.insert("paired", Item::ArrayOfTables(arr));
    }
}

fn host_table(doc: &mut DocumentMut) -> Result<&mut toml_edit::Table> {
    let item = doc.entry("host").or_insert_with(|| {
        let mut t = toml_edit::Table::new();
        t.decor_mut().set_prefix(format!("\n{}", host_comment()));
        Item::Table(t)
    });
    item.as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("`host` in config.toml must be a table"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountAuth {
    pub server: String,
    #[serde(default)]
    pub api_url: Option<String>,
    pub token: String,
    pub user_id: String,
    pub username: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostBinding {
    pub server: String,
    pub device_id: String,
    pub device_token: String,
    pub user_id: String,
    pub username: String,
}

fn account_comment() -> String {
    tr!(
        "# 账号登录会话：各中转服务器上的当前登录凭证（已加密，切勿手改）。\n",
        "# Account sessions: encrypted login credentials per relay server (do not edit manually).\n"
    )
}

fn account_table(doc: &mut DocumentMut) -> Result<&mut toml_edit::Table> {
    let item = doc.entry("account").or_insert_with(|| {
        let mut t = toml_edit::Table::new();
        t.decor_mut().set_prefix(format!("\n{}", account_comment()));
        Item::Table(t)
    });
    item.as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("`account` in config.toml must be a table"))
}

fn read_account_session_from_doc(doc: &DocumentMut, server: &str) -> Option<AccountAuth> {
    let arr = doc.get("account")?.get("sessions")?.as_array()?;
    arr.iter().filter_map(|v| v.as_str()).find_map(|sealed| {
        let bytes = secret::open_bytes(sealed, secret::Kind::UserSession).ok()?;
        let auth: AccountAuth = serde_json::from_slice(&bytes).ok()?;
        (auth.server == server).then_some(auth)
    })
}

fn prepare_account_sessions_in_doc(
    doc: Option<&DocumentMut>,
    server: &str,
    next: Option<&AccountAuth>,
) -> Result<Vec<String>> {
    let mut entries = Vec::new();
    if let Some(arr) = doc
        .and_then(|d| d.get("account"))
        .and_then(|a| a.get("sessions"))
        .and_then(Item::as_array)
    {
        for raw in arr.iter().filter_map(|v| v.as_str()) {
            match secret::open_bytes(raw, secret::Kind::UserSession) {
                Ok(bytes) => {
                    if let Ok(auth) = serde_json::from_slice::<AccountAuth>(&bytes)
                        && auth.server != server
                    {
                        entries.push(raw.to_string());
                    }
                }
                Err(_) => entries.push(raw.to_string()),
            }
        }
    }
    if let Some(next) = next {
        let mut normalized = next.clone();
        normalized.server = server.to_string();
        let json = serde_json::to_vec(&normalized)?;
        entries.push(secret::seal_bytes(&json, secret::Kind::UserSession)?);
    }
    Ok(entries)
}

fn put_account_sessions_in_doc(doc: &mut DocumentMut, entries: &[String]) -> Result<()> {
    if entries.is_empty() {
        if let Some(t) = doc.get_mut("account").and_then(Item::as_table_mut) {
            t.remove("sessions");
            if t.is_empty() {
                doc.remove("account");
            }
        }
        return Ok(());
    }
    let mut arr = toml_edit::Array::new();
    for entry in entries {
        arr.push(entry.as_str());
    }
    account_table(doc)?["sessions"] = toml_edit::value(arr);
    Ok(())
}

/// 读取当前服务器对应的已保存账号会话（仅解得出当前用户 DPAPI 密文的项）
pub fn account_session(server: &str) -> Option<AccountAuth> {
    let doc = read_text().and_then(|t| t.parse::<DocumentMut>().ok())?;
    read_account_session_from_doc(&doc, server)
}

pub fn prepare_account_sessions(server: &str, next: Option<&AccountAuth>) -> Result<Vec<String>> {
    let doc = read_text().and_then(|t| t.parse::<DocumentMut>().ok());
    prepare_account_sessions_in_doc(doc.as_ref(), server, next)
}

pub fn save_account_sessions(entries: &[String]) -> Result<()> {
    edit(|doc| put_account_sessions_in_doc(doc, entries))
}

fn read_host_binding_from_doc(doc: &DocumentMut, server: &str) -> Option<HostBinding> {
    let sealed = doc.get("host")?.get("binding")?.as_str()?;
    let bytes = secret::open_bytes(sealed, secret::Kind::HostBinding).ok()?;
    let binding: HostBinding = serde_json::from_slice(&bytes).ok()?;
    (binding.server == server).then_some(binding)
}

fn put_host_binding_in_doc(doc: &mut DocumentMut, binding: &HostBinding) -> Result<()> {
    let json = serde_json::to_vec(binding)?;
    let sealed = secret::seal_bytes(&json, secret::Kind::HostBinding)?;
    host_table(doc)?["binding"] = toml_edit::value(sealed);
    Ok(())
}

fn clear_host_binding_in_doc(doc: &mut DocumentMut, server: Option<&str>) {
    let Some(t) = doc.get_mut("host").and_then(Item::as_table_mut) else {
        return;
    };
    let should_remove = match server {
        None => true,
        Some(target) => match t.get("binding").and_then(Item::as_str) {
            Some(sealed) => secret::open_bytes(sealed, secret::Kind::HostBinding)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<HostBinding>(&bytes).ok())
                .map(|b| b.server == target)
                .unwrap_or(true),
            None => false,
        },
    };
    if should_remove {
        t.remove("binding");
    }
}

pub fn host_binding(server: &str) -> Option<HostBinding> {
    let doc = read_text().and_then(|t| t.parse::<DocumentMut>().ok())?;
    read_host_binding_from_doc(&doc, server)
}

pub fn save_host_binding(binding: &HostBinding) -> Result<()> {
    edit(|doc| put_host_binding_in_doc(doc, binding))
}

pub fn clear_host_binding(server: Option<&str>) -> Result<()> {
    edit(|doc| {
        clear_host_binding_in_doc(doc, server);
        Ok(())
    })
}

#[allow(dead_code)]
pub fn current_server_fingerprint() -> Option<[u8; 32]> {
    let l = link();
    match &l.trust {
        Trust::Pinned(fp) => Some(*fp),
        Trust::FirstUse(store) => store.load(&l.server),
    }
}

pub fn current_server_tls_trust(server: &str) -> airhand_link::account::TlsTrust {
    let l = link();
    if l.server != server {
        return airhand_link::account::TlsTrust::Pinned([0; 32]);
    }
    match &l.trust {
        Trust::Pinned(fp) => airhand_link::account::TlsTrust::Pinned(*fp),
        Trust::FirstUse(store) => store.load(&l.server).map_or(
            airhand_link::account::TlsTrust::FirstUse,
            airhand_link::account::TlsTrust::Pinned,
        ),
    }
}

pub fn remember_server_fingerprint(server: &str, fp: [u8; 32]) {
    let l = link();
    if l.server != server {
        return;
    }
    if let Trust::FirstUse(store) = &l.trust
        && store.load(&l.server).is_none()
    {
        store.save(&l.server, fp);
    }
}

/// Windows 上配置文件是所有账户共用的，每个账户一把，用各自的 DPAPI 加密（和我的设备里的控制码一样）。
pub fn controller_identity() -> (Identity, Option<String>) {
    let doc = read_text().and_then(|t| t.parse::<DocumentMut>().ok());
    let found = doc.as_ref().and_then(|doc| {
        doc.get("controller")?
            .get("keys")?
            .as_array()?
            .iter()
            .filter_map(|v| v.as_str())
            .find_map(|s| secret::open_bytes(s, secret::Kind::ControllerKey).ok())
            .and_then(|b| <[u8; 32]>::try_from(b).ok())
    });
    if let Some(k) = found {
        return (Identity::from_private(k), None);
    }
    let id = Identity::generate();
    let sealed = match secret::seal_bytes(id.private(), secret::Kind::ControllerKey) {
        Ok(s) => Some(s),
        Err(e) => {
            warn!("can't encrypt the console's identity ({e:#}), it's only kept until restart");
            None
        }
    };
    (id, sealed)
}

const MAX_CONTROLLER_KEYS: usize = 32;

pub fn save_controller_key(sealed: &str) -> Result<()> {
    let sealed = sealed.trim();
    anyhow::ensure!(
        !sealed.is_empty() && sealed.len() <= 1024 && !sealed.contains(['\n', '\r']),
        "invalid controller key"
    );
    edit(|doc| {
        let item = doc.entry("controller").or_insert_with(|| {
            let mut t = toml_edit::Table::new();
            t.decor_mut()
                .set_prefix(format!("\n{}", controller_comment()));
            Item::Table(t)
        });
        let t = item
            .as_table_mut()
            .ok_or_else(|| anyhow::anyhow!("`controller` in config.toml must be a table"))?;
        let mut keys = t
            .get("keys")
            .and_then(Item::as_array)
            .cloned()
            .unwrap_or_default();
        if !keys.iter().any(|v| v.as_str() == Some(sealed)) {
            keys.push(sealed);
        }
        while keys.len() > MAX_CONTROLLER_KEYS {
            keys.remove(0);
        }
        t["keys"] = toml_edit::value(keys);
        Ok(())
    })
}

fn controller_comment() -> String {
    tr!(
        "# 控制台的端到端加密身份（加密保存，Windows 上每个账户一把）。配对过的电脑靠它认出这个控制台；删掉了就要重新配对\n",
        "# The console's end-to-end encryption identity (stored encrypted, one per account on Windows). Paired computers recognize this console by it; delete it and you'll have to pair again\n"
    )
}

/// Windows：config.toml 在安装目录里，本机所有账户都能读，所以用 DPAPI 加密（只有同一个账户能解开：
pub(crate) mod secret {
    use anyhow::{Result, bail};
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use zeroize::Zeroizing;
    #[cfg(windows)]
    use zeroize::Zeroize;

    #[cfg(windows)]
    const ENTROPY: &[u8] = b"airhand control code secret v1";
    #[cfg(windows)]
    const DEVICE_ENTROPY: &[u8] = b"airhand saved device code v1";
    #[cfg(windows)]
    const DEVICE_UNLOCK_PIN_ENTROPY: &[u8] = b"airhand saved device unlock pin v1";

    #[cfg(not(windows))]
    const ENC_PREFIX: &str = "enc1:";
    #[cfg(not(windows))]
    const AAD_CONTROL_CODE: &[u8] = b"airhand:control-code:v1";
    #[cfg(not(windows))]
    const AAD_DEVICE_CODE: &[u8] = b"airhand:device-code:v1";
    #[cfg(not(windows))]
    const AAD_DEVICE_UNLOCK_PIN: &[u8] = b"airhand:device-unlock-pin:v1";

    /// 端到端加密用到的密文：各用各的 DPAPI 熵 / AAD，不能互相冒充
    #[derive(Debug, Clone, Copy)]
    pub enum Kind {
        /// 本机作为被控端的身份密钥（Windows：SYSTEM 的 DPAPI）
        HostKey,
        Pairing,
        /// 控制台的身份密钥（Windows：用户的 DPAPI）
        ControllerKey,
        /// 账号登录会话凭证（Windows：用户的 DPAPI）
        UserSession,
        /// 本机被控端绑定账号的设备凭证（Windows：SYSTEM / 本机服务的 DPAPI）
        HostBinding,
        /// 网络代理密码（Windows：DPAPI 加密）
        ProxyPassword,
    }

    #[cfg(windows)]
    fn entropy(kind: Kind) -> &'static [u8] {
        match kind {
            Kind::HostKey => b"airhand host identity v1",
            Kind::Pairing => b"airhand pairing code v1",
            Kind::ControllerKey => b"airhand console identity v1",
            Kind::UserSession => b"airhand:user-session:v1",
            Kind::HostBinding => b"airhand:host-binding:v1",
            Kind::ProxyPassword => b"airhand:proxy-password:v1",
        }
    }

    #[cfg(not(windows))]
    fn kind_aad(kind: Kind) -> &'static [u8] {
        match kind {
            Kind::HostKey => b"airhand:host-key:v1",
            Kind::Pairing => b"airhand:pairing:v1",
            Kind::ControllerKey => b"airhand:controller-key:v1",
            Kind::UserSession => b"airhand:user-session:v1",
            Kind::HostBinding => b"airhand:host-binding:v1",
            Kind::ProxyPassword => b"airhand:proxy-password:v1",
        }
    }

    #[cfg(not(windows))]
    pub(super) fn seal_with_key(key: &[u8; 32], aad_tag: &[u8], plain: &[u8]) -> Result<String> {
        use rand::RngCore;
        use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};

        let mut nonce_bytes = [0u8; NONCE_LEN];
        rand::rng().fill_bytes(&mut nonce_bytes);
        let unbound = UnboundKey::new(&AES_256_GCM, key)
            .map_err(|_| anyhow::anyhow!("invalid AEAD key length"))?;
        let key = LessSafeKey::new(unbound);
        let mut in_out = Zeroizing::new(plain.to_vec());
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(aad_tag),
            &mut *in_out,
        )
        .map_err(|_| anyhow::anyhow!("AEAD seal failed"))?;
        let mut combined = Zeroizing::new(Vec::with_capacity(NONCE_LEN + in_out.len()));
        combined.extend_from_slice(&nonce_bytes);
        combined.extend_from_slice(&in_out);
        Ok(format!("{ENC_PREFIX}{}", STANDARD.encode(&*combined)))
    }

    #[cfg(not(windows))]
    pub(super) fn open_with_key(
        key: &[u8; 32],
        aad_tag: &[u8],
        text: &str,
    ) -> Result<Zeroizing<Vec<u8>>> {
        use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};

        let encoded = text
            .trim()
            .strip_prefix(ENC_PREFIX)
            .ok_or_else(|| anyhow::anyhow!("secret missing enc1 prefix"))?;
        let mut raw = Zeroizing::new(STANDARD.decode(encoded)?);
        if raw.len() < NONCE_LEN {
            bail!("encrypted secret is truncated");
        }
        let nonce_bytes: [u8; NONCE_LEN] = raw[..NONCE_LEN]
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid nonce"))?;
        let unbound = UnboundKey::new(&AES_256_GCM, key)
            .map_err(|_| anyhow::anyhow!("invalid AEAD key length"))?;
        let key = LessSafeKey::new(unbound);
        let plain_len = key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce_bytes),
                Aad::from(aad_tag),
                &mut raw[NONCE_LEN..],
            )
            .map_err(|_| anyhow::anyhow!("secret decryption or integrity check failed"))?
            .len();
        Ok(Zeroizing::new(
            raw[NONCE_LEN..NONCE_LEN + plain_len].to_vec(),
        ))
    }

    #[cfg(all(not(windows), not(test), any(target_os = "macos", target_os = "linux")))]
    fn encode_hex32(bytes: &[u8; 32]) -> Zeroizing<String> {
        let mut s = Zeroizing::new(String::with_capacity(64));
        for b in bytes {
            use std::fmt::Write;
            let _ = write!(&mut *s, "{b:02x}");
        }
        s
    }

    #[cfg(all(not(windows), not(test)))]
    fn load_or_create_os_master_key() -> Option<Zeroizing<[u8; 32]>> {
        #[cfg(target_os = "macos")]
        {
            use std::io::Write;
            use std::process::{Command, Stdio};
            if let Ok(out) = Command::new("/usr/bin/security")
                .args([
                    "find-generic-password",
                    "-s",
                    super::BUNDLE_ID,
                    "-a",
                    "master-key",
                    "-w",
                ])
                .stdin(Stdio::null())
                .output()
                && out.status.success()
            {
                let hex = Zeroizing::new(String::from_utf8_lossy(&out.stdout).trim().to_string());
                if let Some(k) = airhand_link::secure::unhex32(&hex) {
                    return Some(Zeroizing::new(k));
                }
            }
            let mut key = Zeroizing::new([0u8; 32]);
            rand::RngCore::fill_bytes(&mut rand::rng(), &mut *key);
            let hex = encode_hex32(&key);
            let script = Zeroizing::new(format!(
                "add-generic-password -U -s {} -a master-key -w {}\n",
                super::BUNDLE_ID,
                &*hex
            ));
            let Ok(mut child) = Command::new("/usr/bin/security")
                .arg("-i")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            else {
                tracing::debug!("can't spawn /usr/bin/security for keychain master key");
                return None;
            };
            if let Some(mut stdin) = child.stdin.take()
                && stdin.write_all(script.as_bytes()).is_ok()
            {
                drop(stdin);
                if child.wait().is_ok_and(|s| s.success()) {
                    return Some(key);
                }
            }
            tracing::debug!("keychain master key storage failed; falling back to 0600 file");
            None
        }
        #[cfg(target_os = "linux")]
        {
            use std::io::Write;
            use std::process::{Command, Stdio};
            std::env::var_os("DBUS_SESSION_BUS_ADDRESS")?;
            if let Ok(out) = Command::new("secret-tool")
                .args(["lookup", "service", "airhand-plus", "account", "master-key"])
                .stdin(Stdio::null())
                .output()
                && out.status.success()
            {
                let hex = Zeroizing::new(String::from_utf8_lossy(&out.stdout).trim().to_string());
                if let Some(k) = airhand_link::secure::unhex32(&hex) {
                    return Some(Zeroizing::new(k));
                }
            }
            let mut key = Zeroizing::new([0u8; 32]);
            rand::RngCore::fill_bytes(&mut rand::rng(), &mut *key);
            let hex = encode_hex32(&key);
            let Ok(mut child) = Command::new("secret-tool")
                .args([
                    "store",
                    "--label=AirhandPlusMasterKey",
                    "service",
                    "airhand-plus",
                    "account",
                    "master-key",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            else {
                tracing::debug!("secret-tool unavailable; falling back to 0600 file");
                return None;
            };
            if let Some(mut stdin) = child.stdin.take()
                && stdin.write_all(hex.as_bytes()).is_ok()
            {
                drop(stdin);
                if child.wait().is_ok_and(|s| s.success()) {
                    return Some(key);
                }
            }
            tracing::debug!("secret-tool store failed; falling back to 0600 file");
            None
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        None
    }

    #[cfg(not(windows))]
    fn os_master_key() -> Option<&'static Zeroizing<[u8; 32]>> {
        static KEY: std::sync::OnceLock<Option<Zeroizing<[u8; 32]>>> = std::sync::OnceLock::new();
        KEY.get_or_init(|| {
            #[cfg(test)]
            {
                None
            }
            #[cfg(not(test))]
            {
                load_or_create_os_master_key()
            }
        })
        .as_ref()
    }

    /// 加密保存一段字节（Windows：DPAPI；macOS / Linux：钥匙串主密钥 AES-256-GCM，不可用时降级到仅本账户可读的 0600 文件 base64）
    pub fn seal_bytes(data: &[u8], kind: Kind) -> Result<String> {
        #[cfg(windows)]
        {
            let protected = Zeroizing::new(dpapi(data, entropy(kind), true)?);
            Ok(STANDARD.encode(&*protected))
        }
        #[cfg(not(windows))]
        {
            if let Some(key) = os_master_key() {
                return seal_with_key(key, kind_aad(kind), data);
            }
            Ok(STANDARD.encode(data))
        }
    }

    pub fn open_bytes(text: &str, kind: Kind) -> Result<Vec<u8>> {
        let trimmed = text.trim();
        #[cfg(not(windows))]
        if trimmed.starts_with(ENC_PREFIX) {
            let key = os_master_key()
                .ok_or_else(|| anyhow::anyhow!("OS keyring unavailable to decrypt secret"))?;
            return Ok(open_with_key(key, kind_aad(kind), trimmed)?.to_vec());
        }
        let raw = Zeroizing::new(STANDARD.decode(trimmed)?);
        #[cfg(windows)]
        let raw = Zeroizing::new(dpapi(&raw, entropy(kind), false)?);
        #[cfg(not(windows))]
        let _ = kind;
        Ok(raw.to_vec())
    }

    pub fn seal(secret: &[u8; 16]) -> Result<String> {
        #[cfg(windows)]
        {
            let protected = Zeroizing::new(dpapi(secret, ENTROPY, true)?);
            Ok(STANDARD.encode(&*protected))
        }
        #[cfg(not(windows))]
        {
            if let Some(key) = os_master_key() {
                return seal_with_key(key, AAD_CONTROL_CODE, secret);
            }
            Ok(STANDARD.encode(secret))
        }
    }

    pub fn open(text: &str) -> Result<[u8; 16]> {
        let trimmed = text.trim();
        #[cfg(not(windows))]
        let raw = if trimmed.starts_with(ENC_PREFIX) {
            let key = os_master_key()
                .ok_or_else(|| anyhow::anyhow!("OS keyring unavailable to decrypt control secret"))?;
            open_with_key(key, AAD_CONTROL_CODE, trimmed)?
        } else {
            Zeroizing::new(STANDARD.decode(trimmed)?)
        };
        #[cfg(windows)]
        let raw = {
            let decoded = Zeroizing::new(STANDARD.decode(trimmed)?);
            Zeroizing::new(dpapi(&decoded, ENTROPY, false)?)
        };
        match <[u8; 16]>::try_from(raw.as_slice()) {
            Ok(s) => Ok(s),
            Err(_) => bail!("the secret has the wrong length"),
        }
    }

    pub fn seal_device_code(code: &str) -> Result<String> {
        #[cfg(windows)]
        {
            let protected = Zeroizing::new(dpapi(code.as_bytes(), DEVICE_ENTROPY, true)?);
            Ok(STANDARD.encode(&*protected))
        }
        #[cfg(not(windows))]
        {
            if let Some(key) = os_master_key() {
                return seal_with_key(key, AAD_DEVICE_CODE, code.as_bytes());
            }
            Ok(code.to_string())
        }
    }

    pub fn open_device_code(text: &str) -> Result<String> {
        #[cfg(windows)]
        {
            let decoded = Zeroizing::new(STANDARD.decode(text.trim())?);
            let raw = Zeroizing::new(dpapi(&decoded, DEVICE_ENTROPY, false)?);
            Ok(String::from_utf8(raw.to_vec())?)
        }
        #[cfg(not(windows))]
        {
            let trimmed = text.trim();
            if trimmed.starts_with(ENC_PREFIX) {
                let key = os_master_key()
                    .ok_or_else(|| anyhow::anyhow!("OS keyring unavailable to decrypt device code"))?;
                let raw = open_with_key(key, AAD_DEVICE_CODE, trimmed)?;
                return Ok(String::from_utf8(raw.to_vec())?);
            }
            bail!("{text:?} isn't a control code")
        }
    }

    /// "我的设备"里的自动解锁 PIN 写进文件之前（Windows：当前用户 DPAPI；macOS / Linux：钥匙串主密钥加密或 0600 原样）
    pub fn seal_device_unlock_pin(pin: &str) -> Result<String> {
        #[cfg(windows)]
        {
            let protected =
                Zeroizing::new(dpapi(pin.as_bytes(), DEVICE_UNLOCK_PIN_ENTROPY, true)?);
            Ok(STANDARD.encode(&*protected))
        }
        #[cfg(not(windows))]
        {
            if let Some(key) = os_master_key() {
                return seal_with_key(key, AAD_DEVICE_UNLOCK_PIN, pin.as_bytes());
            }
            Ok(pin.to_string())
        }
    }

    pub fn open_device_unlock_pin(text: &str) -> Result<String> {
        #[cfg(windows)]
        {
            let decoded = Zeroizing::new(STANDARD.decode(text.trim())?);
            let raw = Zeroizing::new(dpapi(&decoded, DEVICE_UNLOCK_PIN_ENTROPY, false)?);
            Ok(String::from_utf8(raw.to_vec())?)
        }
        #[cfg(not(windows))]
        {
            let trimmed = text.trim();
            if trimmed.starts_with(ENC_PREFIX) {
                let key = os_master_key()
                    .ok_or_else(|| anyhow::anyhow!("OS keyring unavailable to decrypt unlock PIN"))?;
                let raw = open_with_key(key, AAD_DEVICE_UNLOCK_PIN, trimmed)?;
                return Ok(String::from_utf8(raw.to_vec())?);
            }
            bail!("stored unlock PIN isn't valid digits")
        }
    }

    #[cfg(windows)]
    fn dpapi(data: &[u8], entropy: &[u8], protect: bool) -> Result<Vec<u8>> {
        use anyhow::Context;
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        };

        let input = CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        };
        let entropy = CRYPT_INTEGER_BLOB {
            cbData: entropy.len() as u32,
            pbData: entropy.as_ptr() as *mut u8,
        };
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            if protect {
                CryptProtectData(
                    &input,
                    windows::core::w!("Airhand Plus"),
                    Some(&entropy),
                    None,
                    None,
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                )
                .context("CryptProtectData")?;
            } else {
                CryptUnprotectData(
                    &input,
                    None,
                    Some(&entropy),
                    None,
                    None,
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                )
                .context("CryptUnprotectData (was config.toml copied from another computer?)")?;
            }
            let slice = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
            let bytes = slice.to_vec();
            slice.zeroize();
            LocalFree(Some(HLOCAL(out.pbData.cast())));
            Ok(bytes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_trust_roundtrip_and_survives_regeneration() {
        let mut doc: DocumentMut = template().parse().unwrap();
        put_trust(&mut doc, "relay.example.com:4433", &[0xab; 32]);
        let text = doc.to_string();
        assert!(text.contains(&trust_comment()));
        assert_eq!(
            saved_trust(&text, "relay.example.com:4433"),
            Some([0xab; 32])
        );
        assert_eq!(saved_trust(&text, "other:4433"), None);
        put_trust(&mut doc, "other:4433", &[1; 32]);
        let text = doc.to_string();
        assert_eq!(text.lines().filter(|l| *l == "[server_trust]").count(), 1);
        assert_eq!(text.matches(trust_comment().as_str()).count(), 1);
        assert_eq!(saved_trust(&text, "other:4433"), Some([1; 32]));
        let again = regenerate(Some(&text)).unwrap().to_string();
        assert_eq!(saved_trust(&again, "other:4433"), Some([1; 32]));
        assert!(parse(&again).is_ok());
    }

    #[test]
    fn file_trust_persists_and_loads_server_trust() {
        let root = std::env::temp_dir().join(format!(
            "airhand-trust-test-{:016x}",
            rand::random::<u64>()
        ));
        let file = root.join(FILE_NAME);
        struct Reset(std::path::PathBuf);
        impl Drop for Reset {
            fn drop(&mut self) {
                TEST_PATH.with(|p| *p.borrow_mut() = None);
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _reset = Reset(root);
        TEST_PATH.with(|p| *p.borrow_mut() = Some(file.clone()));
        ensure_file().unwrap();

        let store = FileTrust::default();
        assert_eq!(store.load("airhand.rw2.cc:4433"), None);
        store.save("airhand.rw2.cc:4433", [0x5a; 32]);
        let fresh_store = FileTrust::default();
        assert_eq!(fresh_store.load("airhand.rw2.cc:4433"), Some([0x5a; 32]));
        assert_eq!(fresh_store.load("other.example.com:4433"), None);
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(saved_trust(&text, "airhand.rw2.cc:4433"), Some([0x5a; 32]));
    }

    #[test]
    fn fingerprint_check_matches_the_parser() {
        let hex = "ab".repeat(32);
        for s in [
            String::new(),
            hex.clone(),
            ["AB"; 32].join(":"),
            format!(" {hex}\n"),
            "ab".repeat(31),
            format!("sha256: {hex}"),
            "é".into(),
        ] {
            assert_eq!(
                super::fingerprint_is_valid(&s),
                airhand_link::net::parse_fingerprint(&s).is_ok(),
                "{s:?}"
            );
        }
    }

    #[test]
    fn template_and_edits_roundtrip() {
        let mut text = template();
        assert_eq!(parse(&text).unwrap(), Settings::default());

        text = text.replacen(
            "# server = \"relay.example.com:4433\"",
            "# 我的服务器\nserver = \"relay.example.com:4433\"",
            1,
        );
        let edit = |text: &str, f: &dyn Fn(&mut DocumentMut) -> Result<()>| {
            let mut doc: DocumentMut = text.parse().unwrap();
            f(&mut doc).unwrap();
            doc.to_string()
        };
        let code = Reclaim {
            code: 123_456,
            secret: [7; 16],
        };
        text = edit(&text, &|doc| {
            let t = doc["code"].as_table_mut().unwrap();
            t["code"] = toml_edit::value(i64::from(code.code));
            t["secret"] = toml_edit::value(secret::seal(&code.secret)?);
            doc["autostart"] = toml_edit::value(false);
            Ok(())
        });
        let s = parse(&text).unwrap();
        assert_eq!(s.server, "relay.example.com:4433");
        assert_eq!(s.code(), Some(code));
        assert!(!s.autostart);
        assert!(text.contains("# 我的服务器"));

        text = edit(&text, &|doc| {
            let t = doc["code"].as_table_mut().unwrap();
            t.remove("code");
            t.remove("secret");
            Ok(())
        });
        assert_eq!(parse(&text).unwrap().code(), None);
        assert!(text.contains("[code]"));

        let foreign = "[code]\ncode = 123456\nsecret = \"AAAA\"\n";
        assert_eq!(parse(foreign).unwrap().code(), None);
    }

    #[test]
    fn lock_on_end_is_saved() {
        let tpl = template();
        assert!(!tpl.contains("lock_on_end"));
        assert!(!parse(&tpl).unwrap().lock_on_end);

        let mut doc: DocumentMut = tpl.parse().unwrap();
        put_lock_on_end(&mut doc, true);
        let text = doc.to_string();
        let note = lock_on_end_note();
        let note = note.lines().next().unwrap();
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("missing {s:?}"));
        assert!(at(note) < at("lock_on_end = true"));
        assert!(at("lock_on_end = true") < at("[code]"));
        assert!(parse(&text).unwrap().lock_on_end);

        put_lock_on_end(&mut doc, false);
        let text = doc.to_string();
        assert_eq!(text.matches(note).count(), 1);
        assert_eq!(text.matches("lock_on_end = ").count(), 1);
        assert!(!parse(&text).unwrap().lock_on_end);

        put_lock_on_end(&mut doc, true);
        let again = regenerate(Some(&doc.to_string())).unwrap().to_string();
        assert!(parse(&again).unwrap().lock_on_end);
    }

    #[test]
    fn remote_terminal_is_saved() {
        let tpl = template();
        assert!(!tpl.contains("remote_terminal"));
        let s = parse(&tpl).unwrap();
        assert!(s.remote_terminal);
        assert_eq!(s.terminal_shell, None);

        let mut doc: DocumentMut = tpl.parse().unwrap();
        put_remote_terminal(&mut doc, false);
        let text = doc.to_string();
        let note = remote_terminal_note();
        let note = note.lines().next().unwrap();
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("missing {s:?}"));
        assert!(at(note) < at("remote_terminal = false"));
        assert!(!parse(&text).unwrap().remote_terminal);
        put_remote_terminal(&mut doc, true);
        assert_eq!(doc.to_string().matches("remote_terminal = ").count(), 1);

        put_remote_terminal(&mut doc, false);
        let again = regenerate(Some(&doc.to_string())).unwrap().to_string();
        assert!(!parse(&again).unwrap().remote_terminal);

        let shell = format!("terminal_shell = '\"C:\\Git\\bin\\bash.exe\" --login'\n{tpl}");
        assert_eq!(
            parse(&shell).unwrap().terminal_shell.as_deref(),
            Some("\"C:\\Git\\bin\\bash.exe\" --login")
        );
    }

    #[test]
    fn prevent_sleep_is_saved() {
        let tpl = template();
        assert!(!tpl.contains("prevent_sleep"));
        assert!(!parse(&tpl).unwrap().prevent_sleep);

        let mut doc: DocumentMut = tpl.parse().unwrap();
        put_prevent_sleep(&mut doc, true);
        let text = doc.to_string();
        let note = prevent_sleep_note();
        let note = note.lines().next().unwrap();
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("missing {s:?}"));
        assert!(at(note) < at("prevent_sleep = true"));
        assert!(at("prevent_sleep = true") < at("[code]"));
        assert!(parse(&text).unwrap().prevent_sleep);

        put_prevent_sleep(&mut doc, false);
        let text = doc.to_string();
        assert_eq!(text.matches(note).count(), 1);
        assert_eq!(text.matches("prevent_sleep = ").count(), 1);
        assert!(!parse(&text).unwrap().prevent_sleep);

        put_prevent_sleep(&mut doc, true);
        let again = regenerate(Some(&doc.to_string())).unwrap().to_string();
        assert!(parse(&again).unwrap().prevent_sleep);
    }

    #[test]
    fn pause_awdl_is_saved() {
        let tpl = template();
        assert!(!tpl.contains("pause_awdl"));
        assert!(!parse(&tpl).unwrap().pause_awdl);

        let mut doc: DocumentMut = tpl.parse().unwrap();
        put_pause_awdl(&mut doc, true);
        let text = doc.to_string();
        let note = pause_awdl_note();
        let note = note.lines().next().unwrap();
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("missing {s:?}"));
        assert!(at(note) < at("pause_awdl = true"));
        assert!(at("pause_awdl = true") < at("[code]"));
        assert!(parse(&text).unwrap().pause_awdl);

        put_pause_awdl(&mut doc, false);
        let text = doc.to_string();
        assert_eq!(text.matches(note).count(), 1);
        assert_eq!(text.matches("pause_awdl = ").count(), 1);
        assert!(!parse(&text).unwrap().pause_awdl);

        put_pause_awdl(&mut doc, true);
        let again = regenerate(Some(&doc.to_string())).unwrap().to_string();
        assert!(parse(&again).unwrap().pause_awdl);
    }

    #[test]
    fn update_settings_are_saved() {
        use crate::update::Channel;
        let tpl = template();
        assert!(!tpl.contains("update_channel") && !tpl.contains("check_updates"));
        let s = parse(&tpl).unwrap();
        assert_eq!((s.update_channel, s.check_updates), (Channel::Stable, true));

        let mut doc: DocumentMut = tpl.parse().unwrap();
        put_update_channel(&mut doc, Channel::Prerelease);
        put_check_updates(&mut doc, false);
        let text = doc.to_string();
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("missing {s:?}"));
        assert!(
            at(update_channel_note().lines().next().unwrap())
                < at("update_channel = \"prerelease\"")
        );
        assert!(at("check_updates = false") < at("[code]"));
        let s = parse(&text).unwrap();
        assert_eq!(
            (s.update_channel, s.check_updates),
            (Channel::Prerelease, false)
        );

        put_update_channel(&mut doc, Channel::Stable);
        let text = doc.to_string();
        assert_eq!(text.matches("update_channel = ").count(), 1);
        assert_eq!(parse(&text).unwrap().update_channel, Channel::Stable);

        put_update_channel(&mut doc, Channel::Prerelease);
        let again = parse(&regenerate(Some(&doc.to_string())).unwrap().to_string()).unwrap();
        assert_eq!(
            (again.update_channel, again.check_updates),
            (Channel::Prerelease, false)
        );

        let odd = parse(&format!("update_channel = \"beta\"\n{tpl}")).unwrap();
        assert_eq!(odd.update_channel, Channel::Stable);
    }

    fn device(code: &str) -> crate::devices::Device {
        crate::devices::Device {
            code: code.into(),
            alias: None,
            name: format!("PC-{code}"),
            os: "macOS 15.3".into(),
            resume: None,
            last_used: 1_762_597_230_000,
            quality: None,
            mouse: None,
            swap_ctrl_command: false,
            unlock_pin: None,
            host_key: None,
            prefs: None,
        }
    }

    #[test]
    fn security_state_roundtrip_and_survives_regeneration() {
        let mut doc: DocumentMut = template().parse().unwrap();
        let key = [9u8; 32];
        host_table(&mut doc).unwrap()["key"] =
            toml_edit::value(secret::seal_bytes(&key, secret::Kind::HostKey).unwrap());
        let t = host_table(&mut doc).unwrap();
        t["pairing"] =
            toml_edit::value(secret::seal_bytes(b"482913", secret::Kind::Pairing).unwrap());
        t["pairing_locked"] = toml_edit::value(true);
        let paired = vec![Paired {
            key: "cd".repeat(32),
            name: "DESIGN-PC".into(),
            since: 1_762_597_230_000,
        }];
        put_paired(&mut doc, &paired);
        let text = doc.to_string();
        assert!(text.contains(&host_comment()));
        assert!(text.contains(&paired_comment()));
        let s = host_security_in(&text.parse().unwrap());
        assert_eq!(s.key, Some(key));
        let state = PairingState {
            code: "482913".into(),
            locked: true,
            failures: 0,
            paired: paired.clone(),
        };
        assert_eq!(s.pairing, state);
        assert_eq!(parse(&text).unwrap(), Settings::default());
        let again = regenerate(Some(&text)).unwrap();
        let s = host_security_in(&again);
        assert_eq!(s.key, Some(key));
        assert_eq!(s.pairing, state);

        let mut doc = again;
        let next = PairingState {
            code: "731205".into(),
            locked: false,
            failures: 0,
            paired: Vec::new(),
        };
        let sealed = secret::seal_bytes(next.code.as_bytes(), secret::Kind::Pairing).unwrap();
        let t = host_table(&mut doc).unwrap();
        t["pairing"] = toml_edit::value(sealed);
        t["pairing_locked"] = toml_edit::value(next.locked);
        put_paired(&mut doc, &next.paired);
        let text = doc.to_string();
        assert!(!text.contains("[[paired]]"));
        let s = host_security_in(&text.parse().unwrap());
        assert_eq!((s.key, s.pairing), (Some(key), next));
    }

    #[test]
    fn language_is_saved() {
        assert_eq!(parse("").unwrap().language, None);
        assert_eq!(parse("language = \"en\"").unwrap().language, Some(Lang::En));
        assert_eq!(
            parse("language = \" zh \"").unwrap().language,
            Some(Lang::Zh)
        );
        assert_eq!(parse("language = \"fr\"").unwrap().language, None);

        let tpl = template();
        let mut doc: DocumentMut = tpl.parse().unwrap();
        put_language(&mut doc, Lang::En);
        let text = doc.to_string();
        let note = language_note();
        let note = note.lines().next().unwrap();
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("missing {s:?}"));
        assert!(
            text.starts_with(tpl.lines().next().unwrap()),
            "开头的说明不在第一行了"
        );
        assert!(at(note) < at("language = \"en\""));
        assert!(at("language = \"en\"") < at("[code]"));
        #[cfg(windows)]
        assert!(at("autostart = true") < at(note));
        for line in tpl.lines().filter(|l| !l.is_empty()) {
            assert!(text.contains(line), "少了 {line:?}");
        }
        assert_eq!(parse(&text).unwrap().language, Some(Lang::En));

        put_language(&mut doc, Lang::Zh);
        let text = doc.to_string();
        assert_eq!(text.matches(note).count(), 1);
        assert_eq!(text.matches("language = ").count(), 1);
        let s = parse(&text).unwrap();
        assert_eq!(s.language, Some(Lang::Zh));
        assert_eq!(
            s,
            Settings {
                language: Some(Lang::Zh),
                ..Settings::default()
            }
        );

        let again = regenerate(Some(&text)).unwrap().to_string();
        assert_eq!(parse(&again).unwrap().language, Some(Lang::Zh));
        assert_eq!(again.matches("language = ").count(), 1);
    }

    #[test]
    fn devices_in_the_file() {
        let mut doc: DocumentMut = template().parse().unwrap();
        put_devices(&mut doc, &[device("482913"), device("731205")]);
        let text = doc.to_string();
        assert_eq!(text.matches("[[device]]").count(), 2);
        assert!(text.find("[code]").unwrap() < text.find("[[device]]").unwrap());
        let comment = devices_comment();
        let first_line = comment.lines().next().unwrap();
        assert!(text.contains(first_line));
        let reread: DocumentMut = text.parse().unwrap();
        assert_eq!(
            crate::devices::entries(&reread),
            vec![device("482913"), device("731205")]
        );
        assert_eq!(parse(&text).unwrap(), Settings::default());

        let mut doc = reread;
        put_devices(&mut doc, &[device("731205")]);
        let text = doc.to_string();
        assert_eq!(text.matches("[[device]]").count(), 1);
        assert_eq!(text.matches(first_line).count(), 1);

        let mut doc: DocumentMut = text.parse().unwrap();
        put_devices(&mut doc, &[]);
        assert!(!doc.to_string().contains("[[device]]"));
        assert!(doc.to_string().contains("[code]"));
    }

    #[test]
    fn regenerate_keeps_state() {
        let mut doc: DocumentMut = template().parse().unwrap();
        doc["server"] = toml_edit::value("relay.example.com:4433");
        doc["autostart"] = toml_edit::value(false);
        let code = Reclaim {
            code: 654_321,
            secret: [9; 16],
        };
        let t = doc["code"].as_table_mut().unwrap();
        t["code"] = toml_edit::value(i64::from(code.code));
        t["secret"] = toml_edit::value(secret::seal(&code.secret).unwrap());
        put_devices(&mut doc, &[device("482913")]);
        let before = doc.to_string();

        let after = regenerate(Some(&before)).unwrap().to_string();
        let s = parse(&after).unwrap();
        assert_eq!(s.server, "relay.example.com:4433");
        assert_eq!(s.server_fp, DEFAULT_SERVER_FP);
        assert_eq!(s.code(), Some(code));
        assert_eq!(s.autostart, cfg!(target_os = "linux"));
        assert_eq!(
            crate::devices::entries(&after.parse().unwrap()),
            vec![device("482913")]
        );
        let tpl = template();
        let secret_note = tpl.lines().find(|l| l.starts_with("# secret")).unwrap();
        assert!(after.lines().next().unwrap().starts_with("# Airhand Plus"));
        assert!(after.find(secret_note).unwrap() < after.find("[code]").unwrap());

        let bare = format!(
            "[code]\ncode = 654321\nsecret = \"{}\"\n",
            secret::seal(&code.secret).unwrap()
        );
        let after = regenerate(Some(&bare)).unwrap().to_string();
        assert!(after.contains(secret_note));
        assert_eq!(parse(&after).unwrap().code(), Some(code));

        assert_eq!(regenerate(None).unwrap().to_string(), template());
        assert_eq!(regenerate(Some("[code")).unwrap().to_string(), template());
    }

    #[test]
    #[cfg(not(windows))]
    fn autostart_goes_after_the_header() {
        let tpl = template();
        let mut doc: DocumentMut = tpl.parse().unwrap();
        assert!(!doc.contains_key("autostart"));
        put_autostart(&mut doc, true);
        let text = doc.to_string();
        println!("{text}");
        let note = autostart_note();
        let note = note.lines().next().unwrap();
        let first_line = tpl.lines().next().unwrap();
        let fp_line = tpl.lines().find(|l| l.starts_with("# server_fp")).unwrap();
        let code_note = tpl
            .lines()
            .rev()
            .skip_while(|l| !l.starts_with("[code]"))
            .skip(1)
            .take_while(|l| l.starts_with('#'))
            .last()
            .unwrap();
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("missing {s:?}"));
        assert!(text.starts_with(first_line), "开头的说明不在第一行了");
        assert!(at(fp_line) < at(note));
        assert!(at(note) < at("autostart = true"));
        assert!(at("autostart = true") < at(code_note));
        assert!(at(code_note) < at("[code]"));
        assert!(text.contains(&format!("\n\n{note}")));
        assert!(text.contains(&format!("autostart = true\n\n{code_note}")));
        for line in tpl.lines().filter(|l| !l.is_empty()) {
            assert!(text.contains(line), "少了 {line:?}");
        }
        assert!(parse(&text).unwrap().autostart);

        put_autostart(&mut doc, false);
        let text = doc.to_string();
        assert_eq!(text.matches(note).count(), 1);
        assert!(!parse(&text).unwrap().autostart);

        let mine = tpl.replacen(
            "# server = \"relay.example.com:4433\"",
            "server = \"relay.example.com:4433\"",
            1,
        );
        let mut doc: DocumentMut = mine.parse().unwrap();
        put_autostart(&mut doc, true);
        let text = doc.to_string();
        assert!(text.starts_with(first_line));
        assert!(text.find("server = ").unwrap() < text.find("autostart = true").unwrap());
        let s = parse(&text).unwrap();
        assert!(s.autostart);
        assert_eq!(s.server, "relay.example.com:4433");
    }

    #[test]
    fn file_lifecycle() {
        use std::time::Instant;
        let root = std::env::temp_dir().join(format!(
            "airhand-config-test-{:016x}",
            rand::random::<u64>()
        ));
        let dir = root.join("airhand");
        let file = dir.join(FILE_NAME);
        TEST_PATH.with(|p| *p.borrow_mut() = Some(file.clone()));
        let wait_for = |what: &str, ok: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !ok() {
                assert!(Instant::now() < deadline, "timed out waiting for {what}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        #[cfg(unix)]
        let mode = |p: &Path| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(p).unwrap().permissions().mode() & 0o777
        };

        ensure_file().unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), template());
        #[cfg(unix)]
        {
            assert_eq!(mode(&file), 0o600);
            assert_eq!(mode(&dir), 0o700);
        }

        let code = Reclaim {
            code: 654_321,
            secret: [3; 16],
        };
        save_code(Some(code)).unwrap();
        let mut d = device("482913");
        save_devices(&crate::devices::for_file(vec![d.clone()]).unwrap()).unwrap();
        assert_eq!(crate::devices::load(), vec![d.clone()]);
        assert_eq!(parse(&read_text().unwrap()).unwrap().code(), Some(code));
        #[cfg(windows)]
        assert!(!read_text().unwrap().contains("code = \"482913\""));
        #[cfg(not(windows))]
        assert!(read_text().unwrap().contains("code = \"482913\""));

        keep_file();
        std::fs::remove_file(&file).unwrap();
        wait_for("the file to be recreated", &|| file.exists());
        let text = read_text().unwrap();
        assert!(text.starts_with("# Airhand Plus"));
        assert_eq!(parse(&text).unwrap().code(), Some(code));
        assert_eq!(crate::devices::load(), vec![d.clone()]);

        let edited = text.replace(
            "name = \"PC-482913\"",
            "name = \"PC-482913\"\nalias = \"书房\"",
        );
        assert_ne!(edited, text);
        std::fs::write(&file, edited).unwrap();
        d.alias = Some("书房".into());
        wait_for("the edit to be noticed", &|| {
            last().as_deref().is_some_and(|t| t.contains("书房"))
        });
        std::fs::remove_dir_all(&dir).unwrap();
        wait_for("the directory to be recreated", &|| file.exists());
        assert_eq!(crate::devices::load(), vec![d]);
        assert_eq!(parse(&read_text().unwrap()).unwrap().code(), Some(code));
        #[cfg(unix)]
        {
            assert_eq!(mode(&file), 0o600);
            assert_eq!(mode(&dir), 0o700);
        }

        STOP_KEEPING.store(true, std::sync::atomic::Ordering::Relaxed);
        std::thread::sleep(KEEP_CHECK * 4);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn server_address_rules() {
        for ok in [
            "relay.example.com:4433",
            "127.0.0.1:1",
            "[2001:db8::1]:65535",
            "中转.example:4433",
        ] {
            assert!(check_server(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "relay.example.com",
            ":4433",
            "relay:",
            "relay:0",
            "relay:65536",
            "relay:+443",
            "relay:44a",
            "re lay:4433",
            "2001:db8::1:4433",
            "[2001:db8::1:4433",
        ] {
            assert!(check_server(bad).is_err(), "{bad}");
        }
        let c = ServerChoice::new(" relay:4433 \n", &["AB"; 32].join(":")).unwrap();
        assert_eq!(c.server, "relay:4433");
        assert_eq!(c.fingerprint, "ab".repeat(32));
        assert_eq!(
            ServerChoice::new("relay:4433", " ").unwrap().fingerprint,
            ""
        );
        assert!(ServerChoice::new("relay:4433", "abcd").is_err());
        assert!(ServerChoice::new("relay", "").is_err());
    }

    #[test]
    fn server_settings_are_saved() {
        let tpl = template();
        let mut doc: DocumentMut = tpl.parse().unwrap();
        let fp = "cd".repeat(32);
        let mine = ServerChoice::new("relay.example.net:4433", &fp).unwrap();
        put_server(&mut doc, &mine);
        let text = doc.to_string();
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("missing {s:?}"));
        assert!(
            text.starts_with(tpl.lines().next().unwrap()),
            "开头的说明不在第一行了"
        );
        assert!(
            at(server_note().lines().next().unwrap()) < at("server = \"relay.example.net:4433\"")
        );
        assert!(at(&format!("server_fp = \"{fp}\"")) < at("[code]"));
        for line in tpl.lines().filter(|l| !l.is_empty()) {
            assert!(text.contains(line), "少了 {line:?}");
        }
        let s = parse(&text).unwrap();
        assert_eq!(
            (s.server.as_str(), s.server_fp.as_str()),
            ("relay.example.net:4433", fp.as_str())
        );

        let mut doc: DocumentMut = text.parse().unwrap();
        put_server(
            &mut doc,
            &ServerChoice::new("relay.example.org:4433", "").unwrap(),
        );
        let text = doc.to_string();
        assert_eq!(text.matches("\nserver = ").count(), 1);
        assert_eq!(
            text.matches(server_note().lines().next().unwrap()).count(),
            1
        );
        let s = parse(&text).unwrap();
        assert_eq!(s.server, "relay.example.org:4433");
        if DEFAULT_SERVER_FP.is_empty() {
            assert!(!text.contains("\nserver_fp = "));
        } else {
            assert!(text.contains("\nserver_fp = \"\""));
            assert_eq!(s.server_fp, "");
        }
        let again = parse(&regenerate(Some(&text)).unwrap().to_string()).unwrap();
        assert_eq!((again.server, again.server_fp), (s.server, s.server_fp));

        let mut doc: DocumentMut = text.parse().unwrap();
        put_server(
            &mut doc,
            &ServerChoice::new(DEFAULT_SERVER, DEFAULT_SERVER_FP).unwrap(),
        );
        let text = doc.to_string();
        assert_eq!(text, tpl);
        assert_eq!(parse(&text).unwrap(), Settings::default());

        let mut doc: DocumentMut = tpl.parse().unwrap();
        put_server(&mut doc, &mine);
        put_language(&mut doc, Lang::En);
        put_server(
            &mut doc,
            &ServerChoice::new(DEFAULT_SERVER, DEFAULT_SERVER_FP).unwrap(),
        );
        let text = doc.to_string();
        assert!(
            text.starts_with(tpl.lines().next().unwrap()),
            "开头的说明不在第一行了"
        );
        for line in tpl.lines().filter(|l| !l.is_empty()) {
            assert!(text.contains(line), "少了 {line:?}");
        }
        assert!(
            !text.contains("\nserver = ") && !text.contains(server_note().lines().next().unwrap())
        );
        let s = parse(&text).unwrap();
        assert_eq!(s.language, Some(Lang::En));
        assert_eq!(s.server, DEFAULT_SERVER);

        let hand = tpl.replacen(
            "# server = \"relay.example.com:4433\"",
            "# 我的服务器\nserver = \"relay.example.com:4433\"",
            1,
        );
        let mut doc: DocumentMut = hand.parse().unwrap();
        put_server(&mut doc, &mine);
        let text = doc.to_string();
        assert!(text.contains("# 我的服务器\nserver = \"relay.example.net:4433\""));
    }

    #[test]
    fn bundle_id_matches_tauri_conf() {
        let conf = include_str!("../tauri.conf.json");
        assert!(conf.contains(&format!("\"identifier\": \"{BUNDLE_ID}\"")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_hw_encoder_config_roundtrip() {
        let s = parse("hw_encoder = \"nvenc\"\nvaapi_device = \"/dev/dri/renderD128\"\n").unwrap();
        assert_eq!(s.hw_encoder, HwEncoderPref::Nvenc);
        assert_eq!(s.vaapi_device.as_deref(), Some("/dev/dri/renderD128"));

        let s = parse("hw_encoder = \"VAAPI\"\n").unwrap();
        assert_eq!(s.hw_encoder, HwEncoderPref::Vaapi);

        let s = parse("hw_encoder = \"software\"\n").unwrap();
        assert_eq!(s.hw_encoder, HwEncoderPref::Software);

        let s = parse("hw_encoder = \"invalid\"\n").unwrap();
        assert_eq!(s.hw_encoder, HwEncoderPref::Auto);

        let regen = regenerate(Some(
            "hw_encoder = \"vaapi\"\nvaapi_device = \"/dev/dri/renderD128\"\n",
        ))
        .unwrap()
        .to_string();
        assert!(
            regen.starts_with("# Airhand Plus"),
            "regenerated config must keep the file header banner first:\n{regen}"
        );
        let parsed = parse(&regen).unwrap();
        assert_eq!(parsed.hw_encoder, HwEncoderPref::Vaapi);
        assert_eq!(parsed.vaapi_device.as_deref(), Some("/dev/dri/renderD128"));
    }

    #[test]
    fn account_session_and_host_binding_roundtrip_and_survive_regeneration() {
        let mut doc: DocumentMut = template().parse().unwrap();
        let auth_a = AccountAuth {
            server: "a.example.com:4433".into(),
            api_url: Some("https://a.example.com:8443".into()),
            token: "ahs_token_a".into(),
            user_id: "u1".into(),
            username: "alice".into(),
            display_name: "Alice".into(),
            role: "user".into(),
        };
        let auth_b = AccountAuth {
            server: "b.example.com:4433".into(),
            api_url: None,
            token: "ahs_token_b".into(),
            user_id: "u2".into(),
            username: "bob".into(),
            display_name: "Bob".into(),
            role: "admin".into(),
        };

        let entries =
            prepare_account_sessions_in_doc(Some(&doc), &auth_a.server, Some(&auth_a)).unwrap();
        put_account_sessions_in_doc(&mut doc, &entries).unwrap();
        let entries =
            prepare_account_sessions_in_doc(Some(&doc), &auth_b.server, Some(&auth_b)).unwrap();
        put_account_sessions_in_doc(&mut doc, &entries).unwrap();

        if let Some(arr) = doc
            .get_mut("account")
            .and_then(|t| t.get_mut("sessions"))
            .and_then(|v| v.as_array_mut())
        {
            arr.push("not-valid-for-this-user-###");
        }

        assert_eq!(
            read_account_session_from_doc(&doc, "a.example.com:4433"),
            Some(auth_a.clone())
        );
        assert_eq!(
            read_account_session_from_doc(&doc, "b.example.com:4433"),
            Some(auth_b.clone())
        );
        assert_eq!(
            read_account_session_from_doc(&doc, "c.example.com:4433"),
            None
        );

        let binding = HostBinding {
            server: "a.example.com:4433".into(),
            device_id: "dev1".into(),
            device_token: "ahd_dev1".into(),
            user_id: "u1".into(),
            username: "alice".into(),
        };
        put_host_binding_in_doc(&mut doc, &binding).unwrap();
        assert_eq!(
            read_host_binding_from_doc(&doc, "a.example.com:4433"),
            Some(binding.clone())
        );
        assert_eq!(read_host_binding_from_doc(&doc, "b.example.com:4433"), None);

        let regen = regenerate(Some(&doc.to_string())).unwrap();
        assert_eq!(
            read_account_session_from_doc(&regen, "a.example.com:4433"),
            Some(auth_a)
        );
        assert_eq!(
            read_account_session_from_doc(&regen, "b.example.com:4433"),
            Some(auth_b.clone())
        );
        assert_eq!(
            read_host_binding_from_doc(&regen, "a.example.com:4433"),
            Some(binding.clone())
        );

        let after_logout_a =
            prepare_account_sessions_in_doc(Some(&regen), "a.example.com:4433", None).unwrap();
        assert_eq!(after_logout_a.len(), 2);
        let mut cleared_doc = regen.clone();
        put_account_sessions_in_doc(&mut cleared_doc, &after_logout_a).unwrap();
        assert_eq!(
            read_account_session_from_doc(&cleared_doc, "a.example.com:4433"),
            None
        );
        assert_eq!(
            read_account_session_from_doc(&cleared_doc, "b.example.com:4433"),
            Some(auth_b)
        );

        let mut binding_doc = regen;
        clear_host_binding_in_doc(&mut binding_doc, Some("b.example.com:4433"));
        assert_eq!(
            read_host_binding_from_doc(&binding_doc, "a.example.com:4433"),
            Some(binding)
        );
        clear_host_binding_in_doc(&mut binding_doc, Some("a.example.com:4433"));
        assert_eq!(
            read_host_binding_from_doc(&binding_doc, "a.example.com:4433"),
            None
        );
    }

    #[test]
    fn client_settings_sections_roundtrip_and_survive_regenerate() {
        let dir = std::env::temp_dir().join(format!(
            "airhand-cfg-settings-{}-{}",
            std::process::id(),
            crate::client_settings::now_unix_secs()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("config.toml");
        struct Guard(PathBuf);
        impl Drop for Guard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _guard = Guard(dir);

        let tpl = template();
        assert_eq!(parse(&tpl).unwrap().proxy.mode, ProxyMode::None);

        let initial_sec = apply_lock_password_hash(StoredSecurityConfig::default(), Some("hash-1"));
        assert!(initial_sec.app_lock_enabled);
        assert!(!initial_sec.app_lock_on_open);
        assert_eq!(initial_sec.app_lock_password_hash.as_deref(), Some("hash-1"));

        let disabled_keep = apply_lock_password_hash(
            StoredSecurityConfig {
                app_lock_enabled: false,
                app_lock_password_hash: Some("hash-1".into()),
                ..Default::default()
            },
            Some("hash-2"),
        );
        assert!(!disabled_keep.app_lock_enabled);
        assert_eq!(disabled_keep.app_lock_password_hash.as_deref(), Some("hash-2"));

        let cleared_sec = apply_lock_password_hash(
            StoredSecurityConfig {
                app_lock_enabled: true,
                app_lock_on_open: true,
                app_lock_password_hash: Some("hash-2".into()),
                ..Default::default()
            },
            None,
        );
        assert!(!cleared_sec.app_lock_enabled);
        assert!(!cleared_sec.app_lock_on_open);
        assert_eq!(cleared_sec.app_lock_password_hash, None);

        let mut doc: DocumentMut = tpl.parse().unwrap();

        let disp = DisplaySettings {
            enhance: "high".into(),
            local_cursor: false,
            system_cursor: true,
            software_cursor: true,
            play_remote_sound: false,
            scroll_style: "edge".into(),
        };
        let disp_clean = disp.sanitized();
        write_display_in_doc(&mut doc, &disp_clean).unwrap();

        let kb = KeyboardSettings {
            passthrough: HotkeyPassthroughSettings {
                enabled: true,
                alt_tab: false,
                console_tab_switch: true,
                ..Default::default()
            },
            mac: MacKeymapSettings {
                remote_preset: "swapCtrlCmd".into(),
                local_mac_cmd_mode: "cmdToCtrl".into(),
                local_mac_opt_mode: "meta".into(),
                ..Default::default()
            },
            custom_hotkeys: vec![CustomHotkeyRule {
                id: "r1".into(),
                code: "KeyK".into(),
                ctrl: true,
                alt: false,
                shift: true,
                meta: false,
                action: "local".into(),
                enabled: true,
            }],
        };
        let kb_clean = kb.sanitized();
        write_keyboard_in_doc(&mut doc, &kb_clean).unwrap();

        let gp = GamepadSettings {
            rumble_enabled: false,
            rumble_intensity: 140,
            deadzone: 40,
        };
        let gp_clean = gp.sanitized();
        assert_eq!(gp_clean.rumble_intensity, 100);
        assert_eq!(gp_clean.deadzone, 25);
        write_gamepad_in_doc(&mut doc, &gp_clean).unwrap();

        let hash = crate::client_settings::hash_lock_password("pass1234").unwrap();
        let sec = StoredSecurityConfig {
            allow_remote_control: false,
            pairing_refresh: PairingRefresh::Daily,
            disable_usb_input: false,
            host_route: Default::default(),
            force_view_only: false,
            remember_wayland: false,
            native_wlr: false,
            allow_clipboard_sync: false,
            dnd_enabled: true,
            dnd_start: "23:15".into(),
            dnd_end: "07:30".into(),
            app_lock_enabled: true,
            auto_lock_minutes: 15,
            app_lock_on_open: true,
            app_lock_password_hash: Some(hash.clone()),
        };
        let sec_clean = sec.sanitized();
        write_security_in_doc(&mut doc, &sec_clean).unwrap();

        let proxy = ProxyConfig {
            mode: ProxyMode::Socks5,
            host: "127.0.0.1".into(),
            port: 10808,
            username: "u1".into(),
            password: "pw!".into(),
            no_proxy: "localhost,.local".into(),
            smart_tun_routing: true,
            physical_only: true,
        };
        let sealed = secret::seal_bytes(proxy.password.as_bytes(), secret::Kind::ProxyPassword)
            .unwrap();
        write_proxy_in_doc(&mut doc, &proxy, Some(&sealed)).unwrap();
        put_privacy_policy(&mut doc, PrivacyPolicy::Disabled);

        std::fs::write(&file, doc.to_string()).unwrap();
        let raw = std::fs::read_to_string(&file).unwrap();
        let parsed = parse(&raw).unwrap();
        assert_eq!(parsed.display, disp_clean);
        assert!(!parsed.keyboard.passthrough.alt_tab);
        assert!(parsed.keyboard.passthrough.console_tab_switch);
        assert_eq!(parsed.keyboard.mac.remote_ctrl, "meta");
        assert_eq!(parsed.keyboard.custom_hotkeys.len(), 1);
        assert_eq!(parsed.gamepad, gp_clean);
        assert_eq!(parsed.security, sec_clean);
        assert_eq!(parsed.proxy, proxy);
        assert_eq!(parsed.privacy_policy, PrivacyPolicy::Disabled);

        let regen = regenerate(Some(&raw)).unwrap().to_string();
        let after = parse(&regen).unwrap();
        assert_eq!(after.display, disp_clean);
        assert_eq!(after.keyboard, parsed.keyboard);
        assert_eq!(after.gamepad, gp_clean);
        assert_eq!(after.security, sec_clean);
        assert_eq!(after.proxy, proxy);
        assert_eq!(after.privacy_policy, PrivacyPolicy::Disabled);

        let out_of_range = "[gamepad]\nrumble_enabled = true\nrumble_intensity = 999\ndeadzone = -5\n";
        let clamped = parse(out_of_range).unwrap().gamepad;
        assert!(clamped.rumble_enabled);
        assert_eq!(clamped.rumble_intensity, 100);
        assert_eq!(clamped.deadzone, 0);
    }

    #[test]
    fn privacy_policy_preserves_the_old_permission_and_defaults_to_manual() {
        use PrivacyPolicy::*;
        let policy = |s: &str| parse(s).unwrap().privacy_policy;
        assert_eq!(policy(&template()), Manual);
        assert_eq!(policy("privacy_mode = true"), Manual);
        assert_eq!(policy("privacy_mode = false"), Disabled);
        assert_eq!(policy("privacy_on_start = true"), Automatic);
        assert_eq!(policy("privacy_on_start = 'true'"), Manual);
        let conflict = "privacy_mode = false\nprivacy_on_start = true\n[code]\n";
        assert_eq!(policy(conflict), Disabled);
        assert_eq!(
            policy(&regenerate(Some(conflict)).unwrap().to_string()),
            Disabled
        );

        let mut doc = regenerate(None).unwrap();
        for p in [Automatic, Disabled, Manual] {
            put_privacy_policy(&mut doc, p);
            let text = doc.to_string();
            assert_eq!(text.matches("privacy_mode = ").count(), 1);
            assert_eq!(text.matches("privacy_on_start = ").count(), 1);
            assert_eq!(policy(&text), p);
            assert_eq!(policy(&regenerate(Some(&text)).unwrap().to_string()), p);
        }
    }

    #[cfg(windows)]
    #[test]
    fn privacy_method_does_not_grant_permission() {
        let defaults = parse(&template()).unwrap();
        assert_eq!(
            defaults.privacy_saver,
            crate::sysinfo::windows_build() >= 19041
        );
        assert!(!defaults.privacy_saver_usb);
        let invalid = parse("privacy_saver_usb = 'true'").unwrap();
        assert!(!invalid.privacy_saver_usb);
        let mut doc: DocumentMut = "privacy_mode = false\n[code]\n".parse().unwrap();
        put_privacy_saver(&mut doc, true);
        put_privacy_saver_usb(&mut doc, true);
        let text = doc.to_string();
        let settings = parse(&text).unwrap();
        assert_eq!(settings.privacy_policy, PrivacyPolicy::Disabled);
        assert!(settings.privacy_saver);
        assert!(settings.privacy_saver_usb);
        let again = regenerate(Some(&text)).unwrap();
        let reparsed = parse(&again.to_string()).unwrap();
        assert!(reparsed.privacy_saver);
        assert!(reparsed.privacy_saver_usb);
        put_privacy_saver(&mut doc, false);
        let again = regenerate(Some(&doc.to_string())).unwrap();
        let settings = parse(&again.to_string()).unwrap();
        assert_eq!(settings.privacy_policy, PrivacyPolicy::Disabled);
        assert!(!settings.privacy_saver);
        assert!(settings.privacy_saver_usb);
        put_privacy_saver_usb(&mut doc, false);
        assert!(!parse(&doc.to_string()).unwrap().privacy_saver_usb);
    }

    #[test]
    fn gpu_config_roundtrip() {
        let tpl = template();
        let mut doc: DocumentMut = tpl.parse().unwrap();

        let dev = crate::host::gpu::GpuPreference::Device {
            id: "dxgi:10de:2786:0".to_string(),
        };
        put_gpu(&mut doc, &dev);
        let parsed = parse(&doc.to_string()).unwrap();
        assert_eq!(parsed.gpu, dev);

        let regen = regenerate(Some(&doc.to_string())).unwrap();
        assert_eq!(parse(&regen.to_string()).unwrap().gpu, dev);

        let sw = crate::host::gpu::GpuPreference::Software;
        put_gpu(&mut doc, &sw);
        assert_eq!(parse(&doc.to_string()).unwrap().gpu, sw);
        let regen_sw = regenerate(Some(&doc.to_string())).unwrap();
        assert_eq!(parse(&regen_sw.to_string()).unwrap().gpu, sw);

        put_setting(
            &mut doc,
            "hw_encoder",
            toml_edit::value("nvenc"),
            || "# legacy\n".to_string(),
        );
        put_setting(
            &mut doc,
            "vaapi_device",
            toml_edit::value("/dev/dri/renderD128"),
            || "# legacy\n".to_string(),
        );
        remove_setting(&mut doc, "gpu");
        clear_legacy_linux_gpu(&mut doc);
        let cleared = parse(&doc.to_string()).unwrap();
        assert_eq!(cleared.gpu, crate::host::gpu::GpuPreference::Auto);
        let regen_auto = regenerate(Some(&doc.to_string())).unwrap();
        assert!(regen_auto.get("gpu").is_none());
    }

    #[cfg(not(windows))]
    #[test]
    fn enc1_roundtrip_and_domain_separation_and_legacy_compat() {
        let key = [0x42u8; 32];
        let other_key = [0x99u8; 32];
        let payload = b"secret-session-token-1234";
        let sealed = secret::seal_with_key(&key, b"airhand:user-session:v1", payload).unwrap();
        assert!(sealed.starts_with("enc1:"));

        let opened = secret::open_with_key(&key, b"airhand:user-session:v1", &sealed).unwrap();
        assert_eq!(opened.as_slice(), payload);

        // Domain separation rejects wrong AAD
        assert!(secret::open_with_key(&key, b"airhand:proxy-password:v1", &sealed).is_err());
        // Wrong key rejects
        assert!(secret::open_with_key(&other_key, b"airhand:user-session:v1", &sealed).is_err());

        // Tampered ciphertext rejects
        use base64::Engine;
        let mut bytes = base64::engine::general_purpose::STANDARD
            .decode(sealed.strip_prefix("enc1:").unwrap())
            .unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0x01;
        let tampered = format!(
            "enc1:{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        );
        assert!(secret::open_with_key(&key, b"airhand:user-session:v1", &tampered).is_err());

        // Legacy unprefixed base64 remains readable via open_bytes when not prefixed with enc1:
        let legacy = base64::engine::general_purpose::STANDARD.encode(b"legacy-key");
        assert_eq!(
            secret::open_bytes(&legacy, secret::Kind::HostKey).unwrap(),
            b"legacy-key"
        );
    }
}
