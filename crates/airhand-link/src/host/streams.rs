use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use airhand_proto::datagram;
#[cfg(test)]
use airhand_proto::framing;
use airhand_proto::handshake::{PublicKey, SessionMode};
use airhand_proto::session::{
    ControllerDatagram, ControllerMsg, DirectOffer, HostDatagram, InputEvent, MAX_CLIPBOARD_TEXT,
    QualitySettings, StreamView,
};
use airhand_proto::{MAX_STREAMS, SessionLane};
use anyhow::{Result, anyhow};
use bytes::Bytes;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tracing::{debug, info, warn};

use super::Incoming;
use super::clock::InputClock;
use super::queue::{self, Outbox};
use super::session::{Acks, MicSink, Request};
use super::write::{FrameStreams, Writers, write_all};
use crate::audio::Unbundler;
use crate::direct;
use crate::files::Files;
use crate::lanes::{Via, first_stream, open_lane};
use crate::merge::Merge;
use crate::paths::{DatagramSender, Paths};
use crate::secure::{self, Admission, Gate, Opener, ResponderParams, STEP_TIMEOUT};
use crate::tasks::OwnedTask;
use crate::transport::{next_msg, open_datagram};
use airhand_proto::files::FileMsg;
use airhand_proto::session::HostMsg;

pub struct HostStreams {
    pub out: Outbox,
    pub video: Vec<mpsc::Sender<Bytes>>,
    pub audio: mpsc::Sender<Bytes>,
    pub incoming: ControllerReceiver,
    pub writer: Writer,
    reader: OwnedTask<Result<()>>,
    direct: Option<OwnedTask<()>>,
    pub files: Option<Files>,
    _files_task: Option<OwnedTask<()>>,
    _port_forward_task: Option<OwnedTask<()>>,
    started: Arc<Notify>,
    _registration: crate::lanes::Registration,
    _relay_guard: Option<crate::relay_conn::EdgeRelayGuard>,
    pub(crate) paths: Paths,
    pub(crate) frames: Vec<Arc<FrameStreams>>,
    pub(crate) direct_debug: Arc<Mutex<crate::debug::HostDirectState>>,
    pub(crate) relay_node_id: Option<String>,
    pub(crate) local_addr: Option<std::net::SocketAddr>,
}

pub struct ControllerReceiver {
    camera: watch::Receiver<Option<crate::camera::Frame>>,
    control: mpsc::Receiver<Request>,
    bulk: mpsc::Receiver<Request>,
    bulk_open: bool,
    confirm: oneshot::Receiver<()>,
    express: Express,
}

impl ControllerReceiver {
    pub(crate) fn new(
        control: mpsc::Receiver<Request>,
        bulk: mpsc::Receiver<Request>,
        confirm: oneshot::Receiver<()>,
        express: Express,
    ) -> Self {
        Self {
            camera: express.camera.subscribe(),
            control,
            bulk,
            bulk_open: true,
            confirm,
            express,
        }
    }

    pub async fn recv(&mut self) -> Option<Request> {
        loop {
            tokio::select! {
                biased;
                m = self.control.recv() => return m,
                m = self.bulk.recv(), if self.bulk_open => match m {
                    Some(m) => return Some(m),
                    None => self.bulk_open = false,
                },
                Ok(()) = self.camera.changed() => {
                    if let Some((generation, jpeg)) = self.camera.borrow_and_update().clone() {
                        return Some(Request::CameraFrame { generation, jpeg });
                    }
                }
            }
        }
    }

    pub fn confirmation(&mut self) -> oneshot::Receiver<()> {
        std::mem::replace(&mut self.confirm, oneshot::channel().1)
    }

    pub fn set_acks(&self, acks: Arc<dyn Acks>) {
        let _ = self.express.acks.set(acks);
    }

    pub fn set_mic(&self, mic: Arc<dyn MicSink>) {
        let _ = self.express.mic.set(mic);
    }

    pub fn silent_for(&self) -> Duration {
        self.express.heard.lock().unwrap().elapsed()
    }
}

#[derive(Clone)]
pub(crate) struct Express {
    pong: Arc<dyn Fn(u64) + Send + Sync>,
    acks: Arc<OnceLock<Arc<dyn Acks>>>,
    camera: watch::Sender<Option<crate::camera::Frame>>,
    mic: Arc<OnceLock<Arc<dyn MicSink>>>,
    heard: Arc<Mutex<tokio::time::Instant>>,
    frames: Vec<Arc<FrameStreams>>,
}

impl Express {
    pub(crate) fn new(pong: impl Fn(u64) + Send + Sync + 'static) -> Self {
        Self {
            pong: Arc::new(pong),
            acks: Arc::default(),
            mic: Arc::default(),
            camera: watch::Sender::new(None),
            heard: Arc::new(Mutex::new(tokio::time::Instant::now())),
            frames: Vec::new(),
        }
    }

    fn with_frames(mut self, frames: Vec<Arc<FrameStreams>>) -> Self {
        self.frames = frames;
        self
    }

    pub(crate) fn mic(&self, packet: Vec<u8>) {
        if let Some(m) = self.mic.get() {
            m.packet(packet);
        }
    }

    pub(crate) fn heard(&self) {
        *self.heard.lock().unwrap() = tokio::time::Instant::now();
    }

    pub(crate) fn datagram(&self, m: ControllerDatagram) {
        self.heard();
        match m {
            ControllerDatagram::Ping { t } => (self.pong)(t),
            ControllerDatagram::Ack { stream, .. }
            | ControllerDatagram::Lost { stream, .. }
            | ControllerDatagram::Report { stream, .. }
                if stream >= MAX_STREAMS => {}
            ControllerDatagram::Ack {
                seq,
                arrived,
                stream,
            } => {
                if let Some(acks) = self.acks.get() {
                    acks.ack(stream, seq, arrived);
                }
                if let Some(f) = self.frames.get(stream as usize) {
                    f.acked(seq);
                }
            }
            ControllerDatagram::Report { report, stream } => {
                if let Some(acks) = self.acks.get() {
                    acks.feedback(stream, report);
                }
            }
            ControllerDatagram::Lost { decoded, stream } => {
                let recover = self.acks.get().is_some_and(|a| a.lost(stream, decoded));
                if recover && let Some(f) = self.frames.get(stream as usize) {
                    let n = f.abandon(decoded);
                    debug!(
                        stream,
                        decoded,
                        abandoned = n,
                        "the controller lost a frame, recovering"
                    );
                }
            }
            ControllerDatagram::Echo { .. } => {}
        }
    }
}

fn late_input(events: Vec<InputEvent>, released: bool) -> Option<Vec<InputEvent>> {
    let removed = events
        .into_iter()
        .filter(|e| matches!(e, InputEvent::GamepadRemoved { .. }));
    let out: Vec<InputEvent> = (!released)
        .then_some(InputEvent::ReleaseAll)
        .into_iter()
        .chain(removed)
        .collect();
    (!out.is_empty()).then_some(out)
}

pub(crate) fn request(m: ControllerMsg) -> Option<Request> {
    Some(match m {
        ControllerMsg::Input { mut events, .. } => {
            events.retain(InputEvent::understood);
            if events.is_empty() {
                return None;
            }
            Request::Input(events)
        }
        ControllerMsg::Settings(s) => Request::Settings(s.sanitized()),
        ControllerMsg::RequestKeyframe { after, stream } => {
            Request::Keyframe(Some((stream, after)))
        }
        ControllerMsg::View { mut streams } => {
            streams.truncate(MAX_STREAMS as usize);
            Request::View(streams)
        }
        ControllerMsg::Clipboard { text } if text.len() > MAX_CLIPBOARD_TEXT => {
            warn!(len = text.len(), "ignoring an oversized clipboard text");
            return None;
        }
        ControllerMsg::Clipboard { text } => Request::Clipboard(text),
        ControllerMsg::Audio { enabled } => Request::Audio(enabled),
        ControllerMsg::Annotate { generation, action } => {
            if generation == 0 || !action.valid() { return None; }
            Request::Annotate { generation, action }
        }
        ControllerMsg::HostMute { on } => Request::HostMute(on),
        ControllerMsg::Mic { enabled } => Request::Mic(enabled),
        ControllerMsg::Camera { generation } => Request::Camera(generation),
        ControllerMsg::Privacy { on } => Request::Privacy(on),
        ControllerMsg::VirtualDisplay { on, width, height, scale, position } => {
            Request::VirtualDisplay { on, width, height, scale, position }
        }
        ControllerMsg::UnlockPin { pin } => {
            if airhand_proto::session::valid_unlock_pin(&pin) {
                Request::UnlockPin(pin)
            } else {
                warn!(len = pin.len(), "ignoring an invalid unlock PIN");
                return None;
            }
        }
        ControllerMsg::Terminal(Some(t)) => Request::Terminal(t),
        ControllerMsg::Application { id, size:None } => Request::Application(id),
        ControllerMsg::Application{id,size:Some(size)}=>Request::ResizeApplication{id:id?,size},
        ControllerMsg::Direct(_) | ControllerMsg::Files(_) | ControllerMsg::Terminal(None) => {
            return None;
        }
    })
}

struct HostPeer(Mutex<Option<Outbox>>);

impl crate::files::Peer for HostPeer {
    fn send(&self, msg: FileMsg) -> bool {
        let out = self.0.lock().unwrap().clone();
        out.is_some_and(|o| o.send(&HostMsg::Files(Some(msg))).is_ok())
    }

    fn close(&self) {
        self.0.lock().unwrap().take();
    }
}

pub struct Writer(pub(super) OwnedTask<Result<()>>);

impl Writer {
    pub async fn failed(&mut self) -> anyhow::Error {
        match (&mut self.0.0).await {
            Ok(Err(e)) => e.context("session writer failed"),
            r => anyhow!("session writer ended: {r:?}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Admitted {
    pub key: PublicKey,
    pub name: String,
    pub os: String,
    pub safety: String,
    pub admission: Admission,
    pub settings: QualitySettings,
    pub audio: bool,
    pub view: Vec<StreamView>,
    pub privacy: bool,
    pub mode: SessionMode,
    pub virtual_display: Option<airhand_proto::session::VirtualDisplayConfig>,
}

impl HostStreams {
    pub async fn open(
        inc: &Incoming,
        video_queue: usize,
        audio_queue: usize,
        gate: &dyn Gate,
    ) -> Result<(Self, Admitted)> {
        let session_id = inc.session_id;
        let tun_env = inc.debug.tun_env();
        let uplink = (inc.debug.signaling_path_kind() == crate::paths::PathKind::PhysicalBypass)
            .then_some(tun_env.physical.as_ref())
            .flatten();
        let relay = crate::relay_conn::select_relay_with_uplink(
            &inc.endpoint,
            &inc.conn,
            &inc.router,
            session_id,
            &inc.relays,
            uplink,
        )
        .await?;
        let conn = &relay.conn;
        let (mut inbox, registration) = relay.router.register(session_id);
        let mut send = open_lane(conn, session_id, SessionLane::Control).await?;
        let (r, control_in) = secure::respond(
            &inc.init,
            &mut send,
            first_stream(&mut inbox.control, STEP_TIMEOUT),
            ResponderParams {
                code: inc.code,
                gate,
                same_account: inc.same_account,
            },
        )
        .await?;
        let admitted = Admitted {
            key: r.secured.peer,
            name: r.intro.name.chars().take(64).collect(),
            os: r.intro.os.chars().take(64).collect(),
            safety: r.secured.safety.clone(),
            admission: r.admission,
            settings: r.intro.settings.sanitized(),
            audio: r.intro.audio,
            view: r
                .intro
                .view
                .into_iter()
                .take(MAX_STREAMS as usize)
                .collect(),
            privacy: r.intro.privacy,
            mode: r.intro.mode,
            virtual_display: r.intro.virtual_display.map(|v| v.sanitized()),
        };
        info!(
            session_id,
            admission = ?admitted.admission,
            controller = %secure::hex(&admitted.key),
            safety = %admitted.safety,
            "end-to-end session established"
        );
        let mut secured = r.secured;
        let bulk_send = open_lane(conn, session_id, SessionLane::Bulk).await?;
        let frames: Vec<Arc<FrameStreams>> =
            (0..secured.video.len()).map(|_| Arc::default()).collect();
        let (out, ctl_rx, bulk_rx) = queue::channel();
        let (sealers, mut openers): (Vec<_>, Vec<_>) = std::mem::take(&mut secured.video)
            .into_iter()
            .map(|k| (k.sealer, k.opener))
            .unzip();
        let (video_tx, video): (Vec<_>, Vec<_>) = sealers
            .into_iter()
            .zip(&frames)
            .map(|(sealer, streams)| {
                let (tx, rx) = mpsc::channel(video_queue);
                (tx, (streams.clone(), rx, sealer))
            })
            .unzip();
        let (audio_tx, audio_rx) = mpsc::channel(audio_queue);
        let paths = Paths::new(conn.clone());
        let writer = OwnedTask(tokio::spawn(write_all(Writers {
            session_id,
            paths: paths.clone(),
            control: (send, ctl_rx, r.sealer),
            bulk: (bulk_send, bulk_rx, secured.bulk.sealer),
            video,
            audio: (audio_rx, secured.audio.sealer),
        })));
        let mut control = Merge::new(SessionLane::Control, r.opener, inbox.control);
        if let Some(s) = control_in {
            control.add(s, Via::Relay)?;
        }
        let bulk = Merge::new(SessionLane::Bulk, secured.bulk.opener, inbox.bulk);
        let capacity = 4 * 1024 * 1024 / SessionLane::Control.max_frame_size();
        let (control_tx, control_rx) = mpsc::channel(capacity);
        let (bulk_tx, bulk_rx) = mpsc::channel(2);
        let (confirm_tx, confirm_rx) = oneshot::channel();
        let datagrams = DatagramSender::new(session_id, paths.clone(), secured.datagrams.sealer);
        let pong = datagrams.clone();
        let express =
            Express::new(move |t| pong.send(&HostDatagram::Pong { t })).with_frames(frames.clone());
        let incoming = ControllerReceiver::new(control_rx, bulk_rx, confirm_rx, express.clone());
        let (answers_tx, answers) = mpsc::channel(4);
        let (echoes_tx, echoes) = mpsc::channel(ECHO_QUEUE);
        let started = Arc::new(Notify::new());
        // 文件消息在读任务里直接处理，不经过平台请求的过滤。仅观看和设备操作不接入文件通道。
        let action_only = matches!(admitted.mode, SessionMode::DeviceAction(_));
        let (files, files_task) = (!action_only
            && !matches!(admitted.mode, SessionMode::ViewOnly))
        .then(|| {
            Files::start(
                session_id,
                paths.clone(),
                secured.files,
                inc.file_limit,
                HostPeer(Mutex::new(Some(out.clone()))),
                inbox.files,
            )
        })
        .unzip();
        let _port_forward_task = if action_only || matches!(admitted.mode, SessionMode::ViewOnly | SessionMode::Application) {
            None
        } else {
            Some(OwnedTask(tokio::spawn(crate::port_forward::serve_host(
                session_id,
                paths.clone(),
                inbox.port_forward,
                secured.port_forward,
            ))))
        };
        let direct_debug = Arc::new(Mutex::new(crate::debug::HostDirectState::default()));
        let route = direct::host_route();
        let relay_only = route == direct::HostRoute::RelayOnly;
        if relay_only {
            direct_debug.lock().unwrap().state = "relay_only_by_host".into();
        }
        let direct = inc.direct.as_ref().filter(|_| !action_only && !relay_only).map(|link| {
            OwnedTask(tokio::spawn(direct::host::run(direct::host::Session {
                prefer_direct: route == direct::HostRoute::PreferDirect,
                link: link.clone(),
                session_id,
                peer_key: admitted.key,
                paths: paths.clone(),
                datagrams,
                echoes,
                feed: inbox.feed.clone(),
                out: out.clone(),
                answers,
                acks: express.acks.clone(),
                keyframe: control_tx.downgrade(),
                started: started.clone(),
                debug: direct_debug.clone(),
            })))
        });
        let camera = crate::camera::receive(
            inbox.video.remove(0),
            openers.remove(0),
            express.camera.clone(),
        );
        let readers = Readers {
            session_id,
            control,
            bulk,
            files: files.clone(),
            datagrams: (inbox.datagrams, secured.datagrams.opener),
            mic: (inbox.audio, secured.audio.opener),
            express,
            confirm: confirm_tx,
            control_tx,
            bulk_tx,
            answers: answers_tx,
            echoes: echoes_tx,
        };
        let reader = OwnedTask(tokio::spawn(async move {
            tokio::select! {
                r = read_all(readers) => r,
                () = camera => Ok(()),
            }
        }));
        Ok((
            Self {
                out,
                video: video_tx,
                audio: audio_tx,
                incoming,
                writer: Writer(writer),
                reader,
                direct,
                files,
                _files_task: files_task,
                _port_forward_task: _port_forward_task,
                started,
                _registration: registration,
                _relay_guard: relay.guard,
                paths,
                frames,
                direct_debug,
                relay_node_id: relay.node_id,
                local_addr: inc.endpoint.local_addr().ok(),
            },
            admitted,
        ))
    }

    pub fn started(&self) -> Arc<Notify> {
        self.started.clone()
    }

    pub async fn close(self, session_id: u64, result: Result<()>) -> Result<()> {
        let HostStreams {
            out,
            video,
            audio,
            incoming,
            mut writer,
            mut reader,
            direct,
            files,
            _files_task,
            _port_forward_task,
            started: _,
            _registration,
            _relay_guard,
            paths: _,
            frames: _,
            direct_debug: _,
            relay_node_id: _,
            local_addr: _,
        } = self;
        let reader_finished = reader.0.is_finished();
        reader.abort();
        let read = (&mut reader.0).await;
        if let Some(f) = files {
            f.close();
        }
        if let Some(mut d) = direct {
            d.abort();
            let _ = (&mut d.0).await;
        }
        drop((out, video, audio, incoming));
        if !writer.0.is_finished() {
            let _ = tokio::time::timeout(Duration::from_secs(1), &mut writer.0.0).await;
        }
        let result = match result {
            Ok(()) => match read {
                Ok(Err(e)) if reader_finished => Err(e),
                _ => Ok(()),
            },
            Err(e) => Err(e),
        };
        match &result {
            Ok(()) => info!(session_id, "session ended"),
            Err(e) => warn!(session_id, "session failed: {e:#}"),
        }
        result
    }
}

const ECHO_QUEUE: usize = 8;

struct Readers {
    session_id: u64,
    control: Merge,
    bulk: Merge,
    files: Option<Files>,
    datagrams: (mpsc::Receiver<(Via, Bytes)>, Opener),
    mic: (mpsc::Receiver<Bytes>, Opener),
    express: Express,
    confirm: oneshot::Sender<()>,
    control_tx: mpsc::Sender<Request>,
    bulk_tx: mpsc::Sender<Request>,
    answers: mpsc::Sender<DirectOffer>,
    echoes: mpsc::Sender<(Via, u64)>,
}

async fn read_all(r: Readers) -> Result<()> {
    let Readers {
        session_id,
        mut control,
        mut bulk,
        files,
        datagrams: (mut datagrams, mut opener),
        mic: (mut mic_rx, mut mic_opener),
        express,
        confirm,
        control_tx,
        bulk_tx,
        answers,
        echoes,
    } = r;
    let confirmed = Arc::new(AtomicBool::new(false));
    let (confirmed_tx, mut confirmed_rx) = watch::channel(false);
    let dgrams_confirmed = confirmed.clone();
    let mic_confirmed = confirmed.clone();
    let clock = Mutex::new(InputClock::default());
    let dgrams = async {
        while let Some((via, d)) = datagrams.recv().await {
            if !dgrams_confirmed.load(Ordering::Acquire) {
                continue;
            }
            let Some(m) = open_datagram::<ControllerDatagram>(&mut opener, &d) else {
                continue;
            };
            match m {
                ControllerDatagram::Ping { t } => {
                    clock.lock().unwrap().observe_ping(t, Instant::now());
                }
                ControllerDatagram::Echo { t } => {
                    let _ = echoes.try_send((via, t));
                }
                ControllerDatagram::Ack { .. }
                | ControllerDatagram::Lost { .. }
                | ControllerDatagram::Report { .. } => {}
            }
            express.datagram(m);
        }
        std::future::pending::<Result<()>>().await
    };
    let mic = async {
        let mut unbundler = Unbundler::default();
        let mut packets = VecDeque::new();
        while let Some(d) = mic_rx.recv().await {
            if !mic_confirmed.load(Ordering::Acquire) {
                continue;
            }
            let Some(sealed) = d.get(datagram::HEADER..) else {
                continue;
            };
            let mut plain = sealed.to_vec();
            if mic_opener.open(&mut plain).is_err() {
                continue;
            }
            express.heard();
            unbundler.unbundle(&plain, &mut packets);
            for p in packets.drain(..) {
                express.mic(p);
            }
        }
        std::future::pending::<Result<()>>().await
    };
    let files_msg = |m: &ControllerMsg| -> Option<Option<Request>> {
        match m {
            ControllerMsg::Files(f) => Some(
                files
                    .as_ref()
                    .zip(f.clone())
                    .and_then(|(files, f)| files.handle(f))
                    .map(Request::ClipboardFiles),
            ),
            ControllerMsg::Clipboard { .. } => {
                if let Some(f) = &files {
                    f.remote_cleared();
                }
                None
            }
            _ => None,
        }
    };
    let bulk = async {
        if confirmed_rx.wait_for(|&ok| ok).await.is_err() {
            return std::future::pending::<Result<()>>().await;
        }
        while let Some(m) = next_msg::<ControllerMsg>(&mut bulk, SessionLane::Bulk).await? {
            express.heard();
            let r = match files_msg(&m) {
                Some(r) => r,
                None => request(m),
            };
            let Some(r) = r else { continue };
            if bulk_tx.send(r).await.is_err() {
                break;
            }
        }
        std::future::pending::<Result<()>>().await
    };
    let control = async {
        let Some(first) = control.next().await? else {
            return Ok(());
        };
        anyhow::ensure!(
            first.data.is_empty(),
            "the controller's first frame isn't an empty handshake confirmation"
        );
        express.heard();
        confirmed.store(true, Ordering::Release);
        let _ = confirmed_tx.send(true);
        let _ = confirm.send(());
        let mut released = false;
        while let Some(m) = next_msg::<ControllerMsg>(&mut control, SessionLane::Control).await? {
            express.heard();
            let m = match m {
                ControllerMsg::Direct(offer) => {
                    let _ = answers.try_send(offer);
                    continue;
                }
                ControllerMsg::Input { t, events } => {
                    let stale = clock.lock().unwrap().stale(t, Instant::now());
                    if !stale {
                        if released {
                            info!(session_id, "input stream recovered from late arrival");
                            released = false;
                        }
                        ControllerMsg::Input { t, events }
                    } else {
                        if !released {
                            warn!(session_id, "dropping input that arrived too late");
                        }
                        let late = late_input(events, released);
                        released = true;
                        let Some(events) = late else { continue };
                        ControllerMsg::Input { t, events }
                    }
                }
                m => m,
            };
            let r = match files_msg(&m) {
                Some(r) => r,
                None => request(m),
            };
            let Some(r) = r else { continue };
            if control_tx.send(r).await.is_err() {
                break;
            }
        }
        Ok(())
    };
    tokio::select! {
        r = control => r,
        r = bulk => r,
        r = dgrams => r,
        r = mic => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bulk_backpressure_cannot_delay_control_or_keep_a_closed_session_alive() {
        let (control, control_rx) = mpsc::channel(1);
        let (bulk, bulk_rx) = mpsc::channel(2);
        let mut incoming = ControllerReceiver::new(
            control_rx,
            bulk_rx,
            oneshot::channel().1,
            Express::new(|_| {}),
        );
        for _ in 0..2 {
            bulk.try_send(Request::Clipboard("x".repeat(1 << 20)))
                .unwrap();
        }
        assert!(bulk.try_send(Request::Clipboard("more".into())).is_err());
        control.send(Request::Keyframe(None)).await.unwrap();
        assert!(matches!(
            incoming.recv().await,
            Some(Request::Keyframe(None))
        ));
        control
            .send(Request::Settings(QualitySettings::default()))
            .await
            .unwrap();
        assert!(matches!(incoming.recv().await, Some(Request::Settings(_))));
        drop(control);
        assert!(incoming.recv().await.is_none());
    }

    #[test]
    fn controller_messages_become_requests() {
        use airhand_proto::session::{MouseButton, QualitySettings};
        let unknown = InputEvent::MouseButton {
            button: MouseButton::Unknown(9),
            down: true,
        };
        assert_eq!(
            request(ControllerMsg::Input {
                t: 0,
                events: vec![unknown.clone(), InputEvent::ReleaseAll],
            }),
            Some(Request::Input(vec![InputEvent::ReleaseAll]))
        );
        assert_eq!(
            request(ControllerMsg::Input {
                t: 0,
                events: vec![unknown]
            }),
            None
        );
        assert_eq!(
            request(ControllerMsg::Clipboard {
                text: "x".repeat(MAX_CLIPBOARD_TEXT + 1)
            }),
            None
        );
        assert_eq!(
            request(ControllerMsg::RequestKeyframe {
                after: 7,
                stream: 2
            }),
            Some(Request::Keyframe(Some((2, 7))))
        );
        let size = [1200, 900];
        assert_eq!(
            request(ControllerMsg::Application {
                id: Some(3),
                size: Some(size)
            }),
            Some(Request::ResizeApplication { id: 3, size })
        );
        assert_eq!(
            request(ControllerMsg::Application {
                id: None,
                size: Some(size)
            }),
            None
        );
        let many: Vec<_> = (0..9).map(StreamView::display).collect();
        assert_eq!(
            request(ControllerMsg::View {
                streams: many.clone()
            }),
            Some(Request::View(many[..MAX_STREAMS as usize].to_vec()))
        );
        assert_eq!(
            request(ControllerMsg::Mic { enabled: true }),
            Some(Request::Mic(true))
        );
        assert_eq!(
            request(ControllerMsg::HostMute { on: true }),
            Some(Request::HostMute(true))
        );
        assert_eq!(
            request(ControllerMsg::Privacy { on: false }),
            Some(Request::Privacy(false))
        );
        let wild = QualitySettings {
            fps: 0,
            ..QualitySettings::default()
        };
        assert_eq!(
            request(ControllerMsg::Settings(wild)),
            Some(Request::Settings(wild.sanitized()))
        );
    }

    #[test]
    fn late_input_only_releases_and_unplugs() {
        let key = InputEvent::Key {
            code: "KeyA".into(),
            down: true,
            caps_lock: Some(true),
        };
        let pad = InputEvent::Gamepad {
            pad: 1,
            buttons: 0x1000,
            left_trigger: 0,
            right_trigger: 0,
            left_x: 0,
            left_y: 0,
            right_x: 0,
            right_y: 0,
        };
        let removed = InputEvent::GamepadRemoved { pad: 0 };
        assert_eq!(
            late_input(vec![key.clone(), pad.clone()], false),
            Some(vec![InputEvent::ReleaseAll])
        );
        assert_eq!(late_input(vec![key.clone(), pad.clone()], true), None);
        assert_eq!(
            late_input(vec![pad.clone(), removed.clone()], false),
            Some(vec![InputEvent::ReleaseAll, removed.clone()])
        );
        assert_eq!(
            late_input(vec![key, removed.clone(), pad], true),
            Some(vec![removed])
        );
    }

    #[derive(Default)]
    struct Log(Mutex<Vec<(u8, u32, u64)>>);

    impl Acks for Log {
        fn ack(&self, stream: u8, seq: u32, arrived: u64) {
            self.0.lock().unwrap().push((stream, seq, arrived));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn pings_and_acks_take_the_express_lane() {
        let pongs = Arc::new(Mutex::new(Vec::new()));
        let p = pongs.clone();
        let express = Express::new(move |t| p.lock().unwrap().push(t));
        let (_tx, rx) = mpsc::channel(1);
        let incoming = ControllerReceiver::new(
            rx,
            mpsc::channel(1).1,
            oneshot::channel().1,
            express.clone(),
        );
        let ack = |seq, stream| ControllerDatagram::Ack {
            seq,
            arrived: 9,
            stream,
        };
        express.datagram(ack(1, 0));
        let log = Arc::new(Log::default());
        incoming.set_acks(log.clone());
        express.datagram(ack(2, 0));
        express.datagram(ack(7, 1));
        express.datagram(ack(8, MAX_STREAMS));
        assert_eq!(*log.0.lock().unwrap(), [(0, 2, 9), (1, 7, 9)]);

        tokio::time::advance(Duration::from_secs(10)).await;
        assert_eq!(incoming.silent_for(), Duration::from_secs(10));
        express.datagram(ControllerDatagram::Ping { t: 5 });
        assert_eq!(incoming.silent_for(), Duration::ZERO);
        assert_eq!(*pongs.lock().unwrap(), [5]);

        tokio::time::advance(Duration::from_secs(10)).await;
        express.heard();
        assert_eq!(incoming.silent_for(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn reports_feed_the_rate_control() {
        use airhand_proto::session::VideoReport;
        #[derive(Default)]
        struct Fb(Mutex<Vec<(u8, VideoReport)>>);
        impl Acks for Fb {
            fn ack(&self, _: u8, _: u32, _: u64) {}
            fn feedback(&self, stream: u8, fb: VideoReport) {
                self.0.lock().unwrap().push((stream, fb));
            }
        }
        let express = Express::new(|_| {});
        let incoming = ControllerReceiver::new(
            mpsc::channel(1).1,
            mpsc::channel(1).1,
            oneshot::channel().1,
            express.clone(),
        );
        let platform = Arc::new(Fb::default());
        incoming.set_acks(platform.clone());
        express.datagram(ControllerDatagram::Report {
            report: VideoReport {
                frames: 30,
                stalled: 3,
            },
            stream: 1,
        });
        assert_eq!(
            *platform.0.lock().unwrap(),
            [(
                1,
                VideoReport {
                    frames: 30,
                    stalled: 3
                }
            )]
        );
    }

    #[tokio::test]
    async fn lost_frames_abandon_their_streams_when_the_platform_recovers() {
        struct Recover(Mutex<Vec<(u8, u32)>>, bool);
        impl Acks for Recover {
            fn ack(&self, _: u8, _: u32, _: u64) {}
            fn lost(&self, stream: u8, decoded: u32) -> bool {
                self.0.lock().unwrap().push((stream, decoded));
                self.1
            }
        }
        let lost = |decoded, stream| ControllerDatagram::Lost { decoded, stream };
        let (client, _server) = crate::tests::quic_pair().await;
        for recover in [false, true] {
            let (other, frames) = (
                Arc::new(FrameStreams::default()),
                Arc::new(FrameStreams::default()),
            );
            for seq in 1..=4 {
                frames.add_for_test(seq, client.open_uni().await.unwrap());
                other.add_for_test(seq, client.open_uni().await.unwrap());
            }
            let express = Express::new(|_| {}).with_frames(vec![other.clone(), frames.clone()]);
            express.datagram(lost(1, 1));
            assert_eq!(frames.len_for_test(), 4);
            let platform = Arc::new(Recover(Mutex::default(), recover));
            let incoming = ControllerReceiver::new(
                mpsc::channel(1).1,
                mpsc::channel(1).1,
                oneshot::channel().1,
                express.clone(),
            );
            incoming.set_acks(platform.clone());
            express.datagram(ControllerDatagram::Ack {
                seq: 1,
                arrived: 0,
                stream: 1,
            });
            assert_eq!(frames.len_for_test(), 3);
            express.datagram(lost(2, 1));
            assert_eq!(*platform.0.lock().unwrap(), [(1, 2)]);
            assert_eq!(frames.len_for_test(), if recover { 1 } else { 3 });
            assert_eq!(other.len_for_test(), 4);
        }
    }

    #[tokio::test]
    async fn mic_datagrams_reach_the_platform_once_each() {
        use crate::audio::Bundler;
        use crate::secure::test_lane;
        use airhand_proto::media::{self, AudioHeader};

        struct Sink(Arc<Mutex<Vec<u32>>>);
        impl MicSink for Sink {
            fn packet(&self, p: Vec<u8>) {
                self.0
                    .lock()
                    .unwrap()
                    .push(AudioHeader::decode(&p).unwrap().seq);
            }
        }

        let (mut ctl_sealer, ctl_opener) = test_lane(true);
        let (frames_tx, frames) = mpsc::unbounded_channel();
        let control = Merge::new(SessionLane::Control, ctl_opener, frames);
        let (_bulk_streams, frames) = mpsc::unbounded_channel();
        let bulk = Merge::new(SessionLane::Bulk, test_lane(true).1, frames);
        let (mic_tx, mic_rx) = mpsc::channel(16);
        let (_dgram_tx, dgram_rx) = mpsc::channel(1);
        let (confirm_tx, confirm_rx) = oneshot::channel();
        let express = Express::new(|_| {});
        let reader = tokio::spawn(read_all(Readers {
            session_id: 1,
            control,
            bulk,
            files: None,
            datagrams: (dgram_rx, test_lane(false).1),
            mic: (mic_rx, test_lane(false).1),
            express: express.clone(),
            confirm: confirm_tx,
            control_tx: mpsc::channel(1).0,
            bulk_tx: mpsc::channel(1).0,
            answers: mpsc::channel(1).0,
            echoes: mpsc::channel(1).0,
        }));
        let (mut sealer, _) = test_lane(false);
        let mut pre_bundler = Bundler::default();
        let pre_h = AudioHeader {
            seq: 99,
            start: true,
            capture_us: 1000,
        };
        let pre_plain = pre_bundler
            .bundle(Bytes::from(media::frame(&pre_h.encode(), &[&[99u8; 50]])))
            .unwrap();
        let pre_pkt = Bytes::from(sealer.seal_datagram(1, datagram::AUDIO, &pre_plain).unwrap());

        let mut bundler = Bundler::default();
        let mut sealed = |seq: u32| {
            let h = AudioHeader {
                seq,
                start: seq == 1,
                capture_us: seq as u64 * 20_000,
            };
            let plain = bundler
                .bundle(Bytes::from(media::frame(&h.encode(), &[&[seq as u8; 50]])))
                .unwrap();
            Bytes::from(sealer.seal_datagram(1, datagram::AUDIO, &plain).unwrap())
        };
        let settle = || async {
            for _ in 0..20 {
                tokio::task::yield_now().await;
            }
        };

        let early_got = Arc::new(Mutex::new(Vec::new()));
        let receiver = ControllerReceiver::new(
            mpsc::channel(1).1,
            mpsc::channel(1).1,
            confirm_rx,
            express.clone(),
        );
        mic_tx.send(pre_pkt).await.unwrap();
        settle().await;

        let (client, server) = crate::tests::quic_pair().await;
        let mut send = client.open_uni().await.unwrap();
        let mut first = framing::frame(&[]);
        ctl_sealer.seal_frame(&mut first).unwrap();
        send.write_all(&first).await.unwrap();
        frames_tx
            .send(crate::lanes::LaneStream {
                recv: server.accept_uni().await.unwrap(),
                via: Via::Relay,
            })
            .ok();
        let mut receiver = receiver;
        receiver.confirmation().await.unwrap();

        mic_tx.send(sealed(1)).await.unwrap();
        settle().await;
        assert!(early_got.lock().unwrap().is_empty());
        receiver.set_mic(Arc::new(Sink(early_got.clone())));
        let (d2, _d3, d4) = (sealed(2), sealed(3), sealed(4));
        for d in [d2, Bytes::from(vec![0u8; 60]), d4.clone(), d4] {
            mic_tx.send(d).await.unwrap();
        }
        settle().await;
        assert_eq!(*early_got.lock().unwrap(), [2, 3, 4]);
        reader.abort();
    }

    #[tokio::test]
    async fn the_first_control_frame_must_be_the_confirmation() {
        use crate::secure::test_lane;
        for genuine in [true, false] {
            let (mut sealer, opener) = test_lane(true);
            let (frames_tx, frames) = mpsc::unbounded_channel();
            let control = Merge::new(SessionLane::Control, opener, frames);
            let (_bulk_frames, bulk_frames) = mpsc::unbounded_channel();
            let bulk = Merge::new(SessionLane::Bulk, test_lane(true).1, bulk_frames);
            let (client, server) = crate::tests::quic_pair().await;
            let mut send = client.open_uni().await.unwrap();
            let first = if genuine {
                let mut f = framing::frame(&[]);
                sealer.seal_frame(&mut f).unwrap();
                f
            } else {
                framing::frame(&[0u8; 40])
            };
            send.write_all(&first).await.unwrap();
            let mut next = framing::encode(&ControllerMsg::View {
                streams: vec![StreamView::display(3)],
            });
            sealer.seal_frame(&mut next).unwrap();
            send.write_all(&next).await.unwrap();
            frames_tx
                .send(crate::lanes::LaneStream {
                    recv: server.accept_uni().await.unwrap(),
                    via: Via::Relay,
                })
                .ok();

            let (control_tx, mut control_rx) = mpsc::channel(4);
            let (confirm, mut confirmed) = oneshot::channel();
            let (_dgram_tx, dgram_rx) = mpsc::channel(1);
            let (_mic_tx, mic_rx) = mpsc::channel(1);
            let reader = tokio::spawn(read_all(Readers {
                session_id: 1,
                control,
                bulk,
                files: None,
                datagrams: (dgram_rx, test_lane(false).1),
                mic: (mic_rx, test_lane(false).1),
                express: Express::new(|_| {}),
                confirm,
                control_tx,
                bulk_tx: mpsc::channel(1).0,
                answers: mpsc::channel(1).0,
                echoes: mpsc::channel(1).0,
            }));
            if genuine {
                (&mut confirmed).await.unwrap();
                assert_eq!(
                    control_rx.recv().await,
                    Some(Request::View(vec![StreamView::display(3)]))
                );
                reader.abort();
            } else {
                assert!(reader.await.unwrap().is_err());
                assert!(confirmed.await.is_err());
                assert!(control_rx.recv().await.is_none());
            }
        }
    }
}
