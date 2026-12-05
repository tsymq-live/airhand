//! 控制台的"我的设备"：连接过的电脑，保存在 config.toml 的 `[[device]]` 里（和控制码等设置在同一个文件，见 [`crate::config`]）。
//!
//! ```toml
//! [[device]]
//! code = "482913"
//! name = "DESIGN-WS"
//! alias = "设计部"
//! os = "Windows 11 Pro"
//! last_used = 2026-11-08T10:20:30Z
//! quality = { fps = 30, bitrate_kbps = 4000, max_short = 1080, adaptive = true, codec = "h264" }
//! mouse = "game"
//! resume = "q83vEjRWeJCrze8SNFZ4kA=="
//! host_key = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
//! ```
//!
//! `mouse` 是上次用的鼠标模式（控制台的"桌面" / "游戏"，没有就是"自动"）。
//! `swap_ctrl_command = true`：操作这台 Mac 时互换 Ctrl 和 Command；默认关闭。
//!
//! `host_key` 是那台电脑的端到端加密公钥（第一次连上时记下，见 `airhand_link::controller` 的"端到端加密"）：
//! 之后只认它，对不上就警告。是公钥，不用加密。
//!
//! 控制码能直接控制那台电脑，相当于钥匙：
//! * Windows：config.toml 在安装目录里，本机的所有账户都能读，所以 `code` 用**当前用户**的 DPAPI 加密，
//!   别的账户、别的电脑都解不开。解不开的（别的账户保存的）原样保留，不显示；
//! * macOS / Linux：文件在用户自己的目录里，权限 600（见 [`crate::config`]），`code` 直接写 6 位数字。
//!
//! 手动添加时 `code` 写 6 位数字在所有平台上都可以。

use airhand_proto::session::{Codec, QualitySettings};
use airhand_proto::signal::ResumeToken;
use anyhow::Result;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use toml_edit::{Array, Datetime, InlineTable, Item, Table, Value};
use tracing::warn;

/// 每个账户最多保存多少台（控制台也按这个数截断）
pub const MAX: usize = 50;
/// 文件里最多多少项（含 Windows 上别的账户保存的）
pub const MAX_IN_FILE: usize = 200;
/// 名称等文字的长度上限（字符）
const MAX_TEXT: usize = 200;
/// 加密后的 `code` 的长度上限
const MAX_CODE: usize = 1024;
const VALID_MUTED_NOTICES: &[&str] = &[
    "audioFailed",
    "noOpus",
    "gamepadUnavailable",
    "awdl",
    "windowsToGo",
    "wayland",
    "iosViewOnly",
    "androidNoInput",
];

/// 单台设备的连接与会话偏好（和 `client/src/lib/device-prefs.ts` 及云端 `prefs_json` 对应）。
/// `quality`、`mouse`、`swap_ctrl_command` 仍写在设备顶层，其余偏好与时间戳存在这里（`[device.prefs]` / `prefs = { ... }`）。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DevicePrefs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_display: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub av_sync: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mic: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clipboard_sync: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gamepad: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_displays: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted_notices: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
}

impl DevicePrefs {
    pub fn is_empty(&self) -> bool {
        self.privacy.is_none()
            && self.virtual_display.is_none()
            && self.virtual_width.is_none()
            && self.virtual_height.is_none()
            && self.audio.is_none()
            && self.av_sync.is_none()
            && self.mic.is_none()
            && self.clipboard_sync.is_none()
            && self.gamepad.is_none()
            && self.scale_mode.is_none()
            && self.zoom.is_none()
            && self.all_displays.is_none()
            && self.display_name.is_none()
            && self.muted_notices.is_none()
            && self.updated_at.is_none()
    }

    pub fn normalize(mut self) -> Option<Self> {
        let (vw, vh) = match (self.virtual_width, self.virtual_height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => {
                let s = airhand_proto::session::VirtualDisplayConfig {
                    on: true,
                    width: w,
                    height: h,
                }
                .sanitized();
                (Some(s.width), Some(s.height))
            }
            _ => (None, None),
        };
        self.virtual_width = vw;
        self.virtual_height = vh;
        self.scale_mode = self
            .scale_mode
            .as_deref()
            .and_then(scale_mode)
            .map(Into::into);
        self.zoom = self
            .zoom
            .filter(|z| z.is_finite() && (1.0..=4.0).contains(z));
        self.display_name = self
            .display_name
            .as_deref()
            .map(clip)
            .filter(|s| !s.is_empty());
        self.muted_notices = self.muted_notices.map(|list| {
            let mut out = Vec::new();
            for k in list {
                if VALID_MUTED_NOTICES.contains(&k.as_str()) && !out.contains(&k) {
                    out.push(k);
                }
            }
            out
        });
        self.updated_at = self.updated_at.filter(|&ts| ts > 0);
        (!self.is_empty()).then_some(self)
    }
}

/// 一台设备。和控制台之间是 JSON（camelCase）；`code` 在内存里是 6 位数字，写进文件之前才加密（[`seal`]）
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub code: String,
    /// 用户起的名字（为空时显示对方的设备名）
    #[serde(default)]
    pub alias: Option<String>,
    /// 对方的设备名
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub os: String,
    /// 重连凭证：对方不在线时等它上线，不算猜码
    #[serde(default)]
    pub resume: Option<ResumeToken>,
    /// 对方的端到端加密公钥（64 位十六进制）
    #[serde(default)]
    pub host_key: Option<String>,
    /// 最后一次连接的时间（Unix 毫秒）
    #[serde(default)]
    pub last_used: i64,
    /// 上次用的画质
    #[serde(default)]
    pub quality: Option<QualitySettings>,
    /// 上次用的鼠标模式："desktop" / "game"，`None` 是自动（不认识的也当自动，见 [`mouse_mode`]）
    #[serde(default)]
    pub mouse: Option<String>,
    #[serde(default)]
    pub swap_ctrl_command: bool,
    /// Windows 自动解锁纯数字 PIN（仅保存在本机，不上传云端；Windows 上以当前用户 DPAPI 加密）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlock_pin: Option<String>,
    /// 防窥、声音、麦克风、缩放、显示器等其余每台设备的独立配置
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefs: Option<DevicePrefs>,
}

impl std::fmt::Debug for Device {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Device")
            .field("code", &self.code)
            .field("alias", &self.alias)
            .field("name", &self.name)
            .field("os", &self.os)
            .field("resume", &self.resume)
            .field("host_key", &self.host_key)
            .field("last_used", &self.last_used)
            .field("quality", &self.quality)
            .field("mouse", &self.mouse)
            .field("swap_ctrl_command", &self.swap_ctrl_command)
            .field("unlock_pin", &self.unlock_pin.as_ref().map(|_| "[REDACTED]"))
            .field("prefs", &self.prefs)
            .finish()
    }
}

/// 认识的鼠标模式（自动是默认，不记）
fn mouse_mode(s: &str) -> Option<&'static str> {
    match s.trim() {
        "desktop" => Some("desktop"),
        "game" => Some("game"),
        _ => None,
    }
}

/// 认识的显示比例模式
fn scale_mode(s: &str) -> Option<&'static str> {
    match s.trim() {
        "fit" => Some("fit"),
        "native" => Some("native"),
        _ => None,
    }
}

/// 6 位数字、不以 0 开头（与 airhand_proto::parse_code 相同）
pub fn valid_code(code: &str) -> bool {
    code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()) && !code.starts_with('0')
}

fn clip(s: &str) -> String {
    s.trim().chars().take(MAX_TEXT).collect()
}

/// 整理控制台发来的列表：去掉无效的、重复的，按最后连接时间排序，最多 [`MAX`] 台
pub fn normalize(mut list: Vec<Device>) -> Vec<Device> {
    list.retain(|d| valid_code(&d.code));
    list.sort_by_key(|d| std::cmp::Reverse(d.last_used));
    let mut seen = std::collections::HashSet::new();
    list.retain(|d| seen.insert(d.code.clone()));
    list.truncate(MAX);
    for d in &mut list {
        d.name = clip(&d.name);
        d.os = clip(&d.os);
        d.alias = d.alias.as_deref().map(clip).filter(|a| !a.is_empty());
        d.host_key = d.host_key.as_deref().and_then(host_key);
        d.mouse = d.mouse.as_deref().and_then(mouse_mode).map(Into::into);
        d.unlock_pin = d
            .unlock_pin
            .as_deref()
            .map(str::trim)
            .filter(|p| airhand_proto::session::valid_unlock_pin(p))
            .map(ToString::to_string);
        d.prefs = d.prefs.take().and_then(DevicePrefs::normalize);
    }
    list
}

/// 64 位十六进制的公钥（小写）；不像样的不要
fn host_key(s: &str) -> Option<String> {
    let k = s.trim().to_ascii_lowercase();
    airhand_link::secure::unhex32(&k).map(|_| k)
}

// ───────────────────────────── 读 ─────────────────────────────

/// 配置文件里本账户的设备（文件不存在、没有设备时为空）
pub fn load() -> Vec<Device> {
    let Some(text) = crate::config::read_text() else {
        return Vec::new();
    };
    let Ok(doc) = text.parse::<toml_edit::DocumentMut>() else {
        warn!("config.toml isn't valid TOML, can't read the saved devices");
        return Vec::new();
    };
    let list = entries(&doc).into_iter().filter_map(open).collect();
    normalize(list)
}

/// 文件里的所有项（`code` 还没解密）
pub fn entries(doc: &toml_edit::DocumentMut) -> Vec<Device> {
    let Some(arr) = doc.get("device").and_then(Item::as_array_of_tables) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(from_table)
        .take(MAX_IN_FILE)
        .collect()
}

fn from_table(t: &Table) -> Option<Device> {
    let str_of = |k: &str| {
        t.get(k)
            .and_then(Item::as_str)
            .map(clip)
            .unwrap_or_default()
    };
    let code = t.get("code")?.as_str()?.trim().to_string();
    if code.is_empty() || code.len() > MAX_CODE {
        return None;
    }
    let unlock_pin = t
        .get("unlock_pin")
        .and_then(Item::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s.len() <= MAX_CODE);
    let alias = str_of("alias");
    Some(Device {
        code,
        alias: (!alias.is_empty()).then_some(alias),
        name: str_of("name"),
        os: str_of("os"),
        resume: t
            .get("resume")
            .and_then(Item::as_str)
            .and_then(|s| STANDARD.decode(s.trim()).ok())
            .and_then(|b| ResumeToken::try_from(b.as_slice()).ok()),
        last_used: match t.get("last_used") {
            Some(Item::Value(Value::Datetime(d))) => to_millis(d.value()).unwrap_or(0),
            Some(Item::Value(Value::Integer(i))) => *i.value(),
            _ => 0,
        },
        quality: t.get("quality").and_then(quality_from),
        mouse: t
            .get("mouse")
            .and_then(Item::as_str)
            .and_then(mouse_mode)
            .map(Into::into),
        swap_ctrl_command: t.get("swap_ctrl_command").and_then(Item::as_bool) == Some(true),
        unlock_pin,
        host_key: t.get("host_key").and_then(Item::as_str).and_then(host_key),
        prefs: t.get("prefs").and_then(prefs_from),
    })
}

fn prefs_from(item: &Item) -> Option<DevicePrefs> {
    let t = item.as_table_like()?;
    let b = |k: &str| t.get(k).and_then(Item::as_bool);
    let u = |k: &str| {
        t.get(k)
            .and_then(Item::as_integer)
            .and_then(|v| u32::try_from(v).ok())
    };
    let display_name = t
        .get("display_name")
        .and_then(Item::as_str)
        .map(clip)
        .filter(|s| !s.is_empty());
    let zoom = t
        .get("zoom")
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)));
    let muted_notices = t.get("muted_notices").and_then(Item::as_array).map(|arr| {
        arr.iter()
            .filter_map(|v| v.as_str().map(Into::into))
            .collect::<Vec<String>>()
    });
    DevicePrefs {
        privacy: b("privacy"),
        virtual_display: b("virtual_display"),
        virtual_width: u("virtual_width"),
        virtual_height: u("virtual_height"),
        audio: b("audio"),
        av_sync: b("av_sync"),
        mic: b("mic"),
        clipboard_sync: b("clipboard_sync"),
        gamepad: b("gamepad"),
        scale_mode: t.get("scale_mode").and_then(Item::as_str).map(Into::into),
        zoom,
        all_displays: b("all_displays"),
        display_name,
        muted_notices,
        updated_at: t.get("updated_at").and_then(Item::as_integer),
    }
    .normalize()
}

fn quality_from(item: &Item) -> Option<QualitySettings> {
    let t = item.as_table_like()?;
    let int = |k: &str| t.get(k).and_then(Item::as_integer);
    // 和界面的 JSON 一样的名字（"h264"）；之前的版本写的是 "H264"，也认
    let codec = Codec::from_name(&t.get("codec").and_then(Item::as_str)?.to_ascii_lowercase())?;
    Some(QualitySettings {
        fps: u8::try_from(int("fps")?)
            .ok()
            .filter(|f| (1..=120).contains(f))?,
        bitrate_kbps: u32::try_from(int("bitrate_kbps")?).ok()?,
        max_short: u16::try_from(int("max_short")?).ok()?,
        adaptive: t.get("adaptive").and_then(Item::as_bool)?,
        codec,
        // 画不画光标跟着鼠标模式走（上面的 `mouse`），不算画质
        draw_cursor: false,
    })
}

/// 解开 `code` 与 `unlock_pin`：明文数字原样使用（macOS / Linux，或者手动添加的）；Windows 上其余的按 DPAPI 解密。
/// `code` 解不开（别的账户保存的、坏了的）返回 `None`；`unlock_pin` 解不开或无效时仅丢弃 `unlock_pin`
fn open(mut d: Device) -> Option<Device> {
    if !valid_code(&d.code) {
        d.code = crate::config::secret::open_device_code(&d.code).ok()?;
        if !valid_code(&d.code) {
            return None;
        }
    }
    if let Some(raw) = d.unlock_pin.take() {
        let opened = if airhand_proto::session::valid_unlock_pin(&raw) {
            Some(raw)
        } else {
            crate::config::secret::open_device_unlock_pin(&raw)
                .ok()
                .filter(|p| airhand_proto::session::valid_unlock_pin(p))
        };
        if opened.is_none() {
            warn!("dropping invalid or unreadable saved unlock PIN for device");
        }
        d.unlock_pin = opened;
    }
    Some(d)
}

// ───────────────────────────── 写 ─────────────────────────────

/// 准备写进文件的完整列表：本账户的设备（`code` / `unlock_pin` 加密后），Windows 上再加上文件里别的账户的设备（原样）
pub fn for_file(mine: Vec<Device>) -> Result<Vec<Device>> {
    let mine = normalize(mine);
    let mut out = Vec::with_capacity(mine.len());
    for d in &mine {
        out.push(seal(d.clone())?);
    }
    // 别的账户保存的（本账户解不开）原样保留；本账户的以控制台发来的为准（删掉的就不要了）
    #[cfg(windows)]
    if let Some(doc) =
        crate::config::read_text().and_then(|t| t.parse::<toml_edit::DocumentMut>().ok())
    {
        out.extend(
            entries(&doc)
                .into_iter()
                .filter(|e| open(e.clone()).is_none()),
        );
    }
    out.truncate(MAX_IN_FILE);
    Ok(out)
}

fn seal(mut d: Device) -> Result<Device> {
    d.code = crate::config::secret::seal_device_code(&d.code)?;
    d.unlock_pin = match d.unlock_pin.take() {
        Some(pin) => Some(crate::config::secret::seal_device_unlock_pin(&pin)?),
        None => None,
    };
    Ok(d)
}

/// 写进 config.toml 的一项。文字太长、`code` / `unlock_pin` 不像样的直接丢掉
/// （Windows 上这份列表来自命名管道，可能已是加密过的 base64 字符串，不在 SYSTEM 端要求纯数字）
pub fn to_table(d: &Device) -> Option<Table> {
    let code = d.code.trim();
    if code.is_empty() || code.len() > MAX_CODE || code.contains(['\n', '\r']) {
        return None;
    }
    let mut t = Table::new();
    t["code"] = toml_edit::value(code);
    t["name"] = toml_edit::value(clip(&d.name));
    if let Some(a) = d.alias.as_deref().map(clip).filter(|a| !a.is_empty()) {
        t["alias"] = toml_edit::value(a);
    }
    if !d.os.trim().is_empty() {
        t["os"] = toml_edit::value(clip(&d.os));
    }
    if let Some(dt) = from_millis(d.last_used) {
        t["last_used"] = toml_edit::value(dt);
    }
    if let Some(q) = &d.quality {
        let mut it = InlineTable::new();
        it.insert("fps", i64::from(q.fps).into());
        it.insert("bitrate_kbps", i64::from(q.bitrate_kbps).into());
        it.insert("max_short", i64::from(q.max_short).into());
        it.insert("adaptive", q.adaptive.into());
        it.insert("codec", q.codec.or_h264().name().unwrap_or("h264").into());
        t["quality"] = toml_edit::value(it);
    }
    if let Some(m) = d.mouse.as_deref().and_then(mouse_mode) {
        t["mouse"] = toml_edit::value(m);
    }
    if d.swap_ctrl_command {
        t["swap_ctrl_command"] = toml_edit::value(true);
    }
    if let Some(pin) = d
        .unlock_pin
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty() && p.len() <= MAX_CODE && !p.contains(['\n', '\r']))
    {
        t["unlock_pin"] = toml_edit::value(pin);
    }
    if let Some(r) = &d.resume {
        t["resume"] = toml_edit::value(STANDARD.encode(r));
    }
    if let Some(k) = d.host_key.as_deref().and_then(host_key) {
        t["host_key"] = toml_edit::value(k);
    }
    if let Some(p) = d.prefs.clone().and_then(DevicePrefs::normalize) {
        let mut it = InlineTable::new();
        if let Some(v) = p.privacy {
            it.insert("privacy", v.into());
        }
        if let Some(v) = p.virtual_display {
            it.insert("virtual_display", v.into());
        }
        if let Some(v) = p.virtual_width {
            it.insert("virtual_width", i64::from(v).into());
        }
        if let Some(v) = p.virtual_height {
            it.insert("virtual_height", i64::from(v).into());
        }
        if let Some(v) = p.audio {
            it.insert("audio", v.into());
        }
        if let Some(v) = p.av_sync {
            it.insert("av_sync", v.into());
        }
        if let Some(v) = p.mic {
            it.insert("mic", v.into());
        }
        if let Some(v) = p.clipboard_sync {
            it.insert("clipboard_sync", v.into());
        }
        if let Some(v) = p.gamepad {
            it.insert("gamepad", v.into());
        }
        if let Some(v) = &p.scale_mode {
            it.insert("scale_mode", v.as_str().into());
        }
        if let Some(v) = p.zoom {
            it.insert("zoom", v.into());
        }
        if let Some(v) = p.all_displays {
            it.insert("all_displays", v.into());
        }
        if let Some(v) = &p.display_name {
            it.insert("display_name", v.as_str().into());
        }
        if let Some(list) = &p.muted_notices {
            let mut arr = Array::new();
            for k in list {
                arr.push(k.as_str());
            }
            it.insert("muted_notices", Value::Array(arr));
        }
        if let Some(v) = p.updated_at {
            it.insert("updated_at", v.into());
        }
        if !it.is_empty() {
            t["prefs"] = toml_edit::value(it);
        }
    }
    Some(t)
}

// ───────────────────────────── 时间 ─────────────────────────────
// last_used 写成 TOML 的日期时间（UTC），人也看得懂。不为这点功能引入日期库：公历换算用的是
// Howard Hinnant 的 days_from_civil / civil_from_days

pub(crate) fn to_millis(d: &Datetime) -> Option<i64> {
    let date = d.date?;
    let (y, m, day) = (
        i64::from(date.year),
        i64::from(date.month),
        i64::from(date.day),
    );
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let (h, min, s) = d.time.map_or((0, 0, 0), |t| {
        (
            i64::from(t.hour),
            i64::from(t.minute),
            i64::from(t.second.unwrap_or(0)),
        )
    });
    let offset_min = match d.offset {
        Some(toml_edit::Offset::Custom { minutes }) => i64::from(minutes),
        _ => 0,
    };
    Some(((days * 24 + h) * 60 + min - offset_min) * 60_000 + s * 1000)
}

pub(crate) fn from_millis(ms: i64) -> Option<Datetime> {
    if ms <= 0 {
        return None;
    }
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    Some(Datetime {
        date: Some(toml_edit::Date {
            year: u16::try_from(year).ok()?,
            month: month as u8,
            day: day as u8,
        }),
        time: Some(toml_edit::Time {
            hour: (rem / 3600) as u8,
            minute: (rem / 60 % 60) as u8,
            second: Some((rem % 60) as u8),
            nanosecond: None,
        }),
        offset: Some(toml_edit::Offset::Z),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(code: &str, last_used: i64) -> Device {
        Device {
            code: code.into(),
            alias: None,
            name: format!("PC-{code}"),
            os: "Windows 11".into(),
            resume: Some([7; 16]),
            last_used,
            quality: Some(QualitySettings {
                fps: 60,
                bitrate_kbps: 8000,
                max_short: 1080,
                adaptive: true,
                codec: Codec::H265,
                draw_cursor: false,
            }),
            mouse: Some("game".into()),
            swap_ctrl_command: true,
            host_key: Some("ab".repeat(32)),
            prefs: None,
            unlock_pin: None,
        }
    }

    #[test]
    fn datetime_roundtrip() {
        for ms in [1_000, 951_782_400_000, 1_762_597_230_000, 4_102_444_799_000] {
            let dt = from_millis(ms).unwrap();
            assert_eq!(to_millis(&dt), Some(ms), "{dt}");
        }
        assert_eq!(
            from_millis(1_762_597_230_000).unwrap().to_string(),
            "2025-11-08T10:20:30Z"
        );
        // 别的时区写的也认
        let dt: Datetime = "2025-11-08T18:20:30+08:00".parse().unwrap();
        assert_eq!(to_millis(&dt), Some(1_762_597_230_000));
        assert_eq!(from_millis(0), None);
    }

    #[test]
    fn table_roundtrip() {
        let mut d = device("482913", 1_762_597_230_000);
        d.alias = Some("设计部".into());
        d.prefs = Some(DevicePrefs {
            privacy: Some(true),
            virtual_display: None,
            virtual_width: None,
            virtual_height: None,
            audio: Some(false),
            av_sync: Some(true),
            mic: Some(true),
            clipboard_sync: Some(false),
            gamepad: Some(false),
            scale_mode: Some("native".into()),
            zoom: Some(1.5),
            all_displays: Some(true),
            display_name: Some("DISPLAY2".into()),
            muted_notices: Some(vec!["audioFailed".into()]),
            updated_at: Some(1_762_597_230_500),
        });
        let t = to_table(&d).unwrap();
        assert_eq!(from_table(&t), Some(d.clone()));
        // 没有可选项的也行
        let bare = Device {
            alias: None,
            os: String::new(),
            resume: None,
            quality: None,
            mouse: None,
            swap_ctrl_command: false,
            last_used: 0,
            host_key: None,
            prefs: None,
            ..d.clone()
        };
        let bare_table = to_table(&bare).unwrap();
        assert!(!bare_table.contains_key("swap_ctrl_command"));
        assert!(!bare_table.contains_key("prefs"));
        assert_eq!(from_table(&bare_table), Some(bare));
        assert!(t.to_string().contains("mouse = \"game\""));
        assert!(t.to_string().contains("privacy = true"));
        // 自动（默认）和不认识的鼠标模式不写进文件，读回来是自动
        for m in ["auto", "warp"] {
            let other = Device {
                mouse: Some(m.into()),
                ..d.clone()
            };
            let t = to_table(&other).unwrap();
            assert!(!t.to_string().contains("mouse"), "{m}");
            assert_eq!(from_table(&t).unwrap().mouse, None);
            assert_eq!(normalize(vec![other])[0].mouse, None);
        }
    }

    #[test]
    fn prefs_sanitization_and_partial_toml() {
        let doc: toml_edit::DocumentMut = r#"
[[device]]
code = "123456"
prefs = { privacy = true, scale_mode = "invalid", zoom = 9.0, display_name = "  ", muted_notices = ["audioFailed", "bogus", "audioFailed", "awdl"], updated_at = 0 }

[[device]]
code = "654321"
[device.prefs]
audio = false
zoom = 2
display_name = "Main"
muted_notices = []
updated_at = 1762597230000
"#
        .parse()
        .unwrap();
        let list = normalize(entries(&doc));
        assert_eq!(list.len(), 2);
        let d1 = list.iter().find(|d| d.code == "123456").unwrap();
        let p1 = d1.prefs.as_ref().unwrap();
        assert_eq!(p1.privacy, Some(true));
        assert_eq!(p1.scale_mode, None);
        assert_eq!(p1.zoom, None);
        assert_eq!(p1.display_name, None);
        assert_eq!(
            p1.muted_notices.as_deref(),
            Some(&["audioFailed".to_string(), "awdl".to_string()][..])
        );
        assert_eq!(p1.updated_at, None);

        let d2 = list.iter().find(|d| d.code == "654321").unwrap();
        let p2 = d2.prefs.as_ref().unwrap();
        assert_eq!(p2.audio, Some(false));
        assert_eq!(p2.zoom, Some(2.0));
        assert_eq!(p2.display_name.as_deref(), Some("Main"));
        assert_eq!(p2.muted_notices.as_deref(), Some(&[][..]));
        assert_eq!(p2.updated_at, Some(1_762_597_230_000));

        let round = from_table(&to_table(d1).unwrap()).unwrap();
        assert_eq!(
            round
                .prefs
                .as_ref()
                .and_then(|p| p.muted_notices.as_deref()),
            Some(&["audioFailed".to_string(), "awdl".to_string()][..])
        );

        // 全部无效时 normalize 返回 None，写回 TOML 不出现空 prefs
        let empty = Device {
            prefs: Some(DevicePrefs {
                scale_mode: Some("bad".into()),
                zoom: Some(f64::NAN),
                display_name: Some("   ".into()),
                updated_at: Some(-5),
                ..Default::default()
            }),
            ..device("777777", 10)
        };
        let norm = normalize(vec![empty]);
        assert_eq!(norm[0].prefs, None);
        assert!(!to_table(&norm[0]).unwrap().contains_key("prefs"));
    }

    #[test]
    fn hand_written_entries() {
        let doc: toml_edit::DocumentMut = r#"
[[device]]
code = "123456"

[[device]]
code = "654321"
name = "Mac"
last_used = 2026-01-02T03:04:05Z
quality = { fps = 999, bitrate_kbps = 1, max_short = 0, adaptive = true, codec = "H264" }

[[device]]
code = "777777"
quality = { fps = 30, bitrate_kbps = 4000, max_short = 720, adaptive = false, codec = "H265" }

[[device]]
name = "no code"
"#
        .parse()
        .unwrap();
        let list = entries(&doc);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].code, "123456");
        assert_eq!(list[1].name, "Mac");
        assert!(list[1].last_used > 0);
        // 帧率超出范围：画质整个不要，用控制台的默认
        assert_eq!(list[1].quality, None);
        assert_eq!(list[2].quality.map(|q| q.codec), Some(Codec::H265));
        assert!(list.into_iter().all(|d| open(d).is_some()));
    }

    #[test]
    fn normalize_dedups_sorts_and_caps() {
        let mut list: Vec<Device> = (0..60)
            .map(|i| device(&format!("{}", 100_000 + i), i))
            .collect();
        list.push(device("100059", 1_000));
        list.push(device("012345", 5));
        list.push(device("12345", 5));
        let out = normalize(list);
        assert_eq!(out.len(), MAX);
        assert_eq!(out[0].code, "100059");
        assert_eq!(out[0].last_used, 1_000);
        assert!(out.iter().all(|d| valid_code(&d.code)));
    }

    /// 加密过的 code 写进文件、再读回来能解开（Windows：DPAPI；其它平台：原样）。时间只保存到秒
    #[test]
    fn sealed_code_roundtrip() {
        let d = device("482913", 1_762_597_230_000);
        let sealed = seal(d.clone()).unwrap();
        #[cfg(windows)]
        assert_ne!(sealed.code, "482913");
        let back = from_table(&to_table(&sealed).unwrap()).unwrap();
        assert_eq!(open(back), Some(d));
        // 坏了的解不开：不显示（Windows 上原样保留）
        let broken = Device {
            code: "AAAA".into(),
            ..device("482913", 1)
        };
        assert_eq!(open(broken), None);
    }

    #[test]
    fn device_prefs_virtual_display_roundtrip_and_normalize() {
        let mut d = device("482913", 1_762_597_230_000);
        d.prefs = Some(DevicePrefs {
            virtual_display: Some(true),
            virtual_width: Some(1921),
            virtual_height: Some(1081),
            ..DevicePrefs::default()
        });
        let tbl = to_table(&d).unwrap();
        let back = from_table(&tbl).unwrap();
        assert_eq!(back.prefs.as_ref().and_then(|p| p.virtual_display), Some(true));
        assert_eq!(back.prefs.as_ref().and_then(|p| p.virtual_width), Some(1920));
        assert_eq!(back.prefs.as_ref().and_then(|p| p.virtual_height), Some(1080));

        // 有一边为 0 或缺失时两组自定义分辨率字段都清空（视为自动）
        let partial = DevicePrefs {
            virtual_display: Some(true),
            virtual_width: Some(1920),
            virtual_height: Some(0),
            ..DevicePrefs::default()
        }
        .normalize()
        .unwrap();
        assert_eq!(partial.virtual_width, None);
        assert_eq!(partial.virtual_height, None);
        assert_eq!(partial.virtual_display, Some(true));
    }

    #[test]
    fn unlock_pin_normalize_validates_digits_and_length() {
        for (raw, expected) in [
            ("1234", Some("1234")),
            (" 1234 ", Some("1234")),
            ("000011112222", Some("000011112222")),
            (&"9".repeat(64), Some(&*"9".repeat(64))),
        ] {
            let mut d = device("482913", 10);
            d.unlock_pin = Some(raw.into());
            let out = normalize(vec![d]);
            assert_eq!(out[0].unlock_pin.as_deref(), expected, "{raw}");
        }
        for invalid in ["", "123", "1234a", "12 34", &"1".repeat(65)] {
            let mut d = device("482913", 10);
            d.unlock_pin = Some(invalid.into());
            let out = normalize(vec![d]);
            assert_eq!(out[0].unlock_pin, None, "{invalid}");
        }
    }

    #[test]
    fn unlock_pin_sealed_table_roundtrip() {
        let mut d = device("482913", 1_762_597_230_000);
        d.unlock_pin = Some("258099".into());
        let sealed = seal(d.clone()).unwrap();
        #[cfg(windows)]
        assert_ne!(sealed.unlock_pin.as_deref(), Some("258099"));
        let tbl = to_table(&sealed).unwrap();
        let back = from_table(&tbl).unwrap();
        assert_eq!(open(back), Some(d));

        // SYSTEM agent saves pre-sealed strings directly, which exceed 64 digits
        let mut pre_sealed = device("482913", 1_762_597_230_000);
        pre_sealed.unlock_pin = Some("A".repeat(400));
        let pre_tbl = to_table(&pre_sealed).unwrap();
        assert_eq!(from_table(&pre_tbl).unwrap().unlock_pin, pre_sealed.unlock_pin);
    }

    #[test]
    fn unlock_pin_corrupted_seal_drops_pin_keeps_device() {
        let mut d = device("482913", 1_762_597_230_000);
        d.unlock_pin = Some("not-a-valid-pin!".into());
        let opened = open(d).expect("corrupted unlock_pin should not drop the saved device");
        assert_eq!(opened.code, "482913");
        assert_eq!(opened.unlock_pin, None);
    }

    #[test]
    fn unlock_pin_backwards_compat_missing_field() {
        let mut tbl = to_table(&device("482913", 1_762_597_230_000)).unwrap();
        tbl.remove("unlock_pin");
        let back = from_table(&tbl).unwrap();
        assert_eq!(back.unlock_pin, None);
    }

    #[test]
    fn unlock_pin_debug_redacts_secret() {
        let mut d = device("482913", 1_762_597_230_000);
        d.unlock_pin = Some("739104".into());
        let dbg = format!("{d:?}");
        assert!(!dbg.contains("739104"));
        assert!(dbg.contains("[REDACTED]"));
    }
}
