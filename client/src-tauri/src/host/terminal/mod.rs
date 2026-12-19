#[cfg(windows)]
mod conpty;
#[cfg(windows)]
pub mod helper;
#[cfg(unix)]
mod unix;

use std::net::IpAddr;
use std::sync::{Arc, LazyLock, OnceLock};

use airhand_link::host::{
    Acks, Admitted, Outbox, Platform, Pty, Request, Shells, SpawnError, Start, TermHost,
};
use airhand_proto::session::{ByeReason, HostHello, HostMsg};
use airhand_proto::terminal::{TermError, TermSize};
use anyhow::{Result, bail};
use tokio::sync::watch;
use tracing::info;

use super::gate::DesktopGate;
use super::power;
use crate::config;
use crate::status::StatusHub;

#[cfg_attr(windows, allow(dead_code))]
const TERM: &str = "xterm-256color";

static ALLOWED: LazyLock<watch::Sender<bool>> =
    LazyLock::new(|| watch::Sender::new(config::settings().remote_terminal));

pub fn allowed() -> bool {
    *ALLOWED.borrow()
}

pub fn set_allowed(on: bool) {
    ALLOWED.send_replace(on);
    if !on {
        kill_all();
    }
}

pub fn host() -> Arc<TermHost> {
    static HOST: OnceLock<Arc<TermHost>> = OnceLock::new();
    HOST.get_or_init(|| TermHost::new(Arc::new(DesktopShells)))
        .clone()
}

/// Requested only by the unlocked local console. Never attach output to host status.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct LocalView {
    pub terminals: Vec<(u32, bool)>,
    pub chunk: Option<(TermSize, u64, String, bool)>,
}

pub(crate) fn local_view(number: Option<u32>, offset: u64) -> LocalView {
    use base64::Engine;
    let host = host();
    let chunk = number
        .and_then(|id| host.local_read(id, offset))
        .map(|(size, at, bytes, more)| {
            (
                size,
                at,
                base64::engine::general_purpose::STANDARD.encode(bytes),
                more,
            )
        });
    LocalView {
        terminals: host.local_list(),
        chunk,
    }
}

pub fn kill_all() {
    host().kill_all();
}

fn configured_shell() -> Option<String> {
    config::settings()
        .terminal_shell
        .clone()
        .filter(|s| !s.trim().is_empty())
}

struct DesktopShells;

impl Shells for DesktopShells {
    fn spawn(&self, size: TermSize) -> Result<Pty, SpawnError> {
        if !allowed() {
            return Err(SpawnError::new(TermError::Unavailable));
        }
        let shell = configured_shell();
        #[cfg(windows)]
        {
            if crate::winsvc::is_agent() {
                helper::spawn_as_user(size, shell.as_deref())
            } else {
                conpty::spawn(size, shell.as_deref())
            }
        }
        #[cfg(unix)]
        {
            unix::spawn(size, shell.as_deref())
        }
    }
}

struct NoVideo;

impl Acks for NoVideo {
    fn ack(&self, _stream: u8, _seq: u32, _arrived: u64) {}
}

pub struct TerminalSession {
    session_id: u64,
    out: Outbox,
    identity: Option<(Arc<DesktopGate>, IpAddr, Admitted)>,
    allowed: watch::Receiver<bool>,
    _up: Option<power::StayUp>,
}

impl TerminalSession {
    pub fn new(
        session_id: u64,
        out: Outbox,
        identity: (Arc<DesktopGate>, IpAddr, Admitted),
    ) -> Self {
        Self {
            session_id,
            out,
            identity: Some(identity),
            allowed: ALLOWED.subscribe(),
            _up: None,
        }
    }
}

impl Platform for TerminalSession {
    type Event = ();

    fn acks(&self) -> Arc<dyn Acks> {
        Arc::new(NoVideo)
    }

    fn confirmed(&mut self) {
        if let Some((gate, ip, admitted)) = self.identity.take() {
            gate.admitted(self.session_id, ip, &admitted);
        }
    }

    async fn start(&mut self, _start: Start) -> Result<()> {
        self._up = Some(power::stay_up());
        let (hostname, os) = crate::sysinfo::host_identity();
        info!(session_id = self.session_id, "terminal session starting");
        self.out.send(&HostMsg::Hello(HostHello {
            hostname,
            os,
            version: config::VERSION.to_string(),
            displays: Vec::new(),
            codecs: Vec::new(),
            platform: super::session::PLATFORM,
            touch: false,
            actions: Vec::new(),
            shown: Vec::new(),
            streams: 0,
        }))?;
        Ok(())
    }

    async fn request(&mut self, _req: Request) -> Result<()> {
        Ok(())
    }

    async fn next_event(&mut self) {
        loop {
            if self.allowed.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
            if !*self.allowed.borrow_and_update() {
                return;
            }
        }
    }

    async fn event(&mut self, _event: ()) -> Result<Option<ByeReason>> {
        bail!("remote terminals were turned off on this computer")
    }

    fn terminals(&self) -> Option<Arc<TermHost>> {
        Some(host())
    }

    fn debug_source(&self) -> Option<Arc<dyn airhand_link::debug::HostPlatformDebug>> {
        Some(Arc::new(TerminalDebugSource))
    }

    async fn stop(self) {}
}

struct TerminalDebugSource;

impl airhand_link::debug::HostPlatformDebug for TerminalDebugSource {
    fn snapshot(&self) -> airhand_link::debug::HostPlatformSnapshot {
        let (hostname, os) = crate::sysinfo::host_identity();
        airhand_link::debug::HostPlatformSnapshot {
            hostname,
            os,
            version: config::VERSION.to_string(),
            platform: format!("{:?}", super::session::PLATFORM).to_ascii_lowercase(),
            session_kind: "terminal".into(),
            audio_enabled: false,
            mic_active: false,
            awdl_active: None,
            streams: Vec::new(),
            codec_diagnostics: Vec::new(),
        }
    }
}

pub(crate) fn save_allowed(hub: &StatusHub, on: bool) {
    match config::save_remote_terminal(on) {
        Ok(()) => {
            set_allowed(on);
            info!(on, "remote terminals: changed");
        }
        Err(e) => tracing::warn!("can't change whether remote terminals are allowed: {e:#}"),
    }
    let on = allowed();
    hub.send_modify(|s| s.host.remote_terminal = Some(on));
}
