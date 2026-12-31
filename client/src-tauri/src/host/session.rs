use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use airhand_link::debug::{HostPlatformDebug, HostPlatformSnapshot, HostStreamMetrics};
use airhand_link::flow::Flow;
use airhand_link::host::{
    Acks, Either, Flows, Incoming, MicSink, Outbox, Platform, Request, Senders, Start,
    resolve_view, serve,
};
use airhand_proto::MAX_STREAMS;
use airhand_proto::session::{
    ByeReason, CameraState, DisplayInfo, HostHello, HostMsg, InputEvent, MicState, Notice, PrivacyState,
    QualitySettings, StreamView, VirtualDisplayConfig, VirtualDisplayState, stricter_short,
};

#[derive(Default)]
struct DesktopDebugState {
    hostname: String,
    os: String,
    version: String,
    platform: String,
    audio_enabled: bool,
    mic_active: bool,
    awdl_active: Option<bool>,
    streams: Vec<Option<(Arc<HostStreamMetrics>, Arc<Flow>)>>,
}

struct DesktopDebugSource(Arc<Mutex<DesktopDebugState>>);

impl HostPlatformDebug for DesktopDebugSource {
    fn snapshot(&self) -> HostPlatformSnapshot {
        let st = self.0.lock().unwrap();
        let mut streams = Vec::new();
        for (idx, item) in st.streams.iter().enumerate() {
            if let Some((metrics, flow)) = item {
                streams.push(metrics.to_stream_debug(idx as u8, &flow.snapshot(), 0));
            }
        }
        HostPlatformSnapshot {
            hostname: st.hostname.clone(),
            os: st.os.clone(),
            version: st.version.clone(),
            platform: st.platform.clone(),
            session_kind: "desktop".into(),
            audio_enabled: st.audio_enabled,
            mic_active: st.mic_active,
            awdl_active: st.awdl_active,
            streams,
            codec_diagnostics: super::encoder::codec_diagnostics(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct VirtualSent {
    state: VirtualDisplayState,
    display: Option<u8>,
    width: u32,
    height: u32,
    detail: Option<String>,
}
use anyhow::Result;
use bytes::Bytes;
use tokio::sync::{mpsc, watch};
use tokio::time::{Interval, MissedTickBehavior};
use tracing::{info, warn};

use super::audio::{self, AudioSubscription};
use super::camera;
use super::capture;
use super::cursor::SharedCursor;
use super::ending;
use super::gamepad::{self, Gamepads};
use super::gate::DesktopGate;
use super::input::InjectorThread;
use super::mic::{self, MicInput, MicLease, MicSession};
use super::pipeline::{self, Pipeline};
use super::power::{self, Awake};
use super::virtual_display::{self, Lease, Privacy};
#[cfg(target_os = "linux")]
use super::wayland;
use crate::clipboard::{self, ClipSync};
use crate::config;
use airhand_link::controller::Clip;

const VIDEO_QUEUE: usize = 2;

#[cfg(windows)]
pub(super) const PLATFORM: airhand_proto::session::Platform =
    airhand_proto::session::Platform::Windows;
#[cfg(target_os = "macos")]
pub(super) const PLATFORM: airhand_proto::session::Platform = airhand_proto::session::Platform::Mac;
#[cfg(not(any(windows, target_os = "macos")))]
pub(super) const PLATFORM: airhand_proto::session::Platform =
    airhand_proto::session::Platform::Linux;
const PERMISSION_CHECK: Duration = Duration::from_secs(2);
const DISPLAY_CHECK: Duration = Duration::from_secs(2);
const MIC_CHECK: Duration = Duration::from_secs(5);
const WAKE_WAIT: Duration = Duration::from_secs(3);
const AWDL_CHECK: Duration = Duration::from_secs(5);
const GAMEPAD_CHECK: Duration = Duration::from_secs(5);

fn follow_view(
    old: &[DisplayInfo],
    view: &[StreamView],
    new: &[DisplayInfo],
    fill_in: Option<&str>,
) -> Vec<StreamView> {
    let leaving = fill_in.filter(|v| new.iter().any(|d| d.name != *v));
    let followed: Vec<StreamView> = view
        .iter()
        .filter_map(|v| {
            let name = &old.get(v.display as usize)?.name;
            if leaving == Some(name.as_str()) {
                return None;
            }
            let display = new.iter().position(|n| &n.name == name)? as u8;
            Some(StreamView { display, ..*v })
        })
        .collect();
    if followed.is_empty()
        && let Some(v) = leaving
        && let Some(i) = new.iter().position(|d| d.name != v)
    {
        return vec![StreamView::display(i as u8)];
    }
    resolve_view(&followed, new.len(), MAX_STREAMS)
}

async fn audio_failure(sound: &mut Option<AudioSubscription>) -> Option<String> {
    match sound {
        Some(s) => s.failure_changed().await,
        None => std::future::pending().await,
    }
}

async fn awdl_due(tick: &mut Option<Interval>) {
    match tick {
        Some(t) => {
            t.tick().await;
        }
        None => std::future::pending().await,
    }
}

async fn mic_changed(mic: &mut Option<MicLease>) -> mic::Status {
    match mic {
        Some(m) => m.changed().await,
        None => std::future::pending().await,
    }
}

async fn clip_changed(
    rx: &mut Option<watch::Receiver<u64>>,
) -> std::result::Result<(), watch::error::RecvError> {
    match rx {
        Some(r) => r.changed().await,
        None => std::future::pending().await,
    }
}

fn permission_notice((screen, input): (bool, bool)) -> Notice {
    Notice::MissingPermissions { screen, input }
}

fn notice(n: Notice) -> HostMsg {
    HostMsg::Notice(Some(n))
}

pub(super) fn fallback_display() -> DisplayInfo {
    DisplayInfo {
        index: 0,
        name: String::new(),
        x: 0,
        y: 0,
        width: 1,
        height: 1,
        primary: true,
    }
}

fn ticker(period: Duration) -> Interval {
    let mut t = tokio::time::interval(period);
    t.set_missed_tick_behavior(MissedTickBehavior::Skip);
    t
}

async fn probe_displays() -> (Option<Vec<DisplayInfo>>, Option<String>) {
    tokio::task::spawn_blocking(|| {
        let listed = capture::try_displays();
        // 一个输出也没有时无需再查 CCD 来匹配虚拟屏，尤其是 CCD 本身可能正在出错。
        let fill_in = if listed.as_ref().is_none_or(Vec::is_empty) {
            None
        } else {
            virtual_display::filling_in()
        };
        (listed, fill_in)
    })
    .await
    .unwrap_or_default()
}

/// 等显示器出来（虚拟显示器补上、睡着的显示器亮起来），最多 `wait`：列出的显示器，等不到就是空的
async fn wait_for_displays(wait: Duration, screens: &Lease) -> Vec<DisplayInfo> {
    let deadline = tokio::time::Instant::now() + wait;
    while tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let (listed, fill_in) = probe_displays().await;
        screens.report_displays(listed.as_deref(), fill_in.as_deref());
        if let Some(now) = listed
            && !now.is_empty()
        {
            return now;
        }
    }
    Vec::new()
}

pub async fn run(inc: Incoming, gate: Arc<DesktopGate>) -> Result<()> {
    let session_id = inc.session_id;
    let ip = inc.peer.ip;
    let presence = ending::Slot::default();
    let slot = presence.clone();
    let result = serve(
        inc,
        &*gate,
        VIDEO_QUEUE,
        audio::QUEUE,
        |admitted, action| {
            gate.admitted(session_id, ip, admitted);
            super::device_action::run(action)
        },
        |admitted, senders| {
            let identity = (gate.clone(), ip, admitted.clone());
            use airhand_proto::handshake::SessionMode;
            if admitted.mode == SessionMode::Terminal {
                return Either::Right(super::terminal::TerminalSession::new(
                    session_id,
                    senders.out,
                    identity,
                ));
            }
            #[cfg(windows)]
            if admitted.mode == SessionMode::Application {
                return Either::Left(Either::Right(super::application::Application::new(
                    session_id, senders, slot, identity,
                )));
            }
            let view_only = admitted.mode == SessionMode::ViewOnly;
            let mut desktop = Desktop::new(session_id, senders, slot, admitted.key, view_only);
            desktop.identity = Some(identity);
            #[cfg(windows)]
            let desktop = Either::Left(desktop);
            Either::Left(desktop)
        },
    )
    .await;
    presence.end(result.is_ok());
    gamepad::ended(session_id, result.is_ok());
    mic::ended(session_id, result.is_ok());
    result
}

struct BgTask<T>(Option<tokio::task::JoinHandle<T>>);

impl<T> Default for BgTask<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> BgTask<T> {
    fn is_running(&self) -> bool {
        self.0.is_some()
    }

    fn start<F>(&mut self, fut: F)
    where
        F: std::future::Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        self.cancel();
        self.0 = Some(tokio::spawn(fut));
    }

    fn cancel(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }

    async fn next(&mut self) -> Result<T, tokio::task::JoinError> {
        let Some(handle) = self.0.as_mut() else {
            return std::future::pending().await;
        };
        let res = handle.await;
        self.0 = None;
        res
    }
}

impl<T> Drop for BgTask<T> {
    fn drop(&mut self) {
        self.cancel();
    }
}

struct Desktop {
    session_id: u64,
    /// 仅观看不接入本机输入设备和剪贴板；请求已由 airhand-link 按握手模式过滤。
    view_only: bool,
    identity: Option<(
        Arc<DesktopGate>,
        std::net::IpAddr,
        airhand_link::host::Admitted,
    )>,
    out: Outbox,
    video: Vec<mpsc::Sender<Bytes>>,
    audio: mpsc::Sender<Bytes>,
    displays: Vec<DisplayInfo>,
    view: Vec<StreamView>,
    settings: QualitySettings,
    flows: Arc<Flows>,
    cursor: Arc<Mutex<SharedCursor>>,
    pipelines: Vec<Option<Pipeline>>,
    annotations: super::annotation::Annotations,
    injector: Option<InjectorThread>,
    /// Wayland：握手确认之后才向本机用户请求授权，等待时照常处理 Ping 和断开。
    #[cfg(target_os = "linux")]
    portal: Option<wayland::Portal>,
    sound: Option<AudioSubscription>,
    host_mute: Option<audio::mute::Lease>,
    /// 从同意控制时起同步，不把等待授权时复制的东西发出去。纯 Wayland 没有 X11 剪贴板。
    clip: Option<ClipSync>,
    clip_changes: Option<watch::Receiver<u64>>,
    clip_tick: Interval,
    clip_offer: BgTask<Option<Arc<dyn airhand_link::files::Provider>>>,
    files: Option<airhand_link::files::Files>,
    permission_tick: Interval,
    display_tick: Interval,
    display_probe: BgTask<(Option<Vec<DisplayInfo>>, Option<String>)>,
    missing: (bool, bool),
    camera: Option<camera::Camera>,
    mic: Mic,
    mic_probe: BgTask<mic::Status>,
    screens: Lease,
    privacy_changes: watch::Receiver<Privacy>,
    virtual_changes: watch::Receiver<u64>,
    display_changes: watch::Receiver<u64>,
    privacy_sent: Option<Privacy>,
    virtual_sent: Option<VirtualSent>,
    privacy_at_start: bool,
    wake_deferred: bool,
    virtual_at_start: Option<VirtualDisplayConfig>,
    auto_switched_virtual: Option<String>,
    _awake: Option<Awake>,
    #[cfg(target_os = "macos")]
    _wifi: Option<crate::awdl::Session>,
    awdl_tick: Option<Interval>,
    awdl_told: bool,
    presence: ending::Slot,
    gamepads: Gamepads,
    gamepad_changes: watch::Receiver<gamepad::Status>,
    gamepad_sent: Option<gamepad::Status>,
    gamepad_tick: Interval,
    gamepad_probe: BgTask<gamepad::Status>,
    first_input_logged: bool,
    debug_state: Arc<Mutex<DesktopDebugState>>,
}

struct Mic {
    input: Arc<MicInput>,
    wanted: bool,
    lease: Option<MicLease>,
    sent: Option<mic::Status>,
    owner: watch::Receiver<Option<u64>>,
    tick: Interval,
    _session: MicSession,
}

impl Mic {
    fn waiting(&self) -> bool {
        mic::supported() && self.lease.is_none()
    }

    fn missing(&self) -> bool {
        self.waiting() && matches!(self.sent, Some((MicState::NoDriver | MicState::Failed, _)))
    }
}

enum Tick {
    Clipboard,
    ClipFilesReady(Option<Arc<dyn airhand_link::files::Provider>>),
    Audio(Option<String>),
    HostMute(bool),
    Permissions,
    Displays,
    DisplaysProbed(Option<Vec<DisplayInfo>>, Option<String>),
    #[cfg(target_os = "linux")]
    Portal(wayland::Event),
    Camera(CameraState),
    Mic(mic::Status),
    MicCheck,
    MicProbed(mic::Status),
    Privacy,
    VirtualDisplay,
    Awdl,
    Gamepad,
    GamepadCheck,
    GamepadProbed(gamepad::Status),
}

impl Desktop {
    fn new(
        session_id: u64,
        senders: Senders,
        presence: ending::Slot,
        controller: gamepad::Controller,
        view_only: bool,
    ) -> Self {
        let screens = virtual_display::join(session_id);
        Self {
            session_id,
            view_only,
            identity: None,
            gamepads: Gamepads::new(controller, session_id, senders.out.clone()),
            gamepad_changes: gamepad::status_changes(),
            gamepad_sent: None,
            gamepad_tick: ticker(GAMEPAD_CHECK),
            gamepad_probe: BgTask::default(),
            out: senders.out,
            video: senders.video,
            audio: senders.audio,
            displays: Vec::new(),
            view: Vec::new(),
            settings: QualitySettings::default(),
            flows: Arc::default(),
            cursor: Arc::default(),
            pipelines: (0..MAX_STREAMS).map(|_| None).collect(),
            annotations: Default::default(),
            injector: None,
            #[cfg(target_os = "linux")]
            portal: None,
            sound: None,
            host_mute: None,
            clip: None,
            clip_changes: None,
            clip_tick: ticker(clipboard::POLL),
            clip_offer: BgTask::default(),
            files: senders.files,
            permission_tick: ticker(PERMISSION_CHECK),
            display_tick: ticker(DISPLAY_CHECK),
            display_probe: BgTask::default(),
            missing: (false, false),
            camera: None,
            mic: Mic {
                input: Arc::default(),
                wanted: false,
                lease: None,
                sent: None,
                owner: mic::owner_changed(),
                tick: ticker(MIC_CHECK),
                _session: MicSession::new(session_id),
            },
            mic_probe: BgTask::default(),
            privacy_changes: screens.privacy_changes(),
            virtual_changes: screens.virtual_display_changes(),
            display_changes: screens.display_changes(),
            screens,
            privacy_sent: None,
            virtual_sent: None,
            privacy_at_start: false,
            wake_deferred: false,
            virtual_at_start: None,
            auto_switched_virtual: None,
            _awake: None,
            #[cfg(target_os = "macos")]
            _wifi: None,
            awdl_tick: cfg!(target_os = "macos").then(|| {
                let mut t =
                    tokio::time::interval_at(tokio::time::Instant::now() + AWDL_CHECK, AWDL_CHECK);
                t.set_missed_tick_behavior(MissedTickBehavior::Skip);
                t
            }),
            awdl_told: false,
            presence,
            first_input_logged: false,
            debug_state: {
                let (hostname, os) = crate::sysinfo::host_identity();
                Arc::new(Mutex::new(DesktopDebugState {
                    hostname,
                    os,
                    version: config::VERSION.to_string(),
                    platform: format!("{PLATFORM:?}").to_ascii_lowercase(),
                    streams: vec![None; MAX_STREAMS as usize],
                    ..Default::default()
                }))
            },
        }
    }

    /// 只有普通桌面允许标注。锁屏、防窥和仅观看期间不能把笔迹盖到本机屏幕上。
    fn sync_annotations(&mut self, reset: bool) -> Result<()> {
        let allowed = self.identity.is_none()
            && !self.view_only
            && self.injector.is_some()
            && !self.view.is_empty()
            && !self.screens.privacy().is_some_and(|p| {
                matches!(
                    p.state,
                    PrivacyState::Starting | PrivacyState::On | PrivacyState::ScreenOnly
                )
            });
        #[cfg(windows)]
        let allowed = allowed && super::desktop::user_desktop();
        #[cfg(target_os = "macos")]
        let allowed = allowed && !self.missing.0 && super::macos::screen_locked() != Some(true);
        #[cfg(target_os = "linux")]
        let allowed = allowed && self.portal.is_none();
        if let Some(msg) = self.annotations.update(allowed, reset) {
            self.out.send(&msg)?;
        }
        Ok(())
    }

    fn send_privacy(&mut self) -> Result<()> {
        let Some(p) = self.screens.session_privacy() else {
            return Ok(());
        };
        if self.privacy_sent.as_ref() == Some(&p) {
            return Ok(());
        }
        self.out.send(&HostMsg::Privacy {
            state: p.state,
            detail: p.detail.clone(),
        })?;
        self.privacy_sent = Some(p);
        Ok(())
    }

    async fn send_virtual_display(&mut self) -> Result<()> {
        let Some(status) = self.screens.virtual_display() else {
            return Ok(());
        };
        let display = virtual_display::resolve_display_index(&status, &self.displays);
        if status.state == VirtualDisplayState::On {
            if let Some(idx) = display
                && let Some(key) = status.display_name.clone()
                && self.auto_switched_virtual.as_deref() != Some(key.as_str())
            {
                self.auto_switched_virtual = Some(key);
                if (self.view.is_empty()
                    || (self.view.len() == 1 && self.view[0].display != idx))
                    && self.apply_view(vec![StreamView::display(idx)]).await
                {
                    self.out.send(&self.displays_msg())?;
                }
            }
        } else {
            self.auto_switched_virtual = None;
        }
        let msg = VirtualSent {
            state: status.state,
            display,
            width: status.width,
            height: status.height,
            detail: status.detail,
        };
        if self.virtual_sent.as_ref() == Some(&msg) {
            return Ok(());
        }
        self.out.send(&HostMsg::VirtualDisplay {
            state: msg.state,
            display: msg.display,
            width: msg.width,
            height: msg.height,
            detail: msg.detail.clone(),
        })?;
        self.virtual_sent = Some(msg);
        Ok(())
    }

    fn send_gamepad(&mut self, status: gamepad::Status) -> Result<()> {
        if self.gamepad_sent.as_ref() == Some(&status) {
            return Ok(());
        }
        let (state, detail) = status.clone();
        info!(session_id = self.session_id, ?state, ?detail, "gamepads");
        self.out.send(&HostMsg::Gamepad { state, detail })?;
        self.gamepad_sent = Some(status);
        Ok(())
    }

    fn send_mic(&mut self, status: mic::Status) -> Result<()> {
        self.debug_state.lock().unwrap().mic_active = self.mic.lease.is_some();
        if self.mic.sent.as_ref() == Some(&status) {
            return Ok(());
        }
        let (state, detail) = status.clone();
        self.out.send(&HostMsg::Mic { state, detail })?;
        self.mic.sent = Some(status);
        Ok(())
    }

    fn open_mic(&mut self) -> Result<()> {
        let status = match mic::open(self.session_id, &self.mic.input) {
            Ok(lease) => {
                let s = lease.status();
                self.mic.lease = Some(lease);
                s
            }
            Err(state) => (state, None),
        };
        self.send_mic(status)
    }

    fn missing_permissions(&self) -> (bool, bool) {
        let (screen, input) = super::missing_permissions();
        (screen, input && !self.view_only)
    }

    fn stream_settings(&self, stream: usize) -> QualitySettings {
        let mut s = self.settings;
        s.draw_cursor |= self.view_only;
        if let Some(v) = self.view.get(stream) {
            s.max_short = stricter_short(s.max_short, v.max_short);
        }
        s
    }

    fn shown(&self) -> Vec<u8> {
        self.view.iter().map(|v| v.display).collect()
    }

    fn displays_msg(&self) -> HostMsg {
        HostMsg::Displays {
            displays: self.displays.clone(),
            shown: self.shown(),
        }
    }

    async fn apply_view(&mut self, view: Vec<StreamView>) -> bool {
        let old = std::mem::replace(&mut self.view, view);
        let moved = old.len() != self.view.len()
            || old
                .iter()
                .zip(&self.view)
                .any(|(a, b)| a.display != b.display);
        if moved {
            if let Some(injector) = &mut self.injector {
                injector.release_all();
            }
            for (stream, (was, now)) in old.iter().zip(&self.view).enumerate() {
                if was.display != now.display
                    && let Some(p) = self.pipelines[stream].take()
                {
                    p.stop().await;
                    self.debug_state.lock().unwrap().streams[stream] = None;
                }
            }
            info!(session_id = self.session_id, view = ?self.view, "showing displays");
        }
        self.sync_video().await;
        moved
    }

    async fn sync_video(&mut self) {
        let active = if self.settings.video_paused {
            0
        } else {
            self.view.len()
        };
        self.cursor.lock().unwrap().set_streams(active);
        for stream in active..self.pipelines.len() {
            Pipeline::suspend(&mut self.pipelines[stream]).await;
            self.debug_state.lock().unwrap().streams[stream] = None;
        }
        for stream in 0..active {
            let settings = self.stream_settings(stream);
            if let Some(p) = &self.pipelines[stream] {
                p.update_settings(settings);
            } else {
                let flow = self
                    .flows
                    .get(stream as u8)
                    .expect("one per stream")
                    .clone();
                let metrics = Arc::new(HostStreamMetrics::default());
                self.debug_state.lock().unwrap().streams[stream] =
                    Some((metrics.clone(), flow.clone()));
                self.pipelines[stream] = Some(Pipeline::start(pipeline::Config {
                    stream: stream as u8,
                    display: self.source(self.view[stream].display),
                    settings,
                    video: self.video[stream].clone(),
                    out: self.out.clone(),
                    flow,
                    metrics,
                    cursor: self.cursor.clone(),
                }));
            }
        }
    }

    fn source(&self, index: u8) -> capture::Source {
        #[cfg(target_os = "linux")]
        if let Some(portal) = &self.portal {
            return capture::Source::Wayland(portal.session.clone().expect("shared screen"), index);
        }
        capture::Source::Display(index)
    }

    fn enable_input(&mut self, injector: InjectorThread) {
        self.injector = Some(injector);
        #[cfg(target_os = "linux")]
        if std::env::var_os("DISPLAY").is_none_or(|v| v.is_empty()) {
            return;
        }
        let clip = ClipSync::new_syncing_current();
        self.clip_changes = Some(clip.changes());
        self.clip = Some(clip);
    }

    #[cfg(target_os = "linux")]
    async fn shared(&mut self, session: wayland::Share) -> Result<()> {
        let interactive = !self.view_only && session.devices() != 0;
        let input_missing =
            !self.view_only && session.devices() != (wayland::KEYBOARD | wayland::POINTER);
        self.displays = session.displays();
        self.presence.confirmed(self.session_id, interactive);
        if interactive {
            self.enable_input(InjectorThread::wayland(session.clone()));
            self.gamepads.confirmed();
        }
        let portal = self.portal.as_mut().expect("Wayland session");
        portal.session = Some(session);
        let view = resolve_view(&portal.view, self.displays.len(), MAX_STREAMS);
        let audio = portal.audio;
        self.apply_view(view).await;
        self.out.send(&self.displays_msg())?;
        self.out
            .send(&notice(permission_notice((false, input_missing))))?;
        if audio {
            self.subscribe_audio()?;
        }
        if interactive {
            self.offer_camera()?;
            self.offer_host_mute()?;
            self.start_mic_probe();
            self.start_gamepad_probe();
        }
        Ok(())
    }

    fn stream_displays(&self) -> Vec<DisplayInfo> {
        let ds: Vec<DisplayInfo> = self
            .view
            .iter()
            .filter_map(|v| self.displays.get(v.display as usize).cloned())
            .collect();
        if ds.is_empty() {
            vec![fallback_display()]
        } else {
            ds
        }
    }

    fn subscribe_audio(&mut self) -> Result<()> {
        let s = audio::subscribe(self.audio.clone());
        if let Some(detail) = s.failure() {
            self.out.send(&notice(Notice::AudioFailed { detail }))?;
        }
        self.sound = Some(s);
        self.debug_state.lock().unwrap().audio_enabled = true;
        Ok(())
    }

    fn offer_camera(&self) -> Result<()> {
        if camera::SUPPORTED && !self.view_only && self.injector.is_some() {
            self.out.send(&HostMsg::Camera {
                generation: 0,
                state: CameraState::Available,
            })?;
        }
        Ok(())
    }

    fn offer_host_mute(&self) -> Result<()> {
        if audio::mute::supported() {
            self.out.send(&HostMsg::HostMute {
                on: false,
                failed: false,
            })?;
        }
        Ok(())
    }

    fn start_mic_probe(&mut self) {
        if self.mic_probe.is_running() {
            return;
        }
        let session_id = self.session_id;
        self.mic_probe.start(async move {
            let started = Instant::now();
            let status = mic::probe(session_id).await;
            if started.elapsed() > Duration::from_millis(500) {
                warn!(
                    session_id,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    state = ?status.0,
                    "mic probe was slow"
                );
            }
            status
        });
    }

    fn start_gamepad_probe(&mut self) {
        if self.gamepad_probe.is_running() {
            return;
        }
        let session_id = self.session_id;
        self.gamepad_probe.start(async move {
            let started = Instant::now();
            let status = tokio::task::spawn_blocking(gamepad::probe)
                .await
                .unwrap_or_else(|_| gamepad::status());
            if started.elapsed() > Duration::from_millis(500) {
                warn!(
                    session_id,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    state = ?status.0,
                    "gamepad probe was slow"
                );
            }
            status
        });
    }

    fn start_display_probe(&mut self) {
        if self.display_probe.is_running() {
            return;
        }
        let session_id = self.session_id;
        self.display_probe.start(async move {
            let started = Instant::now();
            let res = tokio::task::spawn_blocking(|| {
                super::unlock::observe_session_state();
                let listed = capture::try_displays();
                let fill_in = if listed.as_ref().is_none_or(Vec::is_empty) {
                    None
                } else {
                    virtual_display::filling_in()
                };
                (listed, fill_in)
            })
            .await
            .unwrap_or_default();
            if started.elapsed() > Duration::from_millis(500) {
                warn!(
                    session_id,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "display probe was slow"
                );
            }
            res
        });
    }

    fn start_clip_offer(&mut self, paths: Vec<std::path::PathBuf>) {
        let session_id = self.session_id;
        self.clip_offer.start(async move {
            let started = Instant::now();
            let provider = super::clip_provider(paths).await;
            if started.elapsed() > Duration::from_secs(2) {
                warn!(
                    session_id,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "clipboard file provider was slow"
                );
            }
            provider
        });
    }
}

impl Platform for Desktop {
    type Event = Tick;

    fn acks(&self) -> Arc<dyn Acks> {
        self.flows.clone()
    }

    fn mic(&self) -> Option<Arc<dyn MicSink>> {
        if mic::supported() {
            Some(self.mic.input.clone())
        } else {
            None
        }
    }

    async fn start(&mut self, start: Start) -> Result<()> {
        super::unlock::observe_session_state();
        self._awake = Some(power::keep_awake());
        self.privacy_at_start = start.privacy;
        self.virtual_at_start = start.virtual_display;
        self.wake_deferred =
            !self.view_only && cfg!(windows) && self.screens.defer_wake(start.privacy);
        if !self.wake_deferred {
            power::wake_display();
        }
        let (mut displays, codecs) = tokio::task::spawn_blocking(|| {
            (capture::displays(), super::encoder::available_codecs())
        })
        .await
        .unwrap_or_default();
        if displays.is_empty() && self.screens.can_fill_in() {
            info!(
                session_id = self.session_id,
                "no displays, waiting for the virtual display"
            );
            displays = wait_for_displays(virtual_display::APPEAR_WAIT, &self.screens).await;
            if displays.is_empty() {
                warn!(
                    session_id = self.session_id,
                    "no display appeared before the initial wait timed out"
                );
            }
        } else if displays.is_empty() && cfg!(target_os = "macos") {
            info!(
                session_id = self.session_id,
                "no displays, waiting for the display to wake up"
            );
            displays = wait_for_displays(WAKE_WAIT, &self.screens).await;
        }
        self.displays = displays;
        let view = resolve_view(&start.view, self.displays.len(), MAX_STREAMS);
        let (hostname, os) = crate::sysinfo::host_identity();
        info!(
            session_id = self.session_id,
            displays = self.displays.len(),
            ?view,
            "desktop session starting"
        );
        self.out.send(&HostMsg::Hello(HostHello {
            hostname,
            os,
            version: config::VERSION.to_string(),
            displays: self.displays.clone(),
            codecs,
            platform: PLATFORM,
            touch: false,
            actions: Vec::new(),
            shown: view.iter().map(|v| v.display).collect(),
            streams: MAX_STREAMS,
        }))?;
        self.settings = start.settings;
        #[cfg(target_os = "linux")]
        if wayland::active() {
            self.portal = Some(wayland::Portal::new(
                start.view,
                start.audio,
                self.view_only,
            ));
            self.out
                .send(&notice(permission_notice((true, !self.view_only))))?;
            return Ok(());
        }
        if !self.view_only {
            self.enable_input(InjectorThread::new());
        }
        if self.displays.is_empty() {
            self.out.send(&notice(Notice::NoDisplays))?;
        }
        self.missing = self.missing_permissions();
        if self.missing != (false, false) {
            self.out.send(&notice(permission_notice(self.missing)))?;
        }
        self.apply_view(view).await;
        if start.audio {
            self.subscribe_audio()?;
        }
        if self.view_only {
            return Ok(());
        }
        self.offer_camera()?;
        self.offer_host_mute()?;
        self.send_virtual_display().await?;
        self.start_mic_probe();
        self.start_gamepad_probe();
        Ok(())
    }

    fn confirmed(&mut self) {
        if !self.view_only && self.identity.as_ref().is_some_and(|(_,_,a)| a.mode == airhand_proto::handshake::SessionMode::Desktop)
            && let Some(files) = &self.files
            && let Some(disk) = super::disk::mount(true)
        {
            files.mount_disk(disk, true);
        }
        #[cfg(target_os = "linux")]
        let controller = self.identity.as_ref().map(|(_, _, a)| a.key);
        if let Some((gate, ip, admitted)) = self.identity.take() {
            gate.admitted(self.session_id, ip, &admitted);
        }
        #[cfg(target_os = "linux")]
        if let Some(portal) = &mut self.portal {
            portal.confirmed(controller);
            return;
        }
        if self.view_only {
            self.presence.confirmed(self.session_id, false);
        } else {
            self.screens
                .confirm_desktop(&self.presence, self.virtual_at_start, self.privacy_at_start);
            if self.wake_deferred
                && self.screens.privacy().is_some_and(|p| {
                    matches!(p.state, PrivacyState::Off | PrivacyState::NotAllowed)
                })
            {
                power::wake_display();
            }
            self.privacy_changes.mark_changed();
            self.gamepads.confirmed();
            #[cfg(windows)]
            if let Some(injector) = &mut self.injector {
                injector.prepare();
            }
        }
        let _ = self.sync_annotations(true);
        #[cfg(target_os = "macos")]
        {
            self._wifi = Some(crate::awdl::session());
        }
    }

    async fn request(&mut self, req: Request) -> Result<()> {
        #[cfg(target_os = "linux")]
        if let Some(portal) = &mut self.portal
            && portal.session.is_none()
        {
            match req {
                Request::Settings(s) => self.settings = s,
                Request::View(view) => portal.view = view,
                Request::Audio(audio) => portal.audio = audio,
                Request::ClipboardFiles(offer) => offer.ready(),
                _ => {}
            }
            return Ok(());
        }
        match req {
            Request::Input(_) | Request::Mic(_) | Request::HostMute(_) if self.injector.is_none() => {}
            Request::Camera(_) | Request::CameraFrame { .. }
                if self.injector.is_none() || self.view_only => {}
            Request::Camera(0) => self.camera = None,
            Request::Camera(generation) => {
                if self.camera.is_none() {
                    match camera::Camera::webcam(generation) {
                        Ok(device) => self.camera = Some(device),
                        Err(state) => self.out.send(&HostMsg::Camera { generation, state })?,
                    }
                }
            }
            Request::CameraFrame { generation, jpeg } => {
                if let Some(device) = &self.camera
                    && generation == device.generation
                {
                    device.push(jpeg);
                }
            }
            Request::Annotate { generation, action } => {
                self.sync_annotations(false)?;
                self.annotations.apply(generation, action, &self.displays, &self.view);
            }
            Request::Input(mut events) => {
                if gamepad::involves_gamepads(&events) {
                    self.gamepads.handle(&events);
                    events.retain(|e| {
                        !matches!(
                            e,
                            InputEvent::Gamepad { .. } | InputEvent::GamepadRemoved { .. }
                        )
                    });
                }
                if !events.is_empty() && self.injector.is_some() {
                    let displays = self.stream_displays();
                    if !self.first_input_logged {
                        self.first_input_logged = true;
                        #[cfg(windows)]
                        info!(
                            session_id = self.session_id,
                            displays = displays.len(),
                            desktop = ?super::desktop::current_name(),
                            secure = super::desktop::input_is_secure(),
                            agent = crate::winsvc::is_agent(),
                            "first remote input batch received"
                        );
                        #[cfg(not(windows))]
                        info!(
                            session_id = self.session_id,
                            displays = displays.len(),
                            "first remote input batch received"
                        );
                    }
                    if let Some(injector) = &mut self.injector {
                        injector.handle(events, &displays);
                    }
                }
            }
            Request::Settings(s) => {
                self.settings = s;
                self.sync_video().await;
            }
            Request::Keyframe(Some((stream, after))) => {
                if let Some(Some(p)) = self.pipelines.get(stream as usize) {
                    p.request_keyframe(Some(after));
                }
            }
            Request::Keyframe(None) => {
                for p in self.pipelines.iter().flatten() {
                    p.request_keyframe(None);
                }
            }
            Request::View(view) => {
                let view = resolve_view(&view, self.displays.len(), MAX_STREAMS);
                if view != self.view && self.apply_view(view).await {
                    self.out.send(&self.displays_msg())?;
                    self.sync_annotations(true)?;
                }
            }
            Request::Clipboard(text) => {
                if crate::client_settings::allow_clipboard_sync()
                    && let Some(clip) = &mut self.clip
                {
                    clip.apply(text);
                }
            }
            Request::ClipboardFiles(offer) => {
                if crate::client_settings::allow_clipboard_sync()
                    && let Some(clip) = &mut self.clip
                {
                    clip.apply_files(offer);
                } else {
                    offer.ready();
                }
            }
            Request::Audio(enabled) => {
                if !enabled {
                    self.sound = None;
                    self.debug_state.lock().unwrap().audio_enabled = false;
                } else if self.sound.is_none() {
                    self.subscribe_audio()?;
                }
            }
            Request::HostMute(on) => {
                if !audio::mute::supported() {
                    return Ok(());
                }
                if !on {
                    self.host_mute = None;
                    self.offer_host_mute()?;
                } else if self.host_mute.is_none() {
                    match audio::mute::Lease::acquire() {
                        Ok(lease) => self.host_mute = Some(lease),
                        Err(e) => {
                            warn!("can't start muting the audio output: {e:#}");
                            self.out.send(&HostMsg::HostMute {
                                on: false,
                                failed: true,
                            })?;
                        }
                    }
                }
            }
            Request::Privacy(on) => {
                self.presence.confirmed(self.session_id, true);
                self.privacy_at_start = false;
                self.screens.set_privacy(on);
                // A lease can change without a change to the shared physical state.
                self.privacy_sent = None;
                self.send_privacy()?;
                self.sync_annotations(false)?;
            }
            Request::VirtualDisplay { on, width, height, scale, position } => {
                self.presence.confirmed(self.session_id, true);
                if !on {
                    self.auto_switched_virtual = None;
                }
                self.virtual_sent = None;
                self.screens.set_virtual_display(on, width, height, scale, position);
            }
            Request::Terminal(_) | Request::Application(_) | Request::ResizeApplication { .. } => {}
            Request::Mic(enabled) => {
                self.mic.wanted = enabled;
                if enabled && self.mic.lease.is_none() {
                    self.open_mic()?;
                    if self.mic.lease.is_some() {
                        self.mic_probe.cancel();
                    }
                } else if !enabled {
                    self.mic.lease = None;
                    self.start_mic_probe();
                }
            }
            Request::UnlockPin(pin) => {
                let pin = super::unlock::PinBuf::new(pin);
                self.presence.confirmed(self.session_id, true);
                let out = self.out.clone();
                let mut privacy_rx = self.screens.privacy_changes();
                let wait_privacy = self.privacy_at_start
                    || self.wake_deferred
                    || virtual_display::on_start()
                    || privacy_rx.borrow_and_update().state
                        == airhand_proto::session::PrivacyState::Starting;
                tokio::spawn(async move {
                    if wait_privacy {
                        if privacy_rx.borrow_and_update().state
                            == airhand_proto::session::PrivacyState::Off
                        {
                            let _ = tokio::time::timeout(
                                Duration::from_millis(500),
                                privacy_rx.changed(),
                            )
                            .await;
                        }
                        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
                        while privacy_rx.borrow_and_update().state
                            == airhand_proto::session::PrivacyState::Starting
                        {
                            let Some(rem) =
                                deadline.checked_duration_since(tokio::time::Instant::now())
                            else {
                                break;
                            };
                            if tokio::time::timeout(rem, privacy_rx.changed())
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        if matches!(
                            privacy_rx.borrow().state,
                            airhand_proto::session::PrivacyState::On
                                | airhand_proto::session::PrivacyState::ScreenOnly
                        ) {
                            tokio::time::sleep(Duration::from_millis(300)).await;
                        }
                    }
                    let dark = cfg!(windows)
                        && matches!(
                            privacy_rx.borrow().state,
                            airhand_proto::session::PrivacyState::On
                                | airhand_proto::session::PrivacyState::ScreenOnly
                        );
                    let outcome = super::unlock::trigger(pin, dark).await;
                    let _ = out.send(&HostMsg::Unlock {
                        state: outcome.state,
                        detail: outcome.detail,
                    });
                });
            }
        }
        Ok(())
    }

    async fn next_event(&mut self) -> Tick {
        let portal = async {
            #[cfg(target_os = "linux")]
            if let Some(portal) = &mut self.portal {
                return Tick::Portal(portal.next().await);
            }
            std::future::pending().await
        };
        tokio::select! {
            _ = self.clip_tick.tick(), if self.clip.is_some() => Tick::Clipboard,
            Ok(()) = clip_changed(&mut self.clip_changes) => Tick::Clipboard,
            Ok(provider) = self.clip_offer.next() => Tick::ClipFilesReady(provider),
            failure = audio_failure(&mut self.sound) => Tick::Audio(failure),
            muted = audio::mute::Lease::changed(&mut self.host_mute) => Tick::HostMute(muted),
            _ = self.permission_tick.tick() => Tick::Permissions,
            _ = self.display_tick.tick() => Tick::Displays,
            Ok((now, fill_in)) = self.display_probe.next() => Tick::DisplaysProbed(now, fill_in),
            event = portal => event,
            state = camera::changed(&mut self.camera) => Tick::Camera(state),
            status = mic_changed(&mut self.mic.lease) => Tick::Mic(status),
            _ = self.mic.owner.changed(), if self.injector.is_some() && self.mic.waiting() => Tick::MicCheck,
            _ = self.mic.tick.tick(), if self.injector.is_some() && self.mic.missing() => Tick::MicCheck,
            Ok(status) = self.mic_probe.next() => Tick::MicProbed(status),
            _ = self.privacy_changes.changed(), if !self.view_only && self.identity.is_none() => Tick::Privacy,
            _ = self.virtual_changes.changed(), if !self.view_only => Tick::VirtualDisplay,
            _ = self.display_changes.changed() => Tick::Displays,
            () = awdl_due(&mut self.awdl_tick) => Tick::Awdl,
            Ok(()) = self.gamepad_changes.changed(), if self.injector.is_some() => Tick::Gamepad,
            _ = self.gamepad_tick.tick(), if self.injector.is_some() && self.gamepad_sent.as_ref().is_some_and(gamepad::missing) => {
                Tick::GamepadCheck
            }
            Ok(status) = self.gamepad_probe.next() => Tick::GamepadProbed(status),
        }
    }

    async fn event(&mut self, tick: Tick) -> Result<Option<ByeReason>> {
        let session_id = self.session_id;
        match tick {
            #[cfg(target_os = "linux")]
            Tick::Portal(event) => match event {
                wayland::Event::Layout(desktop) => {
                    let view = follow_view(&self.displays, &self.view, &desktop.displays, None);
                    self.apply_view(Vec::new()).await;
                    self.displays = desktop.displays.clone();
                    self.portal.as_mut().unwrap().session = Some(wayland::Share::Wlr(desktop));
                    self.apply_view(view).await;
                    self.out.send(&self.displays_msg())?;
                }
                wayland::Event::Started(session) => self.shared(session).await?,
                wayland::Event::Closed => return Ok(Some(ByeReason::Kicked)),
                wayland::Event::Failed => {
                    self._awake = None;
                    self.out
                        .send(&notice(permission_notice((false, false))))?;
                    self.out.send(&notice(Notice::Wayland))?;
                }
            },
            Tick::Clipboard => {
                let Some(clip) = &mut self.clip else {
                    return Ok(None);
                };
                if !crate::client_settings::allow_clipboard_sync() {
                    self.clip_offer.cancel();
                    clip.skip_current();
                    if let Some(f) = &self.files {
                        f.remote_cleared();
                    }
                    return Ok(None);
                }
                match clip.poll() {
                    Some(Clip::Text(text)) => {
                        self.clip_offer.cancel();
                        if let Some(f) = &self.files {
                            f.withdraw();
                        }
                        if let Err(e) = self.out.send(&HostMsg::Clipboard { text }) {
                            warn!(session_id, "dropped a clipboard update: {e:#}");
                        }
                    }
                    Some(Clip::Image { png, .. }) => {
                        self.clip_offer.cancel();
                        if let Some(f) = &self.files {
                            f.offer_image(png);
                        }
                    }
                    Some(Clip::Files(paths)) => {
                        if self.files.is_some() {
                            self.start_clip_offer(paths);
                        }
                    }
                    None => {}
                }
            }
            Tick::ClipFilesReady(provider) => {
                if !self.view_only
                    && crate::client_settings::allow_clipboard_sync()
                    && let Some(f) = &self.files
                    && let Some(provider) = provider
                {
                    f.offer(provider);
                }
            }
            Tick::Audio(failure) => {
                self.out.send(&notice(match failure {
                    Some(detail) => Notice::AudioFailed { detail },
                    None => Notice::AudioRecovered,
                }))?;
            }
            Tick::HostMute(muted) => {
                self.out.send(&HostMsg::HostMute {
                    on: true,
                    failed: !muted,
                })?;
            }
            Tick::Permissions => {
                let now = self.missing_permissions();
                if now != self.missing {
                    info!(
                        session_id,
                        screen = !now.0,
                        input = !now.1,
                        "permissions changed"
                    );
                    self.missing = now;
                    self.out.send(&notice(permission_notice(now)))?;
                }
            }
            Tick::Displays => {
                #[cfg(target_os = "linux")]
                if let Some(portal) = &self.portal {
                    if let Some(wayland::Share::Portal(session)) = &portal.session {
                        let now = session.displays();
                        if !now.is_empty() && now != self.displays {
                            let next = follow_view(&self.displays, &self.view, &now, None);
                            info!(session_id, ?now, view = ?next, "displays changed");
                            self.displays = now;
                            self.apply_view(next).await;
                            self.out.send(&self.displays_msg())?;
                        }
                    }
                    return Ok(None);
                }
                self.sync_annotations(false)?;
                self.start_display_probe();
            }
            Tick::DisplaysProbed(listed, fill_in) => {
                self.screens
                    .report_displays(listed.as_deref(), fill_in.as_deref());
                let now = listed.unwrap_or_default();
                if !now.is_empty() && now != self.displays {
                    let next = follow_view(&self.displays, &self.view, &now, fill_in.as_deref());
                    info!(session_id, ?now, view = ?next, "displays changed");
                    self.displays = now;
                    self.apply_view(next).await;
                    self.sync_annotations(true)?;
                    self.out.send(&self.displays_msg())?;
                }
                if !self.view_only {
                    self.send_virtual_display().await?;
                }
            }
            Tick::Camera(state) => {
                if let Some(camera) = &self.camera {
                    self.out.send(&HostMsg::Camera {
                        generation: camera.generation,
                        state,
                    })?;
                }
                if !matches!(state, CameraState::Ready | CameraState::Streaming) {
                    self.camera = None;
                }
            }
            Tick::Mic(status) => self.send_mic(status)?,
            Tick::Privacy => {
                self.send_privacy()?;
                self.sync_annotations(false)?;
            }
            Tick::VirtualDisplay => self.send_virtual_display().await?,
            Tick::Gamepad => {
                let status = self.gamepad_changes.borrow_and_update().clone();
                self.send_gamepad(status)?;
            }
            Tick::GamepadCheck => {
                self.start_gamepad_probe();
            }
            Tick::GamepadProbed(status) => {
                self.send_gamepad(status)?;
            }
            Tick::Awdl => {
                let active = tokio::task::spawn_blocking(super::awdl_hint)
                    .await
                    .unwrap_or(false);
                self.debug_state.lock().unwrap().awdl_active = Some(active);
                if active != self.awdl_told {
                    info!(session_id, active, "Wi-Fi shared with AWDL");
                    self.awdl_told = active;
                    self.out.send(&notice(Notice::Awdl { active }))?;
                }
            }
            Tick::MicCheck => {
                if self.mic.wanted {
                    self.open_mic()?;
                    if self.mic.lease.is_some() {
                        self.mic_probe.cancel();
                    }
                } else {
                    self.start_mic_probe();
                }
            }
            Tick::MicProbed(status) => {
                if self.mic.lease.is_none() {
                    self.send_mic(status)?;
                }
            }
        }
        Ok(None)
    }

    fn video_stalled(&self) -> bool {
        self.pipelines
            .iter()
            .enumerate()
            .filter(|(_, p)| p.is_some())
            .any(|(stream, _)| {
                self.flows
                    .get(stream as u8)
                    .is_some_and(|f| f.ack_stalled())
            })
    }

    fn debug_source(&self) -> Option<Arc<dyn HostPlatformDebug>> {
        Some(Arc::new(DesktopDebugSource(self.debug_state.clone())))
    }

    async fn stop(mut self) {
        self.camera = None;
        self.annotations = Default::default();
        if let Some(mut injector) = self.injector {
            injector.cancel();
        }
        #[cfg(target_os = "linux")]
        {
            self.portal = None;
        }
        self.clip_offer.cancel();
        self.display_probe.cancel();
        self.mic_probe.cancel();
        self.gamepad_probe.cancel();
        for p in self.pipelines.iter_mut().filter_map(Option::take) {
            p.stop().await;
        }
        {
            let mut st = self.debug_state.lock().unwrap();
            st.streams.fill(None);
            st.audio_enabled = false;
            st.mic_active = false;
        }
        self.sound = None;
        self.mic.lease = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(index: u8, name: &str, x: i32, w: u32, h: u32) -> DisplayInfo {
        DisplayInfo {
            index,
            name: name.into(),
            x,
            y: 0,
            width: w,
            height: h,
            primary: index == 0,
        }
    }

    fn view(displays: &[u8]) -> Vec<StreamView> {
        displays.iter().copied().map(StreamView::display).collect()
    }

    #[test]
    fn follows_the_displays_being_shown() {
        let old = [
            d(0, "DISPLAY1", 0, 1920, 1080),
            d(1, "DISPLAY2", 1920, 1920, 1080),
        ];
        let rotated = [
            d(0, "DISPLAY1", 0, 1920, 1080),
            d(1, "DISPLAY2", 1920, 1080, 1920),
        ];
        assert_eq!(follow_view(&old, &view(&[1]), &rotated, None), view(&[1]));
        let plugged = [
            d(0, "DISPLAY1", 0, 1920, 1080),
            d(1, "DISPLAY3", 1920, 1280, 1024),
            d(2, "DISPLAY2", 3200, 1920, 1080),
        ];
        assert_eq!(follow_view(&old, &view(&[1]), &plugged, None), view(&[2]));
        assert_eq!(
            follow_view(&old, &view(&[0, 1]), &plugged, None),
            view(&[0, 2])
        );
        let sized = [
            StreamView::display(0),
            StreamView {
                display: 1,
                max_short: 720,
            },
        ];
        assert_eq!(
            follow_view(&old, &sized, &plugged, None),
            [
                StreamView::display(0),
                StreamView {
                    display: 2,
                    max_short: 720
                }
            ]
        );
        assert_eq!(follow_view(&old, &view(&[1]), &old[..1], None), view(&[0]));
        assert_eq!(
            follow_view(&old, &view(&[1, 0]), &old[..1], None),
            view(&[0])
        );
        assert_eq!(follow_view(&old, &view(&[7]), &old, None), view(&[0]));
    }

    #[test]
    fn leaves_the_fill_in_display_when_a_monitor_is_back() {
        let filling = [d(0, "DISPLAY19", 0, 3840, 2160)];
        let back = [
            d(0, "DISPLAY1", 0, 3840, 2160),
            d(1, "DISPLAY19", 3840, 1920, 1080),
        ];
        assert_eq!(
            follow_view(&filling, &view(&[0]), &back, Some("DISPLAY19")),
            view(&[0])
        );
        let back_behind = [
            d(0, "DISPLAY19", 0, 1920, 1080),
            d(1, "DISPLAY1", 1920, 3840, 2160),
        ];
        assert_eq!(
            follow_view(&filling, &view(&[0]), &back_behind, Some("DISPLAY19")),
            view(&[1])
        );
        assert_eq!(follow_view(&filling, &view(&[0]), &back, None), view(&[1]));
        let resized = [d(0, "DISPLAY19", 0, 1920, 1080)];
        assert_eq!(
            follow_view(&filling, &view(&[0]), &resized, Some("DISPLAY19")),
            view(&[0])
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn waiting_for_wayland_only_keeps_viewing_preferences() {
        let (out, _control, _bulk) = airhand_link::host::queue::channel();
        let senders = Senders {
            out,
            video: (0..MAX_STREAMS).map(|_| mpsc::channel(1).0).collect(),
            audio: mpsc::channel(1).0,
            files: None,
        };
        let mut desktop = Desktop::new(42, senders, ending::Slot::default(), [0; 32], false);
        desktop.portal = Some(wayland::Portal::new(Vec::new(), false, false));

        let wanted_view = vec![StreamView::display(1)];
        let wanted_settings = QualitySettings {
            fps: 60,
            ..Default::default()
        };
        desktop
            .request(Request::Settings(wanted_settings.clone()))
            .await
            .unwrap();
        desktop
            .request(Request::View(wanted_view.clone()))
            .await
            .unwrap();
        desktop.request(Request::Audio(true)).await.unwrap();
        desktop
            .request(Request::Input(vec![InputEvent::ReleaseAll]))
            .await
            .unwrap();

        let portal = desktop.portal.as_ref().unwrap();
        assert_eq!(portal.view, wanted_view);
        assert!(portal.audio);
        assert_eq!(desktop.settings, wanted_settings);
        assert!(desktop.injector.is_none());
    }
}
