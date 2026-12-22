//! 被控端的一个会话：协议层的事都在这里（[`serve`]），各平台只实现 [`Platform`]（采集、编码、注入输入）。
//!
//! 桌面版和 Android 以前各写一份会话循环，Pong、失联检测、踢人时发 Bye、画质设置各有一份，
//! 慢慢就会不一样。现在它们只在这里：
//!
//! ```text
//! 端到端握手（配对过的、输对了配对码的）→ start：Hello、画面…… ─ 控制端确认了 → confirmed：显示它
//! ```
//!
//! * 会话不等控制端的确认就开始（省一个往返，编码器的初始化也和它重叠），确认了才显示它
//!   （[`Platform::confirmed`]）；[`CONFIRM_TIMEOUT`] 等不到确认就结束（见 `airhand_proto::handshake` 的"确认"）；
//! * 一直回应 Ping，[`PEER_TIMEOUT`] 收不到控制端的任何消息算失联。Ping 和画面确认（控制数据报）在读任务里
//!   就处理了（确认交给 [`Platform::acks`]），不等这里：这里可能正等着平台重建编码管线（见 [`super::HostStreams`]）；
//! * 本机用户断开所有控制端（[`Incoming::kick`]）时发 [`HostMsg::Bye`]，然后结束；
//! * 控制端的请求在会话的读任务里就换成了 [`Request`]（见 [`super::HostStreams`]）交给平台：画质设置做过范围校验，
//!   过时的输入已经换成了"释放所有按键"，对方版本新增的输入事件已经去掉了；
//! * 控制端麦克风的声音包和画面确认一样在读任务里就交给平台（[`Platform::mic`]），放不放进虚拟麦克风由平台决定
//!   （控制端打开了麦克风、[`Request::Mic`]，才放；会话开始之前的请求不会到平台）；
//! * 终端会话（`airhand_proto::terminal`）的终端也在这里管（[`super::terminal`]），平台只给开伪终端的办法
//!   （[`Platform::terminals`]）。终端会话和桌面会话的平台部分很不一样，可以是两个类型（[`Either`]）。
//!
//! 协议加了新的控制端消息，读任务里的 `match` 编译不过：在那里决定它是什么 [`Request`]（或者协议层自己处理），
//! 各平台跟着实现，不会一边做了、一边忘了。

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use airhand_proto::handshake::SessionMode;
use airhand_proto::session::{ByeReason, HostMsg, InputEvent, QualitySettings, StreamView};
use anyhow::{Result, bail};
use bytes::Bytes;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tracing::{info, warn};

use super::queue::Outbox;
use super::streams::{Admitted, ControllerReceiver, HostStreams, Writer};
use super::terminal::{SessionTerms, TermHost};
use airhand_proto::terminal::TermRequest;

pub trait Acks: Send + Sync + 'static {
    fn ack(&self, stream: u8, seq: u32, arrived: u64);

    fn path_changed(&self, lost: bool) {
        let _ = lost;
    }

    fn lost(&self, stream: u8, decoded: u32) -> bool {
        let _ = (stream, decoded);
        false
    }

    fn feedback(&self, stream: u8, fb: airhand_proto::session::VideoReport) {
        let _ = (stream, fb);
    }
}

pub struct Flows(Vec<Arc<crate::flow::Flow>>);

impl Default for Flows {
    fn default() -> Self {
        Self(
            (0..airhand_proto::MAX_STREAMS)
                .map(|_| Arc::default())
                .collect(),
        )
    }
}

impl Flows {
    pub fn get(&self, stream: u8) -> Option<&Arc<crate::flow::Flow>> {
        self.0.get(stream as usize)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Arc<crate::flow::Flow>> {
        self.0.iter()
    }
}

impl Acks for Flows {
    fn ack(&self, stream: u8, seq: u32, arrived: u64) {
        if let Some(f) = self.get(stream) {
            f.ack(seq, Some(arrived));
        }
    }

    fn path_changed(&self, lost: bool) {
        for f in self.iter() {
            f.path_changed(lost);
        }
    }

    fn lost(&self, stream: u8, decoded: u32) -> bool {
        self.get(stream).is_some_and(|f| f.lost(decoded))
    }

    fn feedback(&self, stream: u8, fb: airhand_proto::session::VideoReport) {
        if let Some(f) = self.get(stream) {
            f.feedback(fb);
        }
    }
}

pub trait MicSink: Send + Sync + 'static {
    fn packet(&self, packet: Vec<u8>);
}

use super::{Admission, Gate, Incoming};

pub const PEER_TIMEOUT: Duration = Duration::from_secs(30);
pub const CONFIRM_TIMEOUT: Duration = crate::secure::STEP_TIMEOUT;
const WATCHDOG: Duration = Duration::from_secs(5);

#[derive(Clone, PartialEq)]
pub enum Request {
    Input(Vec<InputEvent>),
    Settings(QualitySettings),
    Keyframe(Option<(u8, u32)>),
    View(Vec<StreamView>),
    /// 应用会话：选择窗口，或返回窗口列表。
    Application(Option<u32>),
    ResizeApplication { id:u32, size:[u32;2] },
    Clipboard(String),
    ClipboardFiles(crate::files::RemoteOffer),
    Audio(bool),
    /// 控制端的摄像头：0 拔掉，非零是这次插入的代号。
    Camera(u32),
    CameraFrame {
        generation: u32,
        jpeg: bytes::Bytes,
    },
    /// 让被控端的默认输出静音，不改变声音订阅
    HostMute(bool),
    Annotate { generation: u32, action: airhand_proto::session::Annotation },
    Mic(bool),
    Privacy(bool),
    VirtualDisplay {
        on: bool,
        width: u32,
        height: u32,
        scale: Option<u16>,
        position: Option<u8>,
    },
    Terminal(TermRequest),
    UnlockPin(String),
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Input(v) => f.debug_tuple("Input").field(v).finish(),
            Self::Settings(v) => f.debug_tuple("Settings").field(v).finish(),
            Self::Keyframe(v) => f.debug_tuple("Keyframe").field(v).finish(),
            Self::View(v) => f.debug_tuple("View").field(v).finish(),
            Self::Application(v) => f.debug_tuple("Application").field(v).finish(),
            Self::ResizeApplication{id,size} => f.debug_tuple("ResizeApplication").field(id).field(size).finish(),
            Self::Clipboard(v) => f.debug_tuple("Clipboard").field(v).finish(),
            Self::ClipboardFiles(v) => f.debug_tuple("ClipboardFiles").field(v).finish(),
            Self::Audio(v) => f.debug_tuple("Audio").field(v).finish(),
            Self::Camera(_) | Self::CameraFrame { .. } => f.write_str("Camera"),
            Self::Annotate { generation, .. } => f.debug_tuple("Annotate").field(generation).finish(),
            Self::HostMute(v) => f.debug_tuple("HostMute").field(v).finish(),
            Self::Mic(v) => f.debug_tuple("Mic").field(v).finish(),
            Self::Privacy(v) => f.debug_tuple("Privacy").field(v).finish(),
            Self::VirtualDisplay { on, width, height, .. } => f
                .debug_struct("VirtualDisplay")
                .field("on", on)
                .field("width", width)
                .field("height", height)
                .finish(),
            Self::Terminal(v) => f.debug_tuple("Terminal").field(v).finish(),
            Self::UnlockPin(_) => f.write_str("UnlockPin([REDACTED])"),
        }
    }
}

impl Request {
    /// 仅观看只放行音视频请求。新加的操作默认不允许。
    fn allowed_for_viewer(&self) -> bool {
        matches!(
            self,
            Self::Settings(_) | Self::Keyframe(_) | Self::View(_) | Self::Audio(_)
        )
    }
}

pub fn resolve_view(view: &[StreamView], displays: usize, max: u8) -> Vec<StreamView> {
    let mut out: Vec<StreamView> = Vec::with_capacity(view.len());
    let max = max.clamp(1, airhand_proto::MAX_STREAMS) as usize;
    for v in view {
        if out.len() == max {
            break;
        }
        if (v.display as usize) < displays && !out.iter().any(|o| o.display == v.display) {
            out.push(*v);
        }
    }
    if out.is_empty() && displays > 0 {
        out.push(StreamView::display(0));
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct Start {
    pub settings: QualitySettings,
    pub audio: bool,
    pub view: Vec<StreamView>,
    pub privacy: bool,
    pub virtual_display: Option<airhand_proto::session::VirtualDisplayConfig>,
}

pub struct Senders {
    pub out: Outbox,
    pub video: Vec<mpsc::Sender<Bytes>>,
    pub audio: mpsc::Sender<Bytes>,
    pub files: Option<crate::files::Files>,
}

pub trait Platform: Send {
    type Event: Send;

    fn confirmed(&mut self) {}

    fn acks(&self) -> Arc<dyn Acks>;

    fn mic(&self) -> Option<Arc<dyn MicSink>> {
        None
    }

    fn start(&mut self, start: Start) -> impl Future<Output = Result<()>> + Send;

    fn request(&mut self, req: Request) -> impl Future<Output = Result<()>> + Send;

    fn next_event(&mut self) -> impl Future<Output = Self::Event> + Send;

    fn event(&mut self, event: Self::Event) -> impl Future<Output = Result<Option<ByeReason>>> + Send;

    fn video_stalled(&self) -> bool {
        false
    }

    fn terminals(&self) -> Option<Arc<TermHost>> {
        None
    }

    fn debug_source(&self) -> Option<Arc<dyn crate::debug::HostPlatformDebug>> {
        None
    }

    fn stop(self) -> impl Future<Output = ()> + Send
    where
        Self: Sized;
}

pub enum Either<A, B> {
    Left(A),
    Right(B),
}

impl<A: Platform, B: Platform> Platform for Either<A, B> {
    type Event = Either<A::Event, B::Event>;

    fn confirmed(&mut self) {
        match self {
            Either::Left(a) => a.confirmed(),
            Either::Right(b) => b.confirmed(),
        }
    }

    fn acks(&self) -> Arc<dyn Acks> {
        match self {
            Either::Left(a) => a.acks(),
            Either::Right(b) => b.acks(),
        }
    }

    fn mic(&self) -> Option<Arc<dyn MicSink>> {
        match self {
            Either::Left(a) => a.mic(),
            Either::Right(b) => b.mic(),
        }
    }

    async fn start(&mut self, start: Start) -> Result<()> {
        match self {
            Either::Left(a) => a.start(start).await,
            Either::Right(b) => b.start(start).await,
        }
    }

    async fn request(&mut self, req: Request) -> Result<()> {
        match self {
            Either::Left(a) => a.request(req).await,
            Either::Right(b) => b.request(req).await,
        }
    }

    async fn next_event(&mut self) -> Self::Event {
        match self {
            Either::Left(a) => Either::Left(a.next_event().await),
            Either::Right(b) => Either::Right(b.next_event().await),
        }
    }

    async fn event(&mut self, event: Self::Event) -> Result<Option<ByeReason>> {
        match (self, event) {
            (Either::Left(a), Either::Left(e)) => a.event(e).await,
            (Either::Right(b), Either::Right(e)) => b.event(e).await,
            _ => Ok(None),
        }
    }

    fn video_stalled(&self) -> bool {
        match self {
            Either::Left(a) => a.video_stalled(),
            Either::Right(b) => b.video_stalled(),
        }
    }

    fn terminals(&self) -> Option<Arc<TermHost>> {
        match self {
            Either::Left(a) => a.terminals(),
            Either::Right(b) => b.terminals(),
        }
    }

    fn debug_source(&self) -> Option<Arc<dyn crate::debug::HostPlatformDebug>> {
        match self {
            Either::Left(a) => a.debug_source(),
            Either::Right(b) => b.debug_source(),
        }
    }

    async fn stop(self) {
        match self {
            Either::Left(a) => a.stop().await,
            Either::Right(b) => b.stop().await,
        }
    }
}

pub async fn serve<P, F, A>(
    inc: Incoming,
    gate: &dyn Gate,
    video_queue: usize,
    audio_queue: usize,
    on_action: impl FnOnce(&Admitted, airhand_proto::handshake::DeviceAction) -> A,
    platform: F,
) -> Result<()>
where
    P: Platform,
    F: FnOnce(&Admitted, Senders) -> P,
    A: Future<Output = airhand_proto::session::DeviceActionStatus> + Send,
{
    let session_id = inc.session_id;
    let mut kick = inc.kick.clone();
    let (mut io, admitted) = match HostStreams::open(&inc, video_queue, audio_queue, gate).await {
        Ok(r) => r,
        Err(e) => {
            warn!(session_id, "controller not admitted: {e:#}");
            return Err(e);
        }
    };
    match admitted.admission {
        Admission::Known => info!(session_id, "a known controller connected"),
        Admission::SameAccount => info!(session_id, "a same-account controller connected"),
        Admission::Paired => {}
    }
    if let SessionMode::DeviceAction(action) = admitted.mode {
        // IK 的第一条消息可被重放：必须先解开本次握手的确认，再检查本机策略、断开或授权撤销状态。
        // 不启动采集、终端或输入处理，也不接收第二个操作。
        let reply = tokio::select! {
            biased;
            _ = kick.changed() => HostMsg::Bye(*kick.borrow()),
            () = tokio::time::sleep(CONFIRM_TIMEOUT) => bail!("unconfirmed device action"),
            confirmed = io.incoming.confirmation() => {
                confirmed?;
                let still_authorized = match admitted.admission {
                    Admission::Known => gate.is_known(&admitted.key),
                    Admission::SameAccount => gate.allows_same_account(),
                    Admission::Paired => false,
                };
                if kick.has_changed().unwrap_or(true)
                    || gate.incoming_policy() != crate::host::IncomingPolicy::Allow
                    || gate.view_only_policy().is_some_and(|rx| *rx.borrow())
                    || !still_authorized
                {
                    HostMsg::Bye(ByeReason::Kicked)
                } else {
                    info!(session_id, ?action, "confirmed device action");
                    HostMsg::DeviceAction(on_action(&admitted, action).await)
                }
            }
        };
        io.out.send(&reply)?;
        return io.close(session_id, Ok(())).await;
    }
    let out = io.out.clone();
    let started = io.started();
    let mut platform = platform(
        &admitted,
        Senders {
            out: io.out.clone(),
            video: io.video.clone(),
            audio: io.audio.clone(),
            files: io.files.clone(),
        },
    );
    let collector = Arc::new(super::HostSessionCollector {
        started_at: std::time::Instant::now(),
        socks5_proxy: inc.debug.socks5_proxy(),
        primary_kind: inc.debug.signaling_path_kind(),
        alt_local_addr: inc.debug.alt_local_addr(),
        tun_env: inc.debug.tun_env(),
        paths: io.paths.clone(),
        frames: io.frames.clone(),
        local_addr: io.local_addr,
        relay_node_id: io.relay_node_id.clone(),
        direct_debug: io.direct_debug.clone(),
        platform: platform.debug_source(),
    });
    let _debug_guard = inc.debug.register(session_id, collector);
    let mut terms = (admitted.mode == SessionMode::Terminal)
        .then(|| platform.terminals())
        .flatten()
        .map(|host| host.session(admitted.key, session_id, out.clone()));
    let mut confirmed = false;
    // End the whole interactive session so its file, input and audio lanes
    // cannot survive a change to the host's permissions.
    let notify_started = || started.notify_one();
    let restricted = async {
        if admitted.mode != SessionMode::ViewOnly
            && let Some(mut policy) = gate.view_only_policy()
        {
            let _ = policy.wait_for(|locked| *locked).await;
            return;
        }
        std::future::pending::<()>().await;
    };
    let result = tokio::select! {
        biased;
        _ = restricted => {
            let _ = out.send(&HostMsg::Bye(ByeReason::Kicked));
            Ok(())
        }
        result = drive(
            session_id,
            &admitted,
            &mut platform,
            &out,
            &mut io.incoming,
            &mut kick,
            &mut io.writer,
            &mut terms,
            &notify_started,
            &mut confirmed,
        ) => result,
    };
    drop(_debug_guard);
    if let Some(t) = &mut terms {
        t.suspend();
    }
    platform.stop().await;
    drop(out);
    let result = io.close(session_id, result).await;
    if let Some(t) = terms {
        t.end(confirmed && result.is_ok());
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn drive<P: Platform>(
    session_id: u64,
    admitted: &Admitted,
    platform: &mut P,
    out: &Outbox,
    incoming: &mut ControllerReceiver,
    kick: &mut watch::Receiver<ByeReason>,
    writer: &mut Writer,
    terms: &mut Option<SessionTerms>,
    started: &(dyn Fn() + Sync),
    confirmed: &mut bool,
) -> Result<()> {
    if kick.has_changed().unwrap_or(false) {
        out.send(&HostMsg::Bye(*kick.borrow_and_update()))?;
        return Ok(());
    }
    let view_only = admitted.mode == SessionMode::ViewOnly;
    let application = admitted.mode == SessionMode::Application;
    incoming.set_acks(platform.acks());
    if !view_only && !application && let Some(mic) = platform.mic() {
        incoming.set_mic(mic);
    }
    platform
        .start(Start {
            settings: admitted.settings,
            audio: !application && admitted.audio,
            view: admitted.view.clone(),
            privacy: !view_only && !application && admitted.privacy,
            virtual_display: if view_only || application {
                None
            } else {
                admitted.virtual_display
            },
        })
        .await?;
    info!(session_id, "session started");
    let mut confirm = incoming.confirmation();
    let confirm_by = Instant::now() + CONFIRM_TIMEOUT;
    let mut watchdog = tokio::time::interval(WATCHDOG);
    watchdog.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut kickable = true;

    loop {
        if kick.has_changed().unwrap_or(false) {
            out.send(&HostMsg::Bye(*kick.borrow_and_update()))?;
            return Ok(());
        }
        tokio::select! {
            c = &mut confirm, if !*confirmed => {
                if c.is_err() {
                    return Ok(());
                }
                *confirmed = true;
                info!(session_id, "the controller confirmed the handshake");
                platform.confirmed();
                started();
            }
            () = tokio::time::sleep_until(confirm_by), if !*confirmed => {
                bail!("the controller didn't confirm the handshake");
            }
            req = incoming.recv(), if *confirmed => {
                match req {
                    None => return Ok(()),
                    Some(req) if view_only && !req.allowed_for_viewer() => {}
                    Some(Request::Terminal(r)) => match terms {
                        Some(t) => t.handle(r).await,
                        None => super::terminal::unavailable(out, &r),
                    },
                    Some(req) => platform.request(req).await?,
                }
            }
            changed = kick.changed(), if kickable => {
                if changed.is_err() {
                    kickable = false;
                    continue;
                }
                let reason = *kick.borrow_and_update();
                info!(session_id, ?reason, "the local user disconnected the controller");
                out.send(&HostMsg::Bye(reason))?;
                return Ok(());
            }
            event = platform.next_event() => {
                if let Some(reason) = platform.event(event).await? {
                    out.send(&HostMsg::Bye(reason))?;
                    return Ok(());
                }
            }
            e = writer.failed() => return Err(e),
            _ = watchdog.tick() => {
                if platform.video_stalled() {
                    bail!("the controller stopped acknowledging video");
                }
                if incoming.silent_for() > PEER_TIMEOUT {
                    bail!("the controller stopped responding");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::queue::{self, LaneReceiver};
    use crate::host::streams::{Express, request};
    use crate::tasks::OwnedTask;
    use airhand_proto::framing;
    use airhand_proto::session::{
        Codec, ControllerDatagram, ControllerMsg, MAX_CLIPBOARD_TEXT, MouseButton,
    };
    use std::sync::{Arc, Mutex};
    use tokio::sync::oneshot;

    #[derive(Debug, Clone, PartialEq)]
    enum Call {
        Confirmed,
        Start(Start),
        Request(Request),
        Event(u32),
        Ack(u32, u64),
    }

    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<Call>>>);

    impl Log {
        fn push(&self, c: Call) {
            self.0.lock().unwrap().push(c);
        }
        fn take(&self) -> Vec<Call> {
            std::mem::take(&mut self.0.lock().unwrap())
        }
    }

    struct Fake {
        log: Log,
        events: mpsc::Receiver<u32>,
    }

    impl Acks for Log {
        fn ack(&self, stream: u8, seq: u32, arrived: u64) {
            assert_eq!(stream, 0);
            self.push(Call::Ack(seq, arrived));
        }
    }

    impl Platform for Fake {
        type Event = Option<u32>;
        fn acks(&self) -> Arc<dyn Acks> {
            Arc::new(self.log.clone())
        }
        fn confirmed(&mut self) {
            self.log.push(Call::Confirmed);
        }
        async fn start(&mut self, start: Start) -> Result<()> {
            self.log.push(Call::Start(start));
            Ok(())
        }
        async fn request(&mut self, req: Request) -> Result<()> {
            self.log.push(Call::Request(req));
            Ok(())
        }
        async fn next_event(&mut self) -> Option<u32> {
            self.events.recv().await
        }
        async fn event(&mut self, e: Option<u32>) -> Result<Option<ByeReason>> {
            match e {
                Some(e) => self.log.push(Call::Event(e)),
                None => return Ok(Some(ByeReason::Kicked)),
            }
            Ok(None)
        }
        async fn stop(self) {}
    }

    struct Harness {
        log: Log,
        to_host: mpsc::Sender<Request>,
        express: Express,
        pongs: Arc<Mutex<Vec<u64>>>,
        confirm: Option<oneshot::Sender<()>>,
        events: mpsc::Sender<u32>,
        kick: watch::Sender<ByeReason>,
        control: LaneReceiver,
        task: tokio::task::JoinHandle<Result<()>>,
    }

    fn admitted(admission: Admission) -> Admitted {
        Admitted {
            key: [1; 32],
            name: "ctl".into(),
            os: "test".into(),
            safety: "000-000".into(),
            admission,
            settings: QualitySettings::default(),
            audio: true,
            view: Vec::new(),
            privacy: false,
            mode: SessionMode::Desktop,
            virtual_display: None,
        }
    }

    fn session(admission: Admission) -> Harness {
        let mut h = unconfirmed(admission);
        h.confirm();
        h
    }

    fn unconfirmed(admission: Admission) -> Harness {
        with_intro(admitted(admission))
    }

    fn with_intro(intro: Admitted) -> Harness {
        let log = Log::default();
        let (to_host, control_in) = mpsc::channel(16);
        let (events_tx, events) = mpsc::channel(16);
        let (kick, mut kick_rx) = watch::channel(ByeReason::Kicked);
        let (confirm_tx, confirm_rx) = oneshot::channel();
        let (out, control, _bulk) = queue::channel();
        let pongs = Arc::new(Mutex::new(Vec::new()));
        let p = pongs.clone();
        let express = Express::new(move |t| p.lock().unwrap().push(t));
        let mut incoming =
            ControllerReceiver::new(control_in, mpsc::channel(1).1, confirm_rx, express.clone());
        let mut platform = Fake {
            log: log.clone(),
            events,
        };
        let task = tokio::spawn(async move {
            let _bulk = _bulk;
            let mut writer = Writer(OwnedTask(tokio::spawn(std::future::pending())));
            let mut confirmed = false;
            drive(
                7,
                &intro,
                &mut platform,
                &out,
                &mut incoming,
                &mut kick_rx,
                &mut writer,
                &mut None,
                &|| {},
                &mut confirmed,
            )
            .await
        });
        Harness {
            log,
            to_host,
            express,
            pongs,
            confirm: Some(confirm_tx),
            events: events_tx,
            kick,
            control,
            task,
        }
    }

    impl Harness {
        fn confirm(&mut self) {
            let _ = self.confirm.take().unwrap().send(());
        }

        async fn send(&self, m: ControllerMsg) {
            self.express.heard();
            if let Some(r) = request(m) {
                self.to_host.send(r).await.unwrap();
            }
        }

        fn datagram(&self, m: ControllerDatagram) {
            self.express.datagram(m);
        }

        async fn settle(&self) {
            for _ in 0..20 {
                tokio::task::yield_now().await;
            }
        }

        async fn received(&mut self) -> Vec<HostMsg> {
            self.settle().await;
            std::iter::from_fn(|| self.control.try_recv())
                .map(|b| framing::decode_known(&b[framing::PREFIX..]).unwrap())
                .collect()
        }
    }

    fn remove(log: &mut Vec<Call>, c: Call) {
        let i = log
            .iter()
            .position(|x| *x == c)
            .unwrap_or_else(|| panic!("{c:?} not in {log:?}"));
        log.remove(i);
    }

    fn click() -> Vec<InputEvent> {
        vec![InputEvent::MouseButton {
            button: MouseButton::Left,
            down: true,
        }]
    }

    fn fast() -> QualitySettings {
        QualitySettings {
            fps: 250,
            codec: Codec::AV1,
            ..QualitySettings::default()
        }
    }

    #[tokio::test]
    async fn a_kick_during_the_handshake_prevents_start() {
        for admission in [Admission::Known, Admission::Paired] {
            let mut h = session(admission);
            h.kick.send_replace(ByeReason::Kicked);
            assert!(matches!(
                h.received().await[..],
                [HostMsg::Bye(ByeReason::Kicked)]
            ));
            assert!(h.log.take().is_empty());
            assert!(h.task.await.unwrap().is_ok());
        }
    }

    #[tokio::test]
    async fn view_only_accepts_media_but_no_control_requests() {
        let mut h = with_intro(Admitted {
            mode: SessionMode::ViewOnly,
            privacy: true, // 即使控制端在握手里要求防窥也不执行。
            virtual_display: Some(airhand_proto::session::VirtualDisplayConfig {
                on: true,
                width: 1920,
                height: 1080,
                scale: None,
                position: None,
            }),
            ..admitted(Admission::Known)
        });
        h.confirm();
        h.settle().await;
        for msg in [
            ControllerMsg::Input {
                t: 0,
                events: click(),
            },
            ControllerMsg::Clipboard { text: "hi".into() },
            ControllerMsg::Privacy { on: true },
            ControllerMsg::HostMute { on: true },
            ControllerMsg::VirtualDisplay {
                on: true,
                width: 1920,
                height: 1080,
                scale: None,
                position: None,
            },
            ControllerMsg::Camera { generation: 1 },
            ControllerMsg::Mic { enabled: true },
            ControllerMsg::UnlockPin { pin: "1234".into() },
            ControllerMsg::View {
                streams: vec![StreamView::display(1)],
            },
            ControllerMsg::Settings(fast()),
            ControllerMsg::Audio { enabled: false },
            ControllerMsg::RequestKeyframe {
                stream: 0,
                after: 3,
            },
        ] {
            h.send(msg).await;
        }
        h.settle().await;
        assert_eq!(
            h.log.take(),
            [
                Call::Start(Start {
                    settings: QualitySettings::default(),
                    audio: true,
                    view: Vec::new(),
                    privacy: false,
                    virtual_display: None,
                }),
                Call::Confirmed,
                Call::Request(Request::View(vec![StreamView::display(1)])),
                Call::Request(Request::Settings(fast().sanitized())),
                Call::Request(Request::Audio(false)),
                Call::Request(Request::Keyframe(Some((0, 3)))),
            ]
        );
        drop(h.to_host);
        assert!(h.task.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn stopping_sharing_ends_the_session_without_waiting_for_the_controller() {
        let mut h = session(Admission::Known);
        h.settle().await;
        // 模拟平台从系统收到停止共享通知，控制端仍连着。
        drop(h.events);
        assert!(h.task.await.unwrap().is_ok());
        let frame = h.control.try_recv().unwrap();
        assert!(matches!(
            framing::decode_known(&frame[framing::PREFIX..]).unwrap(),
            HostMsg::Bye(ByeReason::Kicked)
        ));
    }

    #[tokio::test]
    async fn requests_reach_the_platform_and_pings_are_answered() {
        let mut h = session(Admission::Paired);
        h.settle().await;
        h.datagram(ControllerDatagram::Ping { t: 5 });
        h.send(ControllerMsg::Input {
            t: 0,
            events: click(),
        })
        .await;
        h.send(ControllerMsg::Input {
            t: 0,
            events: vec![],
        })
        .await;
        h.send(ControllerMsg::Settings(fast())).await;
        h.datagram(ControllerDatagram::Ack {
            seq: 3,
            arrived: 9,
            stream: 0,
        });
        h.send(ControllerMsg::Clipboard {
            text: "x".repeat(MAX_CLIPBOARD_TEXT + 1),
        })
        .await;
        h.send(ControllerMsg::Clipboard { text: "hi".into() }).await;
        h.events.send(9).await.unwrap();
        assert!(h.received().await.is_empty());
        assert_eq!(*h.pongs.lock().unwrap(), [5]);
        let mut log = h.log.take();
        for c in [Call::Confirmed, Call::Event(9), Call::Ack(3, 9)] {
            remove(&mut log, c);
        }
        assert_eq!(
            log,
            [
                Call::Start(Start {
                    settings: QualitySettings::default(),
                    audio: true,
                    view: Vec::new(),
                    privacy: false,
                    virtual_display: None,
                }),
                Call::Request(Request::Input(click())),
                Call::Request(Request::Settings(fast().sanitized())),
                Call::Request(Request::Clipboard("hi".into())),
            ]
        );
        drop(h.to_host);
        assert!((&mut h.task).await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn the_session_starts_before_the_confirmation() {
        let mut h = unconfirmed(Admission::Known);
        h.settle().await;
        assert!(matches!(h.log.take()[..], [Call::Start(_)]));
        h.confirm();
        h.settle().await;
        assert_eq!(h.log.take(), [Call::Confirmed]);
    }

    #[tokio::test(start_paused = true)]
    async fn no_confirmation_ends_the_session() {
        let h = unconfirmed(Admission::Known);
        let err = h.task.await.unwrap().unwrap_err();
        assert!(err.to_string().contains("confirm"), "{err}");
        assert!(!h.log.take().contains(&Call::Confirmed));

        let mut h = unconfirmed(Admission::Known);
        h.settle().await;
        drop(h.confirm.take());
        assert!((&mut h.task).await.unwrap().is_ok());
        assert!(!h.log.take().contains(&Call::Confirmed));
    }

    #[tokio::test]
    async fn kicked() {
        for admission in [Admission::Known, Admission::Paired] {
            let mut h = session(admission);
            h.settle().await;
            h.kick.send_replace(ByeReason::CodeChanged);
            assert!((&mut h.task).await.unwrap().is_ok());
            let got = h.received().await;
            assert!(
                matches!(got.last(), Some(HostMsg::Bye(ByeReason::CodeChanged))),
                "{got:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_controller_times_out() {
        let h = session(Admission::Known);
        let err = h.task.await.unwrap().unwrap_err();
        assert!(err.to_string().contains("stopped responding"), "{err}");
    }

    #[test]
    fn views_resolve_against_the_displays() {
        let v = |ds: &[u8]| {
            ds.iter()
                .copied()
                .map(StreamView::display)
                .collect::<Vec<_>>()
        };
        assert_eq!(resolve_view(&v(&[2, 0]), 3, 4), v(&[2, 0]));
        assert_eq!(resolve_view(&v(&[2, 7, 2, 1]), 3, 4), v(&[2, 1]));
        assert_eq!(resolve_view(&v(&[0, 1, 2]), 3, 2), v(&[0, 1]));
        assert_eq!(resolve_view(&v(&[1, 0]), 3, 0), v(&[1]));
        assert_eq!(resolve_view(&[], 3, 4), v(&[0]));
        assert_eq!(resolve_view(&v(&[9]), 3, 4), v(&[0]));
        assert_eq!(resolve_view(&v(&[0]), 0, 4), v(&[]));
        let sized = [StreamView {
            display: 1,
            max_short: 720,
        }];
        assert_eq!(resolve_view(&sized, 2, 4), sized);
    }

    #[test]
    fn flows_route_acks_by_stream() {
        let flows = Flows::default();
        let seq = flows.get(1).unwrap().sent(1000);
        assert_eq!(flows.get(1).unwrap().inflight_for_test(), 1);
        flows.ack(0, seq, 5);
        assert_eq!(flows.get(1).unwrap().inflight_for_test(), 1);
        flows.ack(1, seq, 5);
        assert_eq!(flows.get(1).unwrap().inflight_for_test(), 0);
        flows.ack(airhand_proto::MAX_STREAMS, seq, 5);
        assert!(flows.get(airhand_proto::MAX_STREAMS).is_none());
        assert!(!flows.lost(airhand_proto::MAX_STREAMS, 0));
    }

    #[test]
    fn request_unlock_pin_debug_redacts_secret() {
        let dbg = format!("{:?}", Request::UnlockPin("135790".into()));
        assert!(!dbg.contains("135790"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[tokio::test]
    async fn device_action_runs_once_only_after_confirmation_and_never_starts_a_desktop() {
        use crate::controller::{FromHost, establish};
        use crate::lanes::{Router, open_lane};
        use crate::secure::{Identity, InitiatorParams, controller_intro, initiate};
        use airhand_proto::SessionLane;
        use airhand_proto::handshake::{DeviceAction, PublicKey};

        struct Paired(Identity, PublicKey);
        impl Gate for Paired {
            fn identity(&self) -> Identity {
                self.0.clone()
            }
            fn is_known(&self, key: &PublicKey) -> bool {
                *key == self.1
            }
        }

        let me = Identity::generate();
        let gate = Paired(Identity::generate(), *me.public());
        let mut intro =
            controller_intro("phone", "Android", Default::default(), false, vec![], false);
        intro.mode = SessionMode::DeviceAction(DeviceAction::Shutdown);
        let (initiator, init) = initiate(InitiatorParams {
            code: 123456,
            me: &me,
            host_key: Some(*gate.0.public()),
            pairing: None,
            intro: &intro,
        })
        .unwrap();
        let (client, host) = crate::tests::quic_pair().await;
        let (client_router, _c) = Router::start(&client);
        let (router, _h) = Router::start(&host);
        let (kick, _) = watch::channel(ByeReason::Kicked);
        let dummy_ep =
            quinn::Endpoint::client(std::net::SocketAddr::from(([127, 0, 0, 1], 0))).unwrap();
        let incoming = |session_id| Incoming {
            conn: host.clone(),
            router: router.clone(),
            session_id,
            init: init.clone(),
            code: 123456,
            peer: airhand_proto::signal::Peer {
                name: "phone".into(),
                ip: "127.0.0.1".parse().unwrap(),
            },
            kick: kick.subscribe(),
            direct: None,
            file_limit: None,
            same_account: false,
            endpoint: dummy_ep.clone(),
            relays: Vec::new(),
            debug: crate::host::HostDebugSlot::default(),
        };
        let mut calls = Vec::new();
        let handle = |_: &Admitted, action| {
            calls.push(action);
            std::future::ready(airhand_proto::session::DeviceActionStatus::Accepted)
        };
        let desktop = |_: &Admitted, _: Senders| -> Fake { panic!("started a desktop") };
        let controller = async {
            let mut link = establish(&client_router, &client, 1, initiator)
                .await
                .unwrap();
            assert!(matches!(
                link.receiver.recv().await.unwrap(),
                FromHost::Control(HostMsg::DeviceAction(
                    airhand_proto::session::DeviceActionStatus::Accepted
                ))
            ));
        };
        let (result, ()) = tokio::join!(
            serve(incoming(1), &gate, 1, 1, handle, desktop),
            controller
        );
        result.unwrap();

        // 重放相同的握手首包，但拿不出本次的确认。不得再次执行。
        let mut stream = open_lane(&client, 2, SessionLane::Control).await.unwrap();
        stream.write_all(&framing::frame(&[0; 40])).await.unwrap();
        assert!(
            serve(
                incoming(2),
                &gate,
                1,
                1,
                |_, _| std::future::ready(airhand_proto::session::DeviceActionStatus::Accepted),
                desktop
            )
            .await
            .is_err()
        );
        assert_eq!(calls, [DeviceAction::Shutdown]);
    }
}
