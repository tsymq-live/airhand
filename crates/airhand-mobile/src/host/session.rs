use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use airhand_link::debug::{HostPlatformDebug, HostPlatformSnapshot};
use airhand_link::host::{
    Acks, Admitted, Encoded, Outbox, Platform, Request, SendError, Senders, Start, serve,
};
use airhand_proto::SessionLane;
use airhand_proto::handshake::DeviceAction;
use airhand_proto::session::{
    ByeReason, DeviceActionStatus, HostHello, HostMsg, InputEvent, Notice, SystemAction,
};
use anyhow::{Result, bail};
use bytes::Bytes;
use serde_json::json;
use tokio::sync::{broadcast, mpsc};
use tracing::warn;

use super::{Shared, audio, video};
use airhand_link::host::Incoming;

pub async fn run(inc: Incoming, shared: Arc<Shared>) -> Result<()> {
    let id = inc.session_id;
    let ip = inc.peer.ip;
    let sh_act = shared.clone();
    let sh = shared;
    serve(
        inc,
        &*sh.clone(),
        video::QUEUE,
        audio::QUEUE,
        move |admitted, action| {
            sh_act.admitted(id, ip, admitted);
            std::future::ready(device_action(&sh_act, action))
        },
        move |admitted, senders| {
            let view_only = admitted.mode == airhand_proto::handshake::SessionMode::ViewOnly;
            let mut phone = Phone::new(sh, id, senders, view_only);
            phone.publish = Some((ip, admitted.clone()));
            phone
        },
    )
    .await
}

/// 只提交 Android 无障碍服务已经声明可用的操作。手机不能直接重启、关机。
fn device_action(shared: &Shared, action: DeviceAction) -> DeviceActionStatus {
    use airhand_proto::session::Platform;
    let action = match action {
        DeviceAction::LockScreen => SystemAction::LockScreen,
        DeviceAction::PowerMenu => SystemAction::PowerMenu,
        DeviceAction::Restart | DeviceAction::Shutdown => return DeviceActionStatus::Unavailable,
    };
    let info = shared.info.lock().unwrap_or_else(|e| e.into_inner());
    if info.platform != Platform::Android || !info.input || !info.actions.contains(&action) {
        return DeviceActionStatus::Unavailable;
    }
    drop(info);
    let event = json!({ "type": "input", "events": [InputEvent::System { action }] });
    if shared.events.push(event.to_string()) {
        DeviceActionStatus::Accepted
    } else {
        DeviceActionStatus::Failed
    }
}

pub(crate) struct Phone {
    shared: Arc<Shared>,
    id: u64,
    view_only: bool,
    out: Outbox,
    video: mpsc::Sender<Bytes>,
    audio: mpsc::Sender<Bytes>,
    broadcasts: Option<broadcast::Receiver<Encoded>>,
    publish: Option<(std::net::IpAddr, Admitted)>,
    audio_enabled: Arc<AtomicBool>,
}

impl Phone {
    pub(crate) fn new(shared: Arc<Shared>, id: u64, senders: Senders, view_only: bool) -> Self {
        if let Some(f) = &senders.files {
            shared
                .files
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id, f.clone());
        }
        Self {
            shared,
            id,
            view_only,
            out: senders.out,
            video: senders
                .video
                .into_iter()
                .next()
                .expect("at least one video stream"),
            audio: senders.audio,
            broadcasts: None,
            publish: None,
            audio_enabled: Arc::default(),
        }
    }
}

impl Drop for Phone {
    fn drop(&mut self) {
        self.shared
            .files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
        self.shared.video.remove(self.id);
        self.shared.audio.unsubscribe(self.id);
        // 观看者没有按下任何键，退出时也不能打断别的会话的手势。
        if !self.view_only {
            self.shared
                .event(json!({ "type": "input", "events": [InputEvent::ReleaseAll] }));
        }
    }
}

struct VideoAcks {
    shared: Arc<Shared>,
    id: u64,
}

impl Acks for VideoAcks {
    fn ack(&self, stream: u8, seq: u32, arrived: u64) {
        if stream == 0 {
            self.shared.video.ack(self.id, seq, Some(arrived));
        }
    }

    fn path_changed(&self, lost: bool) {
        self.shared.video.path_changed(self.id, lost);
    }

    fn lost(&self, stream: u8, decoded: u32) -> bool {
        stream == 0 && self.shared.video.lost(self.id, decoded)
    }

    fn feedback(&self, stream: u8, fb: airhand_proto::session::VideoReport) {
        if stream == 0 {
            self.shared.video.feedback(self.id, fb);
        }
    }
}

struct PhoneDebugSource {
    shared: Arc<Shared>,
    id: u64,
    audio_enabled: Arc<AtomicBool>,
}

impl HostPlatformDebug for PhoneDebugSource {
    fn snapshot(&self) -> HostPlatformSnapshot {
        let info = self
            .shared
            .info
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let hostname = info.hostname.clone();
        let os = info.os.clone();
        let version = info.version.clone();
        let platform = format!("{:?}", info.platform).to_ascii_lowercase();
        let encoder = info.encoder.clone();
        drop(info);
        let streams = self
            .shared
            .video
            .debug_stream(self.id, encoder.as_ref())
            .into_iter()
            .collect();
        HostPlatformSnapshot {
            hostname,
            os,
            version,
            platform,
            session_kind: "desktop".into(),
            audio_enabled: self.audio_enabled.load(Ordering::Relaxed),
            mic_active: false,
            awdl_active: None,
            streams,
            codec_diagnostics: Vec::new(),
        }
    }
}

impl Platform for Phone {
    type Event = Result<Encoded, broadcast::error::RecvError>;

    fn acks(&self) -> Arc<dyn Acks> {
        Arc::new(VideoAcks {
            shared: self.shared.clone(),
            id: self.id,
        })
    }

    fn confirmed(&mut self) {
        if let Some((ip, admitted)) = self.publish.take() {
            self.shared.admitted(self.id, ip, &admitted);
        }
    }

    async fn start(&mut self, start: Start) -> Result<()> {
        let sh = &self.shared;
        self.broadcasts = Some(sh.broadcast.subscribe());
        {
            let info = sh.info.lock().unwrap_or_else(|e| e.into_inner());
            self.out.send(&HostMsg::Hello(HostHello {
                hostname: info.hostname.clone(),
                os: info.os.clone(),
                version: info.version.clone(),
                displays: info.displays.clone(),
                codecs: info.codecs.clone(),
                platform: info.platform,
                touch: !self.view_only && info.touch,
                actions: if self.view_only {
                    vec![]
                } else {
                    info.actions.clone()
                },
                shown: vec![0],
                streams: 1,
            }))?;
            if !self.view_only
                && !info.input
                && info.platform != airhand_proto::session::Platform::Ios
            {
                self.out
                    .send(&HostMsg::Notice(Some(Notice::MissingPermissions {
                        screen: false,
                        input: true,
                    })))?;
            }
            if let Some(e) = &info.encoder {
                self.out.send(&HostMsg::Encoder(e.clone()))?;
            }
            if let Some(detail) = &info.capture_failure {
                self.out.send(&HostMsg::Notice(Some(Notice::CaptureFailed {
                    detail: detail.clone(),
                })))?;
            }
        }
        sh.video.set_settings(self.id, &self.video, start.settings);
        self.audio_enabled.store(start.audio, Ordering::Relaxed);
        if start.audio {
            sh.audio
                .subscribe(self.id, self.audio.clone(), self.out.clone());
        }
        Ok(())
    }

    async fn request(&mut self, req: Request) -> Result<()> {
        let sh = &self.shared;
        match req {
            Request::Input(events) => {
                let payload = json!({ "type": "input", "events": events });
                if events.iter().any(|e| matches!(e, InputEvent::ReleaseAll)) {
                    sh.event(payload);
                } else {
                    sh.event_lossy(payload);
                }
            }
            Request::Settings(s) => sh.video.set_settings(self.id, &self.video, s),
            Request::Keyframe(Some((0, after))) => sh.video.request_keyframe(self.id, Some(after)),
            Request::Keyframe(None) => sh.video.request_keyframe(self.id, None),
            Request::Keyframe(Some(_)) | Request::View(_) => {}
            Request::Clipboard(text) => sh.event(json!({ "type": "clipboard", "text": text })),
            Request::ClipboardFiles(offer) => {
                let key = crate::files::register(offer.clone());
                sh.events.push(crate::files::event(key, &offer));
            }
            Request::Audio(true) => {
                self.audio_enabled.store(true, Ordering::Relaxed);
                sh.audio
                    .subscribe(self.id, self.audio.clone(), self.out.clone())
            }
            Request::Audio(false) => {
                self.audio_enabled.store(false, Ordering::Relaxed);
                sh.audio.unsubscribe(self.id);
            }
            Request::Mic(_) => {}
            Request::Camera(_) | Request::CameraFrame { .. } => {}
            Request::Privacy(_) | Request::VirtualDisplay { .. } | Request::HostMute(_) | Request::Annotate { .. } => {}
            Request::Terminal(_) | Request::Application(_) | Request::ResizeApplication { .. } => {}
            Request::UnlockPin(_) => {
                self.out.send(&HostMsg::Unlock {
                    state: airhand_proto::session::UnlockState::Unsupported,
                    detail: None,
                })?;
            }
        }
        Ok(())
    }

    async fn next_event(&mut self) -> Self::Event {
        match &mut self.broadcasts {
            Some(rx) => rx.recv().await,
            None => std::future::pending().await,
        }
    }

    async fn event(&mut self, event: Self::Event) -> Result<Option<ByeReason>> {
        match event {
            Ok(msg) => {
                let lane = msg.lane();
                // 手机的广播中只有剪贴板走大块通道。
                if self.view_only && lane == SessionLane::Bulk {
                    return Ok(None);
                }
                match self.out.send_encoded(msg) {
                    Ok(()) => {}
                    Err(SendError::Full) if lane == SessionLane::Bulk => {
                        warn!(session_id = self.id, "dropped a clipboard update");
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            Err(broadcast::error::RecvError::Lagged(n)) => {
                warn!(session_id = self.id, n, "missed broadcast messages");
            }
            Err(broadcast::error::RecvError::Closed) => bail!("the broadcast channel closed"),
        }
        Ok(None)
    }

    fn video_stalled(&self) -> bool {
        self.shared.video.ack_stalled(self.id)
    }

    fn debug_source(&self) -> Option<Arc<dyn HostPlatformDebug>> {
        Some(Arc::new(PhoneDebugSource {
            shared: self.shared.clone(),
            id: self.id,
            audio_enabled: self.audio_enabled.clone(),
        }))
    }

    async fn stop(self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{Host, HostConfig};
    use airhand_link::host::queue;
    use std::time::Duration;

    #[test]
    fn phone_actions_require_input_permission_and_platform_support() {
        let cfg: HostConfig = serde_json::from_value(json!({
            "server": "127.0.0.1:1", "fingerprint": "", "name": "test", "os": "test",
            "version": "test", "reclaim": null, "displays": [], "codecs": [],
            "input": false, "actions": ["lockScreen"]
        }))
        .unwrap();
        let host = Host::start(cfg).unwrap();
        let sh = &host.shared;
        assert_eq!(
            device_action(sh, DeviceAction::LockScreen),
            DeviceActionStatus::Unavailable
        );
        sh.info.lock().unwrap().input = true;
        for action in [
            DeviceAction::Restart,
            DeviceAction::Shutdown,
            DeviceAction::PowerMenu,
        ] {
            assert_eq!(device_action(sh, action), DeviceActionStatus::Unavailable);
        }
        assert_eq!(
            device_action(sh, DeviceAction::LockScreen),
            DeviceActionStatus::Accepted
        );
        sh.info.lock().unwrap().platform = airhand_proto::session::Platform::Ios;
        assert_eq!(
            device_action(sh, DeviceAction::LockScreen),
            DeviceActionStatus::Unavailable
        );
        let input: Vec<_> = std::iter::from_fn(|| host.poll_event(Duration::ZERO))
            .map(|s| serde_json::from_str::<serde_json::Value>(&s).unwrap())
            .filter(|e| e["type"] == "input")
            .collect();
        assert_eq!(
            input,
            [json!({"type": "input", "events": [{"type":"system", "action":"lockScreen"}]})]
        );
    }

    #[tokio::test]
    async fn cancellation_releases_subscriptions() {
        let cfg: HostConfig = serde_json::from_value(json!({
            "server": "127.0.0.1:1", "fingerprint": "", "name": "test", "os": "test",
            "version": "test", "reclaim": null, "displays": [], "codecs": ["h264"],
            "input": false
        }))
        .unwrap();
        let host = Host::start(cfg).unwrap();
        let sh = host.shared.clone();
        let (video_tx, _video_rx) = mpsc::channel(video::QUEUE);
        let (audio_tx, _audio_rx) = mpsc::channel(audio::QUEUE);
        let (out, _control, _bulk) = queue::channel();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let mut phone = Phone::new(
                sh.clone(),
                7,
                Senders {
                    out,
                    video: vec![video_tx],
                    audio: audio_tx,
                    files: None,
                },
                false,
            );
            phone
                .start(Start {
                    settings: Default::default(),
                    audio: true,
                    view: Vec::new(),
                    privacy: false,
                    virtual_display: None,
                })
                .await
                .unwrap();
            let big = vec![0; airhand_link::flow::FlowState::default().window_bytes() * 2 / 5];
            for i in 0..3 {
                sh.video.push(
                    &big,
                    i == 0,
                    false,
                    0,
                    airhand_proto::session::Codec::AV1,
                    8,
                    8,
                );
            }
            ready_tx.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        ready_rx.await.unwrap();
        assert!(!host.shared.video.wait_window(Duration::ZERO));
        task.abort();
        let _ = task.await;
        assert!(host.shared.video.wait_window(Duration::ZERO));
        let mut video_off = false;
        let mut audio_off = false;
        let mut released = false;
        while let Some(event) = host.poll_event(Duration::ZERO) {
            let v: serde_json::Value = serde_json::from_str(&event).unwrap();
            if v["active"] == false {
                video_off |= v["type"] == "video";
                audio_off |= v["type"] == "audio";
            }
            released |= v["type"] == "input" && v["events"][0]["type"] == "releaseAll";
        }
        assert!(video_off && audio_off && released);
    }

    /// 仅观看也要正常通知本机用户，但不转发剪贴板，退出时也不释放其他控制端的输入。
    #[tokio::test]
    async fn confirmed_viewers_are_listed_without_clipboard_or_input() {
        let cfg: HostConfig = serde_json::from_value(json!({
            "server": "127.0.0.1:1", "fingerprint": "", "name": "test", "os": "test",
            "version": "test", "reclaim": null, "displays": [], "codecs": ["h264"],
            "input": false
        }))
        .unwrap();
        let host = Host::start(cfg).unwrap();
        let (video_tx, _video_rx) = mpsc::channel(video::QUEUE);
        let (audio_tx, _audio_rx) = mpsc::channel(audio::QUEUE);
        let (out, _control, mut bulk) = queue::channel();
        let mut phone = Phone::new(
            host.shared.clone(),
            9,
            Senders {
                out,
                video: vec![video_tx],
                audio: audio_tx,
                files: None,
            },
            true,
        );
        phone.publish = Some((
            "10.0.0.2".parse().unwrap(),
            Admitted {
                key: [0; 32],
                name: "PC".into(),
                os: "Windows".into(),
                safety: "482-913".into(),
                admission: airhand_link::host::Admission::Paired,
                settings: Default::default(),
                audio: false,
                view: Vec::new(),
                privacy: false,
                mode: airhand_proto::handshake::SessionMode::ViewOnly,
                virtual_display: None,
            },
        ));
        let lists = |host: &Host| -> Vec<serde_json::Value> {
            std::iter::from_fn(|| host.poll_event(Duration::ZERO))
                .map(|e| serde_json::from_str::<serde_json::Value>(&e).unwrap())
                .filter(|v| v["type"] == "controllers")
                .collect()
        };
        assert!(lists(&host).is_empty());
        phone.confirmed();
        let got = lists(&host);
        assert_eq!(
            got[0]["list"],
            json!([{ "id": "9", "key": "00".repeat(32), "name": "PC", "ip": "10.0.0.2", "safety": "482-913", "justPaired": true, "viewOnly": true }])
        );
        phone.confirmed();
        assert!(lists(&host).is_empty());
        phone
            .event(Ok(Outbox::encode(&HostMsg::Clipboard {
                text: "hi".into(),
            })))
            .await
            .unwrap();
        assert!(bulk.try_recv().is_none());
        drop(phone);
        while let Some(event) = host.poll_event(Duration::ZERO) {
            let v: serde_json::Value = serde_json::from_str(&event).unwrap();
            assert_ne!(v["type"], "input");
        }
    }
}
