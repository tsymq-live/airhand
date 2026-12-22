use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tauri::async_runtime::JoinHandle;
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, ServerOptions};
use tokio::sync::{mpsc, watch};
use tracing::{debug, info, warn};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, ERROR_PIPE_BUSY, HANDLE, HLOCAL,
    LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsWellKnownSid,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel, WinBuiltinAdministratorsSid,
    WinLocalSystemSid,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ, FILE_SHARE_NONE, FILE_WRITE_DATA,
    OPEN_EXISTING, SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT,
};
use windows::Win32::System::Pipes::{GetNamedPipeClientProcessId, GetNamedPipeClientSessionId};
use windows::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSGetActiveConsoleSessionId};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::HSTRING;

use crate::host::HostCmd;
use crate::host::gate::DesktopGate;
use crate::status::{HostStatus, ServiceStatus, StatusHub};

const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;0x12019b;;;IU)";

pub(super) fn my_session() -> u32 {
    let mut s = 0;
    unsafe {
        let _ = ProcessIdToSessionId(GetCurrentProcessId(), &mut s);
    }
    s
}

fn pipe_name(session: u32) -> String {
    format!(r"\\.\pipe\airhand-plus-host-{session}")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStatus {
    pub host: HostStatus,
    pub autostart: bool,
    #[serde(default)]
    pub server: Option<crate::config::ServerChoice>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ToAgent {
    LocalTerminals {
        number: Option<u32>,
        offset: u64,
    },
    KickAll,
    NewCode,
    SetAutostart {
        on: bool,
    },
    /// 已经由托盘整理好、`code` 用那个用户的 DPAPI 加密过（见 [`crate::devices::for_file`]）
    SaveDevices {
        devices: Vec<crate::devices::Device>,
    },
    NewPairingCode,
    ForgetPaired,
    /// 控制台的身份（那个用户的 DPAPI 加密过，见 [`crate::config::controller_identity`]）写进 config.toml
    SaveControllerKey {
        key: String,
    },
    SetLanguage {
        lang: crate::i18n::Lang,
    },
    SetLockOnEnd {
        on: bool,
    },
    SetRemoteTerminal {
        on: bool,
    },
    SetUpdate {
        channel: crate::update::Channel,
        check: bool,
        proxy: Option<String>,
    },
    SetServer {
        server: String,
        fingerprint: String,
    },
    RefreshAuth,
    /// 更新控制台账号登录会话列表（托盘按当前用户 DPAPI 加密好后交由服务落盘）
    SaveAccountSessions {
        entries: Vec<String>,
    },
    SetHostBinding {
        binding: crate::config::HostBinding,
    },
    ClearHostBinding {
        server: Option<String>,
    },
    SaveDisplay {
        display: crate::client_settings::DisplaySettings,
    },
    SaveKeyboard {
        keyboard: crate::client_settings::KeyboardSettings,
    },
    SaveGamepad {
        gamepad: crate::client_settings::GamepadSettings,
    },
    SaveSecurity {
        security: crate::client_settings::StoredSecurityConfig,
        lock_on_end: bool,
        remote_terminal: bool,
        privacy_mode: bool,
        #[serde(default)]
        privacy_on_start: bool,
    },
    SaveLockPasswordHash {
        hash: Option<String>,
    },
    SaveProxy {
        proxy: crate::client_settings::ProxyConfig,
    },
    SetGpu {
        preference: crate::host::gpu::GpuPreference,
    },
    RefreshGpus,
    RefreshDrivers,
    ClearLogs,
    SetPrivacySettings {
        change: crate::status::PrivacySettingsChange,
    },
}

async fn send_line<W: AsyncWrite + Unpin>(w: &mut W, msg: &impl Serialize) -> Result<()> {
    let mut line = serde_json::to_vec(msg)?;
    line.push(b'\n');
    w.write_all(&line).await?;
    Ok(())
}

struct Attrs(SECURITY_ATTRIBUTES);
unsafe impl Send for Attrs {}
unsafe impl Sync for Attrs {}

fn attrs() -> Result<&'static Attrs> {
    static ATTRS: std::sync::OnceLock<Attrs> = std::sync::OnceLock::new();
    if let Some(a) = ATTRS.get() {
        return Ok(a);
    }
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(PIPE_SDDL),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
    }
    .context("ConvertStringSecurityDescriptorToSecurityDescriptor")?;
    Ok(ATTRS.get_or_init(|| {
        Attrs(SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        })
    }))
}

pub(super) fn create(name: &str, first: bool) -> Result<NamedPipeServer> {
    let attrs = attrs()?;
    let server = unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(name, &attrs.0 as *const _ as *mut _)
    }
    .with_context(|| format!("can't create {name}"))?;
    Ok(server)
}

#[derive(Clone)]
pub struct Agent {
    pub cmds: mpsc::UnboundedSender<HostCmd>,
    pub autostart: Arc<watch::Sender<bool>>,
    pub gate: Arc<DesktopGate>,
    pub sync: crate::host::BindingSync,
}

const MAX_IPC_LINE_BYTES: usize = 256 * 1024;
const MAX_TO_AGENT_LINE_BYTES: usize =
    airhand_proto::files::MAX_CLIPBOARD_PNG.div_ceil(3) * 4 + 4096;
const MAX_IPC_CONNS: usize = 16;

async fn read_line_limited<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<Option<String>> {
    loop {
        let avail = reader.fill_buf().await?;
        if avail.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            if buf.ends_with(b"\r") {
                buf.pop();
            }
            return String::from_utf8(std::mem::take(buf))
                .map(Some)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e));
        }
        if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
            if buf.len() + pos > max_bytes {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "IPC line exceeds maximum length",
                ));
            }
            buf.extend_from_slice(&avail[..pos]);
            reader.consume(pos + 1);
            if buf.ends_with(b"\r") {
                buf.pop();
            }
            return String::from_utf8(std::mem::take(buf))
                .map(Some)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e));
        }
        let len = avail.len();
        if buf.len() + len > max_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "IPC line exceeds maximum length",
            ));
        }
        buf.extend_from_slice(avail);
        reader.consume(len);
    }
}

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub(crate) fn verify_authenticode(path: &std::path::Path) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Security::WinTrust::{
        WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
        WTD_CHOICE_FILE, WTD_REVOCATION_CHECK_NONE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE,
        WTD_STATEACTION_VERIFY, WTD_UI_NONE, WinVerifyTrust,
    };
    use windows::core::PCWSTR;

    let wide = HSTRING::from(path.as_os_str());
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(wide.as_ptr()),
        hFile: HANDLE::default(),
        pgKnownSubject: std::ptr::null_mut(),
    };
    let mut data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut file_info,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_REVOCATION_CHECK_NONE,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let status = unsafe { WinVerifyTrust(HWND::default(), &mut action, (&raw mut data).cast()) };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe {
        let _ = WinVerifyTrust(HWND::default(), &mut action, (&raw mut data).cast());
    }
    status == 0
}

fn process_integrity_medium_or_higher(proc: HANDLE) -> bool {
    const MANDATORY_MEDIUM_RID: u32 = 0x2000;
    let mut token = HANDLE::default();
    if unsafe { OpenProcessToken(proc, TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let _token_guard = OwnedHandle(token);
    let mut needed = 0u32;
    let _ = unsafe { GetTokenInformation(token, TokenIntegrityLevel, None, 0, &mut needed) };
    if needed < std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32 {
        return false;
    }
    let mut buf = vec![0u8; needed as usize];
    if unsafe {
        GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(buf.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
    }
    .is_err()
    {
        return false;
    }
    unsafe {
        let label = &*(buf.as_ptr().cast::<TOKEN_MANDATORY_LABEL>());
        if label.Label.Sid.is_invalid() {
            return false;
        }
        let count_ptr = GetSidSubAuthorityCount(label.Label.Sid);
        if count_ptr.is_null() {
            return false;
        }
        let count = *count_ptr;
        if count == 0 {
            return false;
        }
        let rid_ptr = GetSidSubAuthority(label.Label.Sid, u32::from(count - 1));
        if rid_ptr.is_null() {
            return false;
        }
        *rid_ptr >= MANDATORY_MEDIUM_RID
    }
}

fn process_image_path(proc: HANDLE) -> Result<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut buf = vec![0u16; 1024];
    loop {
        let mut len = buf.len() as u32;
        match unsafe {
            QueryFullProcessImageNameW(
                proc,
                PROCESS_NAME_WIN32,
                windows::core::PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
        } {
            Ok(()) => {
                let s = std::ffi::OsString::from_wide(&buf[..len as usize]);
                return Ok(std::path::PathBuf::from(s));
            }
            Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() && buf.len() < 32768 => {
                buf.resize(buf.len() * 2, 0);
            }
            Err(e) => return Err(e).context("QueryFullProcessImageNameW"),
        }
    }
}

pub(super) fn verify_pipe_client(pipe: HANDLE, expected_session: u32) -> Result<()> {
    let mut client_session = u32::MAX;
    unsafe { GetNamedPipeClientSessionId(pipe, &mut client_session) }
        .context("GetNamedPipeClientSessionId")?;
    if client_session != expected_session {
        anyhow::bail!("pipe client session {client_session} != expected {expected_session}");
    }
    let mut pid = 0u32;
    unsafe { GetNamedPipeClientProcessId(pipe, &mut pid) }
        .context("GetNamedPipeClientProcessId")?;
    if pid == 0 {
        anyhow::bail!("pipe client PID is 0");
    }
    let proc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .context("OpenProcess pipe client")?;
    let _proc_guard = OwnedHandle(proc);
    if !process_integrity_medium_or_higher(proc) {
        anyhow::bail!("pipe client integrity level below Medium");
    }
    let client_exe = process_image_path(proc)?;
    let self_exe = std::env::current_exe().context("current_exe")?;
    if !super::same_file(&client_exe, &self_exe) {
        anyhow::bail!("pipe client binary mismatch");
    }
    if verify_authenticode(&self_exe) && !verify_authenticode(&client_exe) {
        anyhow::bail!("pipe client binary failed Authenticode signature check");
    }
    Ok(())
}

pub(super) async fn create_first_with_retry(name: &str) -> Result<NamedPipeServer> {
    let mut last_err = None;
    for attempt in 0..20 {
        match create(name, true) {
            Ok(s) => return Ok(s),
            Err(e) => {
                let transient = e.chain().any(|cause| {
                    cause.downcast_ref::<std::io::Error>().is_some_and(|ioe| {
                        ioe.kind() == std::io::ErrorKind::PermissionDenied
                            || matches!(
                                ioe.raw_os_error(),
                                Some(x) if x == ERROR_ACCESS_DENIED.0 as i32
                                    || x == ERROR_PIPE_BUSY.0 as i32
                            )
                    })
                });
                if !transient || attempt == 19 {
                    return Err(e);
                }
                last_err = Some(e);
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("can't create {name}")))
}

pub(super) struct Listener {
    name: String,
    server: NamedPipeServer,
    first: Option<NamedPipeServer>,
}

impl Listener {
    pub(super) async fn listen(autostart: bool) -> Result<Self> {
        Self::listen_on(pipe_name(my_session()), autostart).await
    }

    async fn listen_on(name: String, autostart: bool) -> Result<Self> {
        let server = create_first_with_retry(&name).await?;
        info!("listening on {name}");
        let mut listener = Self {
            name,
            server,
            first: None,
        };
        if !autostart {
            // 托盘每 500 ms 重试一次。服务被单独启动、或者注销时被控端被系统结束又被服务拉起，
            // 都不能无限等下去。等待期间只监听本地管道。
            listener.first = Some(
                tokio::time::timeout(Duration::from_secs(5), listener.accept())
                    .await
                    .context("no Airhand tray in this session")?,
            );
        }
        Ok(listener)
    }

    async fn accept(&mut self) -> NamedPipeServer {
        loop {
            if let Err(e) = self.server.connect().await {
                warn!("pipe connect failed: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
            // 先开好下一个实例给后面的托盘，再处理这一个
            let next = loop {
                match create(&self.name, false) {
                    Ok(s) => break s,
                    Err(e) => {
                        warn!("{e:#}");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            };
            let client = std::mem::replace(&mut self.server, next);
            use std::os::windows::io::AsRawHandle;
            if verify_pipe_client(HANDLE(client.as_raw_handle()), my_session()).is_ok() {
                return client;
            }
            warn!("rejected a pipe client that isn't this session's Airhand tray");
        }
    }

    /// 最后一个托盘断开时看最新的开关，而不是进程启动时的 config::settings()。
    /// 锁屏、睡眠和关掉主窗口不会断开管道；注销、快速关机和托盘进程崩溃会。
    pub(super) async fn serve(mut self, hub: StatusHub, agent: Agent) {
        let mut trays = tokio::task::JoinSet::new();
        let mut next = self.first.take();
        loop {
            if let Some(client) = next.take() {
                if trays.len() < MAX_IPC_CONNS {
                    trays.spawn(serve_tray(client, hub.clone(), agent.clone()));
                }
            }
            if trays.is_empty() && !*agent.autostart.borrow() {
                return;
            }
            tokio::select! {
                result = trays.join_next(), if !trays.is_empty() => {
                    if let Some(Ok(Err(e))) = result {
                        debug!("tray disconnected: {e:#}");
                    }
                }
                client = self.accept() => next = Some(client),
            }
        }
    }
}

async fn serve_tray(pipe: NamedPipeServer, hub: StatusHub, agent: Agent) -> Result<()> {
    let (r, mut w) = tokio::io::split(pipe);
    let mut reader = BufReader::new(r);
    let mut line_buf = Vec::new();
    let mut hub_rx = hub.subscribe();
    let mut auto_rx = agent.autostart.subscribe();
    let mut link_rx = crate::config::watch_link();
    let mut last: Option<AgentStatus> = None;
    loop {
        let status = AgentStatus {
            host: hub_rx.borrow_and_update().host.clone(),
            autostart: *auto_rx.borrow_and_update(),
            server: Some(crate::config::ServerChoice::of(
                &link_rx.borrow_and_update(),
            )),
        };
        if last.as_ref() != Some(&status) {
            send_line(&mut w, &status).await?;
            last = Some(status);
        }
        tokio::select! {
            r = hub_rx.changed() => r?,
            r = auto_rx.changed() => r?,
            r = link_rx.changed() => r?,
            line = read_line_limited(&mut reader, &mut line_buf, MAX_TO_AGENT_LINE_BYTES) => {
                let Some(line) = line? else { return Ok(()) };
                match serde_json::from_str::<ToAgent>(&line) {
                    Ok(ToAgent::LocalTerminals { number, offset }) => {
                        let reply = crate::host::terminal::local_view(number, offset);
                        send_line(&mut w, &reply).await?;
                    }
                    Ok(msg) => handle(msg, &agent, &hub).await,
                    Err(e) => warn!("invalid message from the tray: {e}"),
                }
            }
        }
    }
}

async fn handle(msg: ToAgent, agent: &Agent, hub: &StatusHub) {
    let (cmds, autostart) = (&agent.cmds, &agent.autostart);
    match msg {
        ToAgent::LocalTerminals { .. } => unreachable!("handled by serve_tray"),
        ToAgent::KickAll => {
            let _ = cmds.send(HostCmd::KickAll);
        }
        ToAgent::NewCode => {
            let _ = cmds.send(HostCmd::NewCode);
        }
        ToAgent::NewPairingCode => {
            let gate = agent.gate.clone();
            let _ = tokio::task::spawn_blocking(move || gate.new_pairing_code()).await;
        }
        ToAgent::ForgetPaired => {
            let gate = agent.gate.clone();
            let _ = tokio::task::spawn_blocking(move || gate.forget_paired()).await;
        }
        ToAgent::SaveControllerKey { key } => {
            let r =
                tokio::task::spawn_blocking(move || crate::config::save_controller_key(&key)).await;
            match r {
                Ok(Ok(())) => debug!("saved a console identity"),
                Ok(Err(e)) => warn!("can't save the console identity: {e:#}"),
                Err(e) => warn!("can't save the console identity: {e}"),
            }
        }
        ToAgent::SetLanguage { lang } => {
            crate::i18n::set(lang);
            let r = tokio::task::spawn_blocking(move || crate::config::save_language(lang)).await;
            match r {
                Ok(Ok(())) => info!(?lang, "UI language saved"),
                Ok(Err(e)) => warn!("can't save the UI language: {e:#}"),
                Err(e) => warn!("can't save the UI language: {e}"),
            }
        }
        ToAgent::SetLockOnEnd { on } => {
            let hub = hub.clone();
            let _ =
                tokio::task::spawn_blocking(move || crate::host::set_lock_on_end(&hub, on)).await;
        }
        ToAgent::SetRemoteTerminal { on } => {
            let hub = hub.clone();
            let _ =
                tokio::task::spawn_blocking(move || crate::host::terminal::save_allowed(&hub, on))
                    .await;
        }
        ToAgent::SetUpdate { channel, check, proxy } => {
            let r = tokio::task::spawn_blocking(move || crate::config::save_update(channel, check, proxy))
                .await;
            match r {
                Ok(Ok(())) => info!(channel = channel.code(), check, "update settings saved"),
                Ok(Err(e)) => warn!("can't save the update settings: {e:#}"),
                Err(e) => warn!("can't save the update settings: {e}"),
            }
        }
        ToAgent::SetServer {
            server,
            fingerprint,
        } => {
            let r = tokio::task::spawn_blocking(move || {
                let choice = crate::config::ServerChoice::new(&server, &fingerprint)?;
                crate::config::set_server(&choice)
            })
            .await;
            match r {
                Ok(Ok(())) => {}
                Ok(Err(e)) => warn!("can't change the relay server: {e:#}"),
                Err(e) => warn!("can't change the relay server: {e}"),
            }
        }
        ToAgent::SetAutostart { on } => {
            let r = tokio::task::spawn_blocking(move || {
                super::choose_autostart(on)?;
                crate::config::save_autostart(on)
            })
            .await;
            match r {
                Ok(Ok(())) => {
                    info!(on, "autostart changed");
                    autostart.send_replace(on);
                }
                Ok(Err(e)) => warn!("can't change autostart: {e:#}"),
                Err(e) => warn!("can't change autostart: {e}"),
            }
        }
        ToAgent::SaveDevices { devices } => {
            let n = devices.len();
            let r =
                tokio::task::spawn_blocking(move || crate::config::save_devices(&devices)).await;
            match r {
                Ok(Ok(())) => debug!(n, "saved the devices"),
                Ok(Err(e)) => warn!("can't save the devices: {e:#}"),
                Err(e) => warn!("can't save the devices: {e}"),
            }
        }
        ToAgent::RefreshAuth => {
            let _ = cmds.send(HostCmd::RefreshAuth);
        }
        ToAgent::SaveAccountSessions { entries } => {
            let r =
                tokio::task::spawn_blocking(move || crate::config::save_account_sessions(&entries))
                    .await;
            match r {
                Ok(Ok(())) => debug!("saved account sessions"),
                Ok(Err(e)) => warn!("can't save account sessions: {e:#}"),
                Err(e) => warn!("can't save account sessions: {e}"),
            }
        }
        ToAgent::SetHostBinding { binding } => {
            let r = tokio::task::spawn_blocking(move || crate::config::save_host_binding(&binding))
                .await;
            match r {
                Ok(Ok(())) => {
                    info!("saved host account binding");
                    agent.sync.refresh();
                }
                Ok(Err(e)) => warn!("can't save host account binding: {e:#}"),
                Err(e) => warn!("can't save host account binding: {e}"),
            }
        }
        ToAgent::ClearHostBinding { server } => {
            let r = tokio::task::spawn_blocking(move || {
                crate::config::clear_host_binding(server.as_deref())
            })
            .await;
            match r {
                Ok(Ok(())) => {
                    info!("cleared host account binding");
                    agent.sync.refresh();
                }
                Ok(Err(e)) => warn!("can't clear host account binding: {e:#}"),
                Err(e) => warn!("can't clear host account binding: {e}"),
            }
        }
        ToAgent::SaveDisplay { display } => {
            let r =
                tokio::task::spawn_blocking(move || crate::config::save_display(&display)).await;
            if let Ok(Err(e)) | Err(e) = r.map_err(|e| anyhow::anyhow!(e)) {
                warn!("can't save display settings: {e:#}");
            }
        }
        ToAgent::SaveKeyboard { keyboard } => {
            let r =
                tokio::task::spawn_blocking(move || crate::config::save_keyboard(&keyboard)).await;
            if let Ok(Err(e)) | Err(e) = r.map_err(|e| anyhow::anyhow!(e)) {
                warn!("can't save keyboard settings: {e:#}");
            }
        }
        ToAgent::SaveGamepad { gamepad } => {
            let r =
                tokio::task::spawn_blocking(move || crate::config::save_gamepad(&gamepad)).await;
            if let Ok(Err(e)) | Err(e) = r.map_err(|e| anyhow::anyhow!(e)) {
                warn!("can't save gamepad settings: {e:#}");
            }
        }
        ToAgent::SaveSecurity {
            security,
            lock_on_end,
            remote_terminal,
            privacy_mode,
            privacy_on_start,
        } => {
            let hub = hub.clone();
            let cmds = cmds.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let policy =
                    crate::config::PrivacyPolicy::from_flags(privacy_mode, privacy_on_start);
                if let Err(e) = crate::config::save_security(&security) {
                    warn!("can't save security settings: {e:#}");
                }
                if let Err(e) = crate::config::save_lock_on_end(lock_on_end) {
                    warn!("can't save lock_on_end: {e:#}");
                }
                if let Err(e) = crate::config::save_remote_terminal(remote_terminal) {
                    warn!("can't save remote_terminal: {e:#}");
                }
                if let Err(e) = crate::config::save_privacy_policy(policy) {
                    warn!("can't save privacy_policy: {e:#}");
                }
                crate::host::apply_security_settings(
                    &hub,
                    &cmds,
                    &security,
                    lock_on_end,
                    remote_terminal,
                    policy,
                );
            })
            .await;
        }
        ToAgent::SaveLockPasswordHash { hash } => {
            let _ = tokio::task::spawn_blocking(move || {
                if let Err(e) = crate::config::save_lock_password_hash(hash.as_deref()) {
                    warn!("can't save app lock password: {e:#}");
                }
            })
            .await;
        }
        ToAgent::SaveProxy { proxy } => {
            let _ = tokio::task::spawn_blocking(move || {
                if let Err(e) = crate::config::set_proxy(&proxy) {
                    warn!("can't save proxy settings: {e:#}");
                }
            })
            .await;
        }
        ToAgent::SetGpu { preference } => {
            let hub = hub.clone();
            match tokio::task::spawn_blocking(move || {
                crate::host::gpu::save_and_apply(&hub, preference)
            })
            .await
            {
                Ok(Ok(st)) => info!(preference = ?st.preference, "updated encoding GPU preference"),
                Ok(Err(e)) => warn!("can't update encoding GPU preference: {e:#}"),
                Err(e) => warn!("can't update encoding GPU preference: {e}"),
            }
        }
        ToAgent::RefreshGpus => {
            let hub = hub.clone();
            if let Err(e) =
                tokio::task::spawn_blocking(move || crate::host::gpu::refresh(&hub)).await
            {
                warn!("can't refresh encoding GPUs: {e}");
            }
        }
        ToAgent::RefreshDrivers => {
            let hub = hub.clone();
            if let Err(e) = tokio::task::spawn_blocking(move || {
                crate::host::drivers::refresh(&hub);
                crate::host::gamepad::probe();
            })
            .await
            {
                warn!("can't refresh driver status: {e}");
            }
        }
        ToAgent::ClearLogs => {
            if let Err(e) =
                tokio::task::spawn_blocking(crate::logs::clear_service_logs_in_agent).await
            {
                warn!("can't clear service logs: {e}");
            }
        }
        ToAgent::SetPrivacySettings { change } => {
            let hub = hub.clone();
            let _ = tokio::task::spawn_blocking(move || {
                crate::host::virtual_display::saver::set(&hub, change)
            })
            .await;
        }
    }
}

type TerminalReply = tokio::sync::oneshot::Sender<crate::host::terminal::LocalView>;
type TerminalQuery = (Option<u32>, u64, TerminalReply);

pub struct AgentLink {
    queries: mpsc::Sender<TerminalQuery>,
    tx: mpsc::UnboundedSender<ToAgent>,
    task: JoinHandle<()>,
}

impl AgentLink {
    pub fn start(hub: StatusHub, on_stopped: impl FnOnce() + Send + 'static) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let (queries, reads) = mpsc::channel(1);
        let task = tauri::async_runtime::spawn(run(hub, rx, reads, on_stopped));
        Self { tx, task, queries }
    }

    pub(crate) fn terminals(
        &self,
        number: Option<u32>,
        offset: u64,
    ) -> tokio::sync::oneshot::Receiver<crate::host::terminal::LocalView> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = self.queries.try_send((number, offset, tx));
        rx
    }

    pub fn send(&self, msg: ToAgent) {
        let _ = self.tx.send(msg);
    }
}

impl Drop for AgentLink {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn run(
    hub: StatusHub,
    mut rx: mpsc::UnboundedReceiver<ToAgent>,
    mut reads: mpsc::Receiver<TerminalQuery>,
    on_stopped: impl FnOnce() + Send + 'static,
) {
    let name = pipe_name(my_session());
    let mut seen_running = false;
    let mut last_open_err: Option<std::io::ErrorKind> = None;
    let mut lang = None;
    let mut update = None;
    loop {
        match open(&name) {
            Ok(pipe) => {
                last_open_err = None;
                let first = [lang.take(), update.take()];
                if let Err(e) =
                    talk(pipe, &hub, &mut rx, &mut reads, &mut seen_running, first).await
                {
                    debug!("lost the connection to the host: {e:#}");
                }
                hub.send_modify(|s| {
                    s.host = HostStatus::default();
                    if let Some(svc) = &mut s.service {
                        svc.connected = false;
                    }
                });
            }
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
            Err(e) => {
                let kind = e.kind();
                if last_open_err != Some(kind) {
                    debug!(pipe = %name, error = %e, "can't open the host pipe yet");
                    last_open_err = Some(kind);
                }
            }
        }
        while let Ok(msg) = rx.try_recv() {
            match msg {
                ToAgent::SetLanguage { .. } => lang = Some(msg),
                ToAgent::SetUpdate { .. } => update = Some(msg),
                _ => {}
            }
        }
        let (state, console) = tokio::task::spawn_blocking(|| {
            (super::state(), unsafe { WTSGetActiveConsoleSessionId() })
        })
        .await
        .unwrap_or((super::State::Running, my_session()));
        if seen_running && matches!(state, super::State::Missing | super::State::Stopped) {
            info!(?state, "the Airhand Plus service stopped");
            on_stopped();
            return;
        }
        let running = matches!(state, super::State::Running | super::State::Starting);
        hub.send_if_modified(|s| {
            let Some(svc) = &mut s.service else {
                return false;
            };
            let before = *svc;
            svc.running = running;
            svc.elsewhere = console != my_session();
            *svc != before
        });
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

fn owned_by_system(handle: HANDLE) -> bool {
    unsafe {
        let mut owner = PSID::default();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let r = GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut sd),
        );
        if r.is_err() {
            return false;
        }
        let ok = IsWellKnownSid(owner, WinLocalSystemSid).as_bool()
            || IsWellKnownSid(owner, WinBuiltinAdministratorsSid).as_bool();
        LocalFree(Some(HLOCAL(sd.0)));
        ok
    }
}

fn open(name: &str) -> std::io::Result<NamedPipeClient> {
    open_pipe(name, true)
}

pub(super) fn open_pipe(name: &str, check_owner: bool) -> std::io::Result<NamedPipeClient> {
    let handle = unsafe {
        CreateFileW(
            &HSTRING::from(name),
            FILE_GENERIC_READ.0 | FILE_WRITE_DATA.0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS,
            None,
        )
    }
    .map_err(|e| std::io::Error::from_raw_os_error(e.code().0 & 0xFFFF))?;
    if check_owner && !owned_by_system(handle) {
        unsafe {
            let _ = CloseHandle(handle);
        }
        warn!("{name} isn't served by Airhand Plus, ignoring it");
        return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    }
    unsafe { NamedPipeClient::from_raw_handle(handle.0) }
}

async fn talk(
    pipe: NamedPipeClient,
    hub: &StatusHub,
    rx: &mut mpsc::UnboundedReceiver<ToAgent>,
    reads: &mut mpsc::Receiver<TerminalQuery>,
    seen_running: &mut bool,
    first: [Option<ToAgent>; 2],
) -> Result<()> {
    let (r, mut w) = tokio::io::split(pipe);
    let mut reader = BufReader::new(r);
    let mut line_buf = Vec::new();
    let mut pending: Option<TerminalReply> = None;
    for msg in first.into_iter().flatten() {
        send_line(&mut w, &msg).await?;
    }
    loop {
        tokio::select! {
            Some((number, offset, reply)) = reads.recv(), if pending.is_none() => {
                if !reply.is_closed() {
                    send_line(&mut w, &ToAgent::LocalTerminals { number, offset }).await?;
                    pending = Some(reply);
                }
            }
            line = read_line_limited(&mut reader, &mut line_buf, MAX_IPC_LINE_BYTES) => {
                let Some(line) = line? else { return Ok(()) };
                if pending.is_some()
                    && let Ok(view) = serde_json::from_str::<crate::host::terminal::LocalView>(&line)
                {
                    let _ = pending.take().unwrap().send(view);
                    continue;
                }
                let st: AgentStatus = serde_json::from_str(&line)?;
                *seen_running = true;
                if let Some(server) = &st.server {
                    crate::config::apply_server(server);
                }
                hub.send_modify(|s| {
                    s.host = st.host;
                    s.service = Some(ServiceStatus {
                        connected: true,
                        running: true,
                        elsewhere: false,
                        autostart: st.autostart,
                    });
                });
            }
            msg = rx.recv() => {
                let Some(msg) = msg else { return Ok(()) };
                send_line(&mut w, &msg).await?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status;

    #[tokio::test]
    async fn status_and_commands() {
        let name = format!(r"\\.\pipe\airhand-test-{:016x}", rand::random::<u64>());
        let hub = status::new_hub();
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        let autostart = Arc::new(watch::Sender::new(true));
        let gate = DesktopGate::load(hub.clone());
        let agent = Agent {
            cmds: cmd_tx.clone(),
            autostart,
            gate: gate.clone(),
            sync: crate::host::BindingSync::for_test(cmd_tx, gate, hub.clone()),
        };
        let listener = Listener::listen_on(name.clone(), true).await.unwrap();
        tokio::spawn(listener.serve(hub.clone(), agent));

        let pipe = loop {
            match open_pipe(&name, false) {
                Ok(p) => break p,
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        };
        let (r, mut w) = tokio::io::split(pipe);
        let mut lines = BufReader::new(r).lines();
        let mut next = async || -> AgentStatus {
            let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            serde_json::from_str(&line).unwrap()
        };
        let first = next().await;
        assert_eq!((first.host.code, first.host.controllers.len()), (None, 0));
        assert!(first.autostart);

        hub.send_modify(|s| s.host.code = Some(123_456));
        assert_eq!(next().await.host.code, Some(123_456));

        send_line(&mut w, &ToAgent::SetLockOnEnd { on: true })
            .await
            .unwrap();
        assert_eq!(next().await.host.lock_on_end, Some(true));
        assert!(crate::host::ending::lock_on_end());
        crate::host::ending::set_lock_on_end(false);

        // 托盘和服务只交换方式、有没有图片和保存结果，状态中没有图片内容。
        let privacy = status::PrivacySettings {
            saver: true,
            saver_usb: Some(false),
            ..Default::default()
        };
        hub.send_modify(|s| s.host.privacy_settings = Some(privacy));
        assert_eq!(next().await.host.privacy_settings, Some(privacy));
        send_line(
            &mut w,
            &ToAgent::SetPrivacySettings {
                change: status::PrivacySettingsChange::Image(Some("invalid".into())),
            },
        )
        .await
        .unwrap();
        let saved = next().await.host.privacy_settings.unwrap();
        assert!(saved.failed && !saved.image);
        assert_eq!(saved.revision, 1);
        for on in [true, false] {
            send_line(
                &mut w,
                &ToAgent::SetPrivacySettings {
                    change: status::PrivacySettingsChange::SaverUsb(on),
                },
            )
            .await
            .unwrap();
            let saved = next().await.host.privacy_settings.unwrap();
            assert!(!saved.failed);
            assert_eq!(saved.saver_usb, Some(on));
            assert_eq!(saved.saver, privacy.saver);
        }

        send_line(&mut w, &ToAgent::NewCode).await.unwrap();
        let cmd = tokio::time::timeout(Duration::from_secs(5), cmd_rx.recv())
            .await
            .unwrap();
        assert!(matches!(cmd, Some(HostCmd::NewCode)));

        let current = || crate::config::ServerChoice::of(&crate::config::link());
        let before = current();
        assert_eq!(first.server.as_ref(), Some(&before));
        send_line(
            &mut w,
            &ToAgent::SetServer {
                server: "no port".into(),
                fingerprint: String::new(),
            },
        )
        .await
        .unwrap();
        send_line(
            &mut w,
            &ToAgent::SetServer {
                server: " relay.example.net:4433 ".into(),
                fingerprint: "AB".repeat(32),
            },
        )
        .await
        .unwrap();
        let changed = next().await.server.unwrap();
        assert_eq!(changed.server, "relay.example.net:4433");
        assert_eq!(changed.fingerprint, "ab".repeat(32));
        assert_eq!(current(), changed);
        crate::config::apply_server(&before);
    }

    #[tokio::test]
    async fn read_line_limited_rejects_oversized_and_preserves_partial_reads() {
        let mut reader = tokio::io::BufReader::with_capacity(4, b"hello\nworld\n".as_slice());
        let mut buf = Vec::new();
        assert_eq!(
            read_line_limited(&mut reader, &mut buf, 10).await.unwrap(),
            Some("hello".into())
        );
        assert_eq!(
            read_line_limited(&mut reader, &mut buf, 10).await.unwrap(),
            Some("world".into())
        );
        assert_eq!(
            read_line_limited(&mut reader, &mut buf, 10).await.unwrap(),
            None
        );

        let mut big = tokio::io::BufReader::new(b"12345678901\n".as_slice());
        buf.clear();
        let err = read_line_limited(&mut big, &mut buf, 10).await.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }
}
