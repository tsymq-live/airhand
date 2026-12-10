use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::Serialize;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

pub const TOTAL_LOG_BUDGET_BYTES: u64 = 5 * 1024 * 1024;
pub const DEFAULT_PREVIEW_BYTES: u64 = 512 * 1024;

#[cfg_attr(not(windows), allow(dead_code))]
const WINDOWS_HOST_BUDGET_BYTES: u64 = 3 * 1024 * 1024;
#[cfg_attr(not(windows), allow(dead_code))]
const WINDOWS_SERVICE_BUDGET_BYTES: u64 = 512 * 1024;
#[cfg_attr(not(windows), allow(dead_code))]
const WINDOWS_APP_BUDGET_BYTES: u64 = 1536 * 1024;

const DEFAULT_FILTER: &str = "info,quinn=warn,quinn_proto=warn";
const LOG_DIR_NAME: &str = "logs";

static ACTIVE_WRITER: OnceLock<Arc<RingFileWriter>> = OnceLock::new();
static LAST_EXPORT: Mutex<Option<PathBuf>> = Mutex::new(None);
static PANIC_HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum LogRole {
    App,
    HostAgent,
    Service,
}

#[derive(Debug, Clone)]
struct SourceSpec {
    id: &'static str,
    dir: PathBuf,
    stem: &'static str,
    max_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogSourceSummary {
    pub id: String,
    pub path: String,
    pub bytes: u64,
    pub max_bytes: u64,
    pub exists: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogsSnapshot {
    pub source: String,
    pub sources: Vec<LogSourceSummary>,
    pub total_bytes: u64,
    pub max_bytes: u64,
    pub content: String,
    pub truncated: bool,
    pub returned_bytes: u64,
    pub log_dir: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogsExportResult {
    pub path: String,
    pub file_name: String,
    pub bytes: u64,
}

struct RingState {
    active_path: PathBuf,
    backup_path: PathBuf,
    half_bytes: u64,
    file: Option<File>,
    written: u64,
}

impl RingState {
    fn open(dir: &Path, stem: &str, max_bytes: u64) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let active_path = dir.join(format!("{stem}.log"));
        let backup_path = dir.join(format!("{stem}.log.1"));
        let half_bytes = (max_bytes / 2).max(1);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&active_path)?;
        let written = file.metadata().map(|m| m.len()).unwrap_or(0);
        let mut st = Self {
            active_path,
            backup_path,
            half_bytes,
            file: Some(file),
            written,
        };
        if st.written >= st.half_bytes {
            st.rotate();
        }
        Ok(st)
    }

    fn ensure_open(&mut self) -> bool {
        if self.file.is_some() {
            return true;
        }
        if let Some(parent) = self.active_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.active_path)
        {
            Ok(f) => {
                self.written = f.metadata().map(|m| m.len()).unwrap_or(0);
                self.file = Some(f);
                true
            }
            Err(_) => false,
        }
    }

    fn rotate(&mut self) {
        if let Some(mut f) = self.file.take() {
            let _ = f.flush();
        }
        match std::fs::remove_file(&self.backup_path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {}
        }
        let _ = std::fs::rename(&self.active_path, &self.backup_path);
        let reopened = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&self.active_path);
        match reopened {
            Ok(_) => {
                self.file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.active_path)
                    .ok();
                self.written = 0;
            }
            Err(_) => {
                self.file = None;
                self.written = 0;
            }
        }
    }

    fn write_bytes(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let cap = self.half_bytes as usize;
        let payload = if data.len() > cap {
            let start = ceil_char_boundary(data, data.len() - cap);
            &data[start..]
        } else {
            data
        };
        // Sync written against external truncation if file shrank.
        if let Some(f) = &self.file
            && let Ok(meta) = f.metadata()
            && meta.len() < self.written
        {
            self.written = meta.len();
        }
        if self.written > 0 && self.written.saturating_add(payload.len() as u64) > self.half_bytes {
            self.rotate();
        }
        if !self.ensure_open() {
            return;
        }
        if let Some(f) = &mut self.file
            && f.write_all(payload).is_ok()
        {
            self.written = self.written.saturating_add(payload.len() as u64);
        }
    }

    fn flush(&mut self) {
        if let Some(f) = &mut self.file {
            let _ = f.flush();
        }
    }

    fn clear(&mut self) -> std::io::Result<()> {
        if let Some(mut f) = self.file.take() {
            let _ = f.flush();
        }
        if let Err(e) = std::fs::remove_file(&self.backup_path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(e);
        }
        let truncated = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&self.active_path)?;
        drop(truncated);
        self.file = Some(
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.active_path)?,
        );
        self.written = 0;
        Ok(())
    }
}

pub struct RingFileWriter {
    state: Mutex<RingState>,
}

impl RingFileWriter {
    pub fn open(dir: &Path, stem: &str, max_bytes: u64) -> std::io::Result<Self> {
        Ok(Self {
            state: Mutex::new(RingState::open(dir, stem, max_bytes)?),
        })
    }

    pub fn write_bytes(&self, data: &[u8]) {
        if let Ok(mut guard) = self.state.lock() {
            guard.write_bytes(data);
        }
    }

    pub fn flush(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.flush();
        }
    }

    pub fn clear(&self) -> std::io::Result<()> {
        match self.state.lock() {
            Ok(mut guard) => guard.clear(),
            Err(poisoned) => poisoned.into_inner().clear(),
        }
    }
}

#[derive(Clone)]
struct RingMakeWriter(Arc<RingFileWriter>);

struct EventLineBuffer {
    target: Arc<RingFileWriter>,
    buf: Vec<u8>,
}

impl Write for EventLineBuffer {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if !self.buf.is_empty() {
            self.target.write_bytes(&self.buf);
            self.buf.clear();
        }
        self.target.flush();
        Ok(())
    }
}

impl Drop for EventLineBuffer {
    fn drop(&mut self) {
        if !self.buf.is_empty() {
            self.target.write_bytes(&self.buf);
        }
    }
}

impl<'a> MakeWriter<'a> for RingMakeWriter {
    type Writer = EventLineBuffer;

    fn make_writer(&'a self) -> Self::Writer {
        EventLineBuffer {
            target: Arc::clone(&self.0),
            buf: Vec::with_capacity(256),
        }
    }
}

#[cfg(windows)]
struct DebugOut(Vec<u8>);

#[cfg(windows)]
impl Write for DebugOut {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for DebugOut {
    fn drop(&mut self) {
        if self.0.is_empty() {
            return;
        }
        let text = format!("Airhand Plus: {}", String::from_utf8_lossy(&self.0));
        unsafe {
            windows::Win32::System::Diagnostics::Debug::OutputDebugStringW(
                &windows::core::HSTRING::from(text),
            )
        };
    }
}

fn app_log_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA")
            && !local.is_empty()
        {
            return PathBuf::from(local).join("Airhand Plus").join(LOG_DIR_NAME);
        }
        std::env::temp_dir().join("airhand-plus-logs")
    }
    #[cfg(not(windows))]
    {
        if let Some(cfg) = crate::config::path()
            && let Some(parent) = cfg.parent()
        {
            return parent.join(LOG_DIR_NAME);
        }
        if let Some(cfg) = dirs::config_dir() {
            #[cfg(target_os = "macos")]
            let dir = cfg.join(crate::config::BUNDLE_ID);
            #[cfg(not(target_os = "macos"))]
            let dir = cfg.join("airhand-plus");
            return dir.join(LOG_DIR_NAME);
        }
        std::env::temp_dir().join("airhand-plus-logs")
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn service_log_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join(LOG_DIR_NAME))
}

fn active_spec(role: LogRole, service_mode: bool) -> SourceSpec {
    #[cfg(windows)]
    if service_mode {
        return match role {
            LogRole::HostAgent => SourceSpec {
                id: "host",
                dir: service_log_dir().unwrap_or_else(app_log_dir),
                stem: "host",
                max_bytes: WINDOWS_HOST_BUDGET_BYTES,
            },
            LogRole::Service => SourceSpec {
                id: "service",
                dir: service_log_dir().unwrap_or_else(app_log_dir),
                stem: "service",
                max_bytes: WINDOWS_SERVICE_BUDGET_BYTES,
            },
            LogRole::App => SourceSpec {
                id: "app",
                dir: app_log_dir(),
                stem: "app",
                max_bytes: WINDOWS_APP_BUDGET_BYTES,
            },
        };
    }

    let _ = (role, service_mode);
    #[cfg(windows)]
    let stem = "app";
    #[cfg(not(windows))]
    let stem = "airhand";

    SourceSpec {
        id: "app",
        dir: app_log_dir(),
        stem,
        max_bytes: TOTAL_LOG_BUDGET_BYTES,
    }
}

fn configured_sources(service_mode: bool) -> Vec<SourceSpec> {
    #[cfg(windows)]
    if service_mode {
        let mut list = Vec::with_capacity(3);
        let svc_dir = service_log_dir();
        if let Some(dir) = &svc_dir {
            list.push(SourceSpec {
                id: "host",
                dir: dir.clone(),
                stem: "host",
                max_bytes: WINDOWS_HOST_BUDGET_BYTES,
            });
        }
        list.push(SourceSpec {
            id: "app",
            dir: app_log_dir(),
            stem: "app",
            max_bytes: WINDOWS_APP_BUDGET_BYTES,
        });
        if let Some(dir) = svc_dir {
            list.push(SourceSpec {
                id: "service",
                dir,
                stem: "service",
                max_bytes: WINDOWS_SERVICE_BUDGET_BYTES,
            });
        }
        return list;
    }

    let _ = service_mode;
    vec![active_spec(LogRole::App, false)]
}

#[cfg_attr(not(windows), allow(unused_variables))]
pub fn init(role: LogRole, service_mode: bool, to_debug_out: bool) {
    let spec = active_spec(role, service_mode);
    let writer = RingFileWriter::open(&spec.dir, spec.stem, spec.max_bytes)
        .ok()
        .map(Arc::new);

    if let Some(ref w) = writer {
        let _ = ACTIVE_WRITER.set(Arc::clone(w));
        install_panic_hook();
    }

    let filter = EnvFilter::try_from_env("AIRHAND_LOG")
        .unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));

    let file_layer = writer.as_ref().map(|w| {
        tracing_subscriber::fmt::layer()
            .with_writer(RingMakeWriter(Arc::clone(w)))
            .with_ansi(false)
            .with_target(true)
            .with_file(true)
            .with_line_number(true)
            .with_thread_names(true)
    });

    #[cfg(windows)]
    if to_debug_out {
        let debug_layer = tracing_subscriber::fmt::layer()
            .with_writer(|| DebugOut(Vec::new()))
            .with_ansi(false)
            .without_time();
        let _ = tracing_subscriber::registry()
            .with(filter)
            .with(file_layer)
            .with(debug_layer)
            .try_init();
        return;
    }

    let stderr_layer = tracing_subscriber::fmt::layer().with_writer(std::io::stderr);
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(stderr_layer)
        .try_init();
}

fn install_panic_hook() {
    if PANIC_HOOK_INSTALLED.swap(true, Ordering::AcqRel) {
        return;
    }
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(w) = ACTIVE_WRITER.get() {
            let line = format_panic_line(info);
            w.write_bytes(line.as_bytes());
            w.flush();
        }
        prev(info);
    }));
}

fn format_panic_line(info: &std::panic::PanicHookInfo<'_>) -> String {
    let ts = format_utc_iso(SystemTime::now());
    let thread = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_string();
    let location = info
        .location()
        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
        .unwrap_or_else(|| "<unknown>".into());
    let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string payload>".into()
    };
    let clean_msg = msg.replace(['\r', '\n'], " ");
    format!("{ts} PANIC [{thread}] {location}: {clean_msg}\n")
}

fn source_paths(spec: &SourceSpec) -> (PathBuf, PathBuf) {
    (
        spec.dir.join(format!("{}.log", spec.stem)),
        spec.dir.join(format!("{}.log.1", spec.stem)),
    )
}

fn source_summary(spec: &SourceSpec) -> LogSourceSummary {
    let (active, backup) = source_paths(spec);
    let a_meta = std::fs::metadata(&active).ok();
    let b_meta = std::fs::metadata(&backup).ok();
    let bytes = a_meta.as_ref().map(|m| m.len()).unwrap_or(0)
        + b_meta.as_ref().map(|m| m.len()).unwrap_or(0);
    LogSourceSummary {
        id: spec.id.into(),
        path: active.to_string_lossy().into_owned(),
        bytes,
        max_bytes: spec.max_bytes,
        exists: a_meta.is_some() || b_meta.is_some(),
    }
}

fn read_tail_file(path: &Path, limit: Option<u64>) -> (String, bool) {
    let Ok(mut f) = File::open(path) else {
        return (String::new(), false);
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if len == 0 {
        return (String::new(), false);
    }
    let (start_off, truncated) = match limit {
        Some(lim) if len > lim => (len - lim, true),
        _ => (0, false),
    };
    if start_off > 0 && f.seek(SeekFrom::Start(start_off)).is_err() {
        return (String::new(), false);
    }
    let to_read = (len - start_off) as usize;
    let mut buf = Vec::with_capacity(to_read);
    if f.read_to_end(&mut buf).is_err() {
        return (String::new(), false);
    }
    let s = String::from_utf8_lossy(&buf);
    if !truncated {
        return (s.into_owned(), false);
    }
    // Trim partial first line so displayed entries begin cleanly after a newline boundary.
    if let Some(pos) = s.find('\n')
        && pos + 1 < s.len()
    {
        return (s[pos + 1..].to_string(), true);
    }
    (s.into_owned(), true)
}

fn read_source_ring(spec: &SourceSpec, limit: Option<u64>) -> (String, bool) {
    let (active_path, backup_path) = source_paths(spec);
    let active_len = std::fs::metadata(&active_path)
        .map(|m| m.len())
        .unwrap_or(0);
    let backup_len = std::fs::metadata(&backup_path)
        .map(|m| m.len())
        .unwrap_or(0);

    if active_len == 0 && backup_len == 0 {
        return (String::new(), false);
    }

    match limit {
        None => {
            let (mut out, t1) = read_tail_file(&backup_path, None);
            let (active_text, t2) = read_tail_file(&active_path, None);
            if !out.is_empty() && !out.ends_with('\n') && !active_text.is_empty() {
                out.push('\n');
            }
            out.push_str(&active_text);
            (out, t1 || t2)
        }
        Some(lim) if lim == 0 => (String::new(), true),
        Some(lim) if active_len >= lim => {
            let (text, t) = read_tail_file(&active_path, Some(lim));
            (text, t || backup_len > 0)
        }
        Some(lim) => {
            let rem = lim - active_len;
            let (mut out, t_backup) = read_tail_file(&backup_path, Some(rem));
            let (active_text, t_active) = read_tail_file(&active_path, None);
            if !out.is_empty() && !out.ends_with('\n') && !active_text.is_empty() {
                out.push('\n');
            }
            out.push_str(&active_text);
            (out, t_backup || t_active)
        }
    }
}

fn normalize_source_arg(source: Option<&str>) -> &str {
    match source.map(str::trim) {
        Some(s) if !s.is_empty() => s,
        _ => "all",
    }
}

fn allocate_budgets(sizes: &[u64], total_limit: u64) -> Vec<u64> {
    let mut budgets = vec![0u64; sizes.len()];
    let mut order: Vec<usize> = (0..sizes.len()).filter(|&i| sizes[i] > 0).collect();
    order.sort_by_key(|&i| sizes[i]);

    let mut remaining_budget = total_limit;
    let mut remaining_count = order.len() as u64;

    for idx in order {
        let fair = (remaining_budget / remaining_count).max(1);
        let take = sizes[idx].min(fair);
        budgets[idx] = take;
        remaining_budget = remaining_budget.saturating_sub(take);
        remaining_count -= 1;
    }
    budgets
}

fn render_sources(
    specs: &[SourceSpec],
    summaries: &[LogSourceSummary],
    limit: Option<u64>,
) -> (String, bool) {
    if specs.len() == 1 {
        return read_source_ring(&specs[0], limit);
    }

    let sizes: Vec<u64> = summaries.iter().map(|s| s.bytes).collect();
    let per_source_limits = limit.map(|l| allocate_budgets(&sizes, l));

    let mut out = String::new();
    let mut any_truncated = false;

    for (i, spec) in specs.iter().enumerate() {
        let lim = per_source_limits.as_ref().map(|v| v[i]);
        let (text, trunc) = read_source_ring(spec, lim);
        any_truncated |= trunc;
        if text.is_empty() {
            continue;
        }
        if !out.is_empty() {
            if !out.ends_with('\n') {
                out.push('\n');
            }
            out.push('\n');
        }
        out.push_str(&format!(
            "===== [{}] {} ({} bytes) =====\n",
            spec.id, summaries[i].path, summaries[i].bytes
        ));
        out.push_str(&text);
    }

    (out, any_truncated)
}

pub fn read_snapshot(
    service_mode: bool,
    source: Option<&str>,
    max_bytes: Option<u64>,
) -> Result<LogsSnapshot> {
    if let Some(w) = ACTIVE_WRITER.get() {
        w.flush();
    }
    let all_specs = configured_sources(service_mode);
    let summaries: Vec<LogSourceSummary> = all_specs.iter().map(source_summary).collect();
    let total_bytes: u64 = summaries.iter().map(|s| s.bytes).sum();
    let total_max: u64 = summaries.iter().map(|s| s.max_bytes).sum();

    let requested = normalize_source_arg(source);
    let (selected_specs, selected_summaries): (Vec<SourceSpec>, Vec<LogSourceSummary>) =
        if requested == "all" {
            (all_specs.clone(), summaries.clone())
        } else {
            let mut found = None;
            for (sp, sm) in all_specs.iter().zip(summaries.iter()) {
                if sp.id == requested {
                    found = Some((sp.clone(), sm.clone()));
                    break;
                }
            }
            let Some((sp, sm)) = found else {
                anyhow::bail!("unknown log source: {requested}");
            };
            (vec![sp], vec![sm])
        };

    let limit = Some(
        max_bytes
            .unwrap_or(DEFAULT_PREVIEW_BYTES)
            .clamp(1024, TOTAL_LOG_BUDGET_BYTES),
    );
    let (content, truncated) = render_sources(&selected_specs, &selected_summaries, limit);
    let returned_bytes = content.len() as u64;
    let log_dir = primary_log_dir(&all_specs);

    Ok(LogsSnapshot {
        source: requested.to_string(),
        sources: summaries,
        total_bytes,
        max_bytes: total_max,
        content,
        truncated,
        returned_bytes,
        log_dir: log_dir.to_string_lossy().into_owned(),
    })
}

fn primary_log_dir(specs: &[SourceSpec]) -> PathBuf {
    for sp in specs {
        if sp.dir.exists() {
            return sp.dir.clone();
        }
    }
    app_log_dir()
}

fn export_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE")
            && !profile.is_empty()
        {
            let home = PathBuf::from(profile);
            let downloads = home.join("Downloads");
            if downloads.is_dir() {
                return downloads;
            }
            let desktop = home.join("Desktop");
            if desktop.is_dir() {
                return desktop;
            }
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA")
            && !local.is_empty()
        {
            return PathBuf::from(local).join("Airhand Plus").join("exports");
        }
        std::env::temp_dir()
    }
    #[cfg(not(windows))]
    {
        dirs::download_dir()
            .or_else(dirs::desktop_dir)
            .or_else(dirs::home_dir)
            .unwrap_or_else(std::env::temp_dir)
    }
}

pub fn export_logs(service_mode: bool, source: Option<&str>) -> Result<LogsExportResult> {
    if let Some(w) = ACTIVE_WRITER.get() {
        w.flush();
    }
    let all_specs = configured_sources(service_mode);
    let summaries: Vec<LogSourceSummary> = all_specs.iter().map(source_summary).collect();
    let requested = normalize_source_arg(source);

    let (selected_specs, selected_summaries): (Vec<SourceSpec>, Vec<LogSourceSummary>) =
        if requested == "all" {
            (all_specs.clone(), summaries.clone())
        } else {
            let mut found = None;
            for (sp, sm) in all_specs.iter().zip(summaries.iter()) {
                if sp.id == requested {
                    found = Some((sp.clone(), sm.clone()));
                    break;
                }
            }
            let Some((sp, sm)) = found else {
                anyhow::bail!("unknown log source: {requested}");
            };
            (vec![sp], vec![sm])
        };

    let now = SystemTime::now();
    let ts_iso = format_utc_iso(now);
    let ts_compact = format_utc_compact(now);
    let file_name = format!("airhand-plus-logs-{ts_compact}.log");

    let dir = export_dir();
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("failed to create export directory {}", dir.display()))?;
    let dest = dir.join(&file_name);

    let mut header = String::new();
    header.push_str("# Airhand Plus Diagnostic Logs\n");
    header.push_str(&format!("# Exported: {ts_iso}\n"));
    header.push_str(&format!("# Version: {}\n", crate::config::VERSION));
    header.push_str(&format!(
        "# OS: {}/{}\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    header.push_str(&format!("# Service Mode: {service_mode}\n"));
    header.push_str(&format!("# Source Filter: {requested}\n"));
    for sm in &summaries {
        header.push_str(&format!(
            "# Source [{}]: {} ({} / {} bytes)\n",
            sm.id, sm.path, sm.bytes, sm.max_bytes
        ));
    }
    header.push('\n');

    let (body, _) = render_sources(&selected_specs, &selected_summaries, None);
    let mut full = header;
    full.push_str(&body);
    if !full.ends_with('\n') {
        full.push('\n');
    }

    let bytes = full.len() as u64;
    std::fs::write(&dest, full.as_bytes())
        .with_context(|| format!("failed to write exported logs to {}", dest.display()))?;

    if let Ok(mut guard) = LAST_EXPORT.lock() {
        *guard = Some(dest.clone());
    }

    Ok(LogsExportResult {
        path: dest.to_string_lossy().into_owned(),
        file_name,
        bytes,
    })
}

pub fn clear_local_logs(service_mode: bool) -> Result<()> {
    if let Some(w) = ACTIVE_WRITER.get() {
        w.clear()?;
    } else {
        let spec = active_spec(LogRole::App, service_mode);
        clear_spec_best_effort(&spec);
    }
    Ok(())
}

#[cfg(windows)]
pub fn clear_service_logs_in_agent() {
    if let Some(w) = ACTIVE_WRITER.get() {
        let _ = w.clear();
    }
    if let Some(dir) = service_log_dir() {
        let svc = SourceSpec {
            id: "service",
            dir,
            stem: "service",
            max_bytes: WINDOWS_SERVICE_BUDGET_BYTES,
        };
        clear_spec_in_place(&svc);
    }
}

fn clear_spec_best_effort(spec: &SourceSpec) {
    let (active, backup) = source_paths(spec);
    let _ = std::fs::remove_file(&backup);
    if let Ok(f) = OpenOptions::new().write(true).truncate(true).open(&active) {
        let _ = f.set_len(0);
    }
}

#[cfg(windows)]
fn clear_spec_in_place(spec: &SourceSpec) {
    let (active, backup) = source_paths(spec);
    let _ = std::fs::remove_file(&backup);
    if let Ok(f) = OpenOptions::new().write(true).open(&active) {
        let _ = f.set_len(0);
    }
}

pub fn reveal(service_mode: bool, target: &str) -> Result<()> {
    match target {
        "logDir" => {
            let specs = configured_sources(service_mode);
            let dir = primary_log_dir(&specs);
            if !dir.is_dir() {
                std::fs::create_dir_all(&dir)
                    .with_context(|| format!("failed to create log directory {}", dir.display()))?;
            }
            open_in_file_manager(&dir, false)
        }
        "lastExport" => {
            let path = LAST_EXPORT
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .filter(|p| p.exists())
                .unwrap_or_else(export_dir);
            let is_file = path.is_file();
            open_in_file_manager(&path, is_file)
        }
        other => anyhow::bail!("unknown reveal target: {other}"),
    }
}

fn open_in_file_manager(path: &Path, is_file: bool) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new("explorer.exe");
        if is_file {
            cmd.raw_arg(format!("/select,\"{}\"", path.display()));
        } else {
            cmd.arg(path);
        }
        cmd.spawn().context("failed to launch explorer.exe")?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("/usr/bin/open");
        if is_file {
            cmd.arg("-R");
        }
        cmd.arg(path);
        cmd.spawn().context("failed to launch Finder")?;
        Ok(())
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let target = if is_file {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        std::process::Command::new("xdg-open")
            .arg(target)
            .spawn()
            .context("failed to launch file manager")?;
        Ok(())
    }
}

fn ceil_char_boundary(bytes: &[u8], idx: usize) -> usize {
    let mut i = idx.min(bytes.len());
    while i < bytes.len() && (bytes[i] & 0b1100_0000) == 0b1000_0000 {
        i += 1;
    }
    i
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UtcParts {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    millis: u32,
}

fn utc_parts(t: SystemTime) -> UtcParts {
    let dur = t.duration_since(UNIX_EPOCH).unwrap_or_default();
    let total_secs = dur.as_secs() as i64;
    let millis = dur.subsec_millis();
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    UtcParts {
        year,
        month,
        day,
        hour: secs_of_day / 3600,
        minute: (secs_of_day % 3600) / 60,
        second: secs_of_day % 60,
        millis,
    }
}

/// Howard Hinnant's civil-from-days algorithm (Gregorian calendar).
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

fn format_utc_iso(t: SystemTime) -> String {
    let p = utc_parts(t);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        p.year, p.month, p.day, p.hour, p.minute, p.second, p.millis
    )
}

fn format_utc_compact(t: SystemTime) -> String {
    let p = utc_parts(t);
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}Z",
        p.year, p.month, p.day, p.hour, p.minute, p.second
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "airhand-logs-test-{label}-{:016x}",
                rand::random::<u64>()
            ));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn ring_rotation_strictly_caps_size_and_preserves_order() {
        let tmp = TempDir::new("ring");
        let max_bytes = 200u64; // 100 bytes per file
        let writer = RingFileWriter::open(&tmp.0, "test", max_bytes).unwrap();

        for i in 0..30 {
            let line = format!("line-{i:02}-abcdefghij\n"); // 20 bytes
            writer.write_bytes(line.as_bytes());
        }
        writer.flush();

        let active = tmp.0.join("test.log");
        let backup = tmp.0.join("test.log.1");
        let active_len = std::fs::metadata(&active).unwrap().len();
        let backup_len = std::fs::metadata(&backup).unwrap().len();
        assert!(active_len <= 100, "active_len={active_len}");
        assert!(backup_len <= 100, "backup_len={backup_len}");
        assert!(
            active_len + backup_len <= max_bytes,
            "total={} > max={max_bytes}",
            active_len + backup_len
        );

        let spec = SourceSpec {
            id: "test",
            dir: tmp.0.clone(),
            stem: "test",
            max_bytes,
        };
        let (full, trunc) = read_source_ring(&spec, None);
        assert!(!trunc);
        let nums: Vec<u32> = full
            .lines()
            .map(|l| l[5..7].parse::<u32>().unwrap())
            .collect();
        assert_eq!(nums.last().copied(), Some(29));
        for w in nums.windows(2) {
            assert_eq!(w[1], w[0] + 1, "out of order: {nums:?}");
        }
    }

    #[test]
    fn oversized_write_is_clamped_on_utf8_boundary() {
        let tmp = TempDir::new("oversized");
        let max_bytes = 40u64; // half = 20 bytes
        let writer = RingFileWriter::open(&tmp.0, "big", max_bytes).unwrap();

        let big = "中".repeat(20); // 60 bytes
        writer.write_bytes(big.as_bytes());
        writer.flush();

        let active_len = std::fs::metadata(tmp.0.join("big.log")).unwrap().len();
        assert!(active_len <= 20, "active_len={active_len}");
        let read_back = std::fs::read_to_string(tmp.0.join("big.log")).unwrap();
        assert!(!read_back.is_empty());
        assert!(read_back.chars().all(|c| c == '中'));
    }

    #[test]
    fn clear_removes_backup_and_resets_active() {
        let tmp = TempDir::new("clear");
        let writer = RingFileWriter::open(&tmp.0, "clr", 80).unwrap();
        for i in 0..8 {
            writer.write_bytes(format!("entry-{i:02}-payload\n").as_bytes());
        }
        writer.flush();
        assert!(tmp.0.join("clr.log.1").exists());

        writer.clear().unwrap();
        assert!(!tmp.0.join("clr.log.1").exists());
        assert_eq!(std::fs::metadata(tmp.0.join("clr.log")).unwrap().len(), 0);

        writer.write_bytes(b"after-clear\n");
        writer.flush();
        assert_eq!(
            std::fs::read_to_string(tmp.0.join("clr.log")).unwrap(),
            "after-clear\n"
        );
    }

    #[test]
    fn tail_read_handles_truncation_and_multibyte_utf8() {
        let tmp = TempDir::new("tail");
        let p = tmp.0.join("tail.log");
        let content = "01-第一行\n02-第二行\n03-第三行\n04-第四行\n";
        std::fs::write(&p, content.as_bytes()).unwrap();

        let (tail, truncated) = read_tail_file(&p, Some(24));
        assert!(truncated);
        assert!(tail.ends_with("04-第四行\n"));
        assert!(!tail.contains('\u{FFFD}'));
        assert!(!tail.starts_with('-'));
    }

    #[test]
    fn water_fill_budget_gives_small_sources_full_allocation() {
        let budgets = allocate_budgets(&[3_000_000, 10_000, 2_000], 100_000);
        assert_eq!(budgets[1], 10_000);
        assert_eq!(budgets[2], 2_000);
        assert_eq!(budgets[0], 88_000);
        assert_eq!(budgets.iter().sum::<u64>(), 100_000);
    }

    #[test]
    fn utc_formatting_is_accurate() {
        assert_eq!(format_utc_iso(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        // 2026-12-09T12:34:56.789Z = 1796819696s + 789ms from epoch? Let's verify known date 2024-02-29T01:02:03.004Z
        // Days from 1970-01-01 to 2024-02-29 = 19782
        let t = UNIX_EPOCH + Duration::from_secs(19_782 * 86_400 + 3723) + Duration::from_millis(4);
        assert_eq!(format_utc_iso(t), "2024-02-29T01:02:03.004Z");
        assert_eq!(format_utc_compact(t), "20240229-010203Z");
    }
}
