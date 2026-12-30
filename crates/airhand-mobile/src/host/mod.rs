pub mod audio;
mod riv;
pub use riv::Pixels;
mod session;
pub mod video;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_link::ServerState;
use airhand_link::host::{
    Admission, Encoded, Gate, HostCmd, HostEvents, Outbox, Pairing, PairingState, PairingStore,
};
use airhand_link::secure::{Identity, PairingAttempt};
use airhand_proto::handshake::PublicKey;
use airhand_proto::session::{
    Codec, DisplayInfo, EncoderInfo, HostMsg, Notice, Platform, SystemAction,
};
use airhand_proto::signal::{AccountInfo, Reclaim};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

use crate::ctl::LinkSettings;
use crate::queue::Queue;
use crate::rt::rt;
use crate::{hex, unhex};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostConfig {
    #[serde(flatten)]
    pub link: LinkSettings,
    pub version: String,
    pub reclaim: Option<SavedCode>,
    pub displays: Vec<DisplayInfo>,
    pub codecs: Vec<Codec>,
    pub input: bool,
    #[serde(default)]
    pub touch: bool,
    #[serde(default)]
    pub actions: Vec<SystemAction>,
    #[serde(default)]
    pub pairing: Option<PairingState>,
    #[serde(default = "default_platform")]
    pub platform: Platform,
    #[serde(default)]
    pub same_account: Option<bool>,
}

fn default_platform() -> Platform {
    Platform::Android
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SavedCode {
    pub code: u32,
    pub secret: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Op {
    KickAll,
    NewCode,
    Displays { displays: Vec<DisplayInfo> },
    Encoder { info: EncoderInfo },
    Permissions { input: bool },
    Capture { failure: Option<String> },
    Audio { failure: Option<String> },
    Clipboard { text: String },
    NewPairingCode,
    ForgetPaired,
    RefreshAuth {
        #[serde(default)]
        token: Option<String>,
        #[serde(default)]
        same_account: Option<bool>,
    },
}

pub(crate) struct Info {
    pub hostname: String,
    pub os: String,
    pub version: String,
    pub displays: Vec<DisplayInfo>,
    pub codecs: Vec<Codec>,
    pub encoder: Option<EncoderInfo>,
    pub input: bool,
    pub touch: bool,
    pub actions: Vec<SystemAction>,
    pub capture_failure: Option<String>,
    pub platform: Platform,
}

pub(crate) struct Shared {
    pub info: Mutex<Info>,
    pub events: Arc<Queue<String>>,
    pub video: video::VideoHub,
    pub audio: audio::AudioHub,
    pub broadcast: broadcast::Sender<Encoded>,
    controllers: Mutex<Vec<ControllerView>>,
    pairing: Pairing,
    identity: Identity,
    auth_token: Mutex<Option<String>>,
    same_account: AtomicBool,
    pub files: Mutex<HashMap<u64, airhand_link::files::Files>>,
}

struct KotlinStore(Arc<Queue<String>>);

impl PairingStore for KotlinStore {
    fn changed(&self, state: &PairingState) {
        self.0
            .push(json!({ "type": "pairing", "state": state }).to_string());
    }
}

fn as_string<S: serde::Serializer>(v: &u64, s: S) -> std::result::Result<S::Ok, S::Error> {
    s.collect_str(v)
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ControllerView {
    #[serde(serialize_with = "as_string")]
    id: u64,
    key: String,
    pub name: String,
    ip: String,
    pub safety: String,
    #[serde(rename = "justPaired")]
    pub just_paired: bool,
    #[serde(rename = "viewOnly")]
    pub view_only: bool,
}

impl Shared {
    pub fn event(&self, v: serde_json::Value) {
        self.events.push(v.to_string());
    }

    pub fn event_lossy(&self, v: serde_json::Value) {
        self.events.push_lossy(v.to_string());
    }

    fn broadcast(&self, msg: &HostMsg) {
        let _ = self.broadcast.send(Outbox::encode(msg));
    }

    fn notice(&self, n: Notice) {
        self.broadcast(&HostMsg::Notice(Some(n)));
    }

    fn report_controllers(&self) {
        let list = self
            .controllers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        self.event(json!({ "type": "controllers", "list": list }));
    }

    pub fn admitted(
        &self,
        session_id: u64,
        ip: std::net::IpAddr,
        admitted: &airhand_link::host::Admitted,
    ) {
        self.controllers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(ControllerView {
                id: session_id,
                key: hex(&admitted.key),
                name: admitted.name.clone(),
                ip: ip.to_string(),
                safety: admitted.safety.clone(),
                just_paired: admitted.admission == Admission::Paired,
                view_only: admitted.mode == airhand_proto::handshake::SessionMode::ViewOnly,
            });
        self.report_controllers();
    }
}

impl Gate for Shared {
    fn identity(&self) -> Identity {
        self.identity.clone()
    }

    fn begin_pairing(&self) -> Option<Box<dyn PairingAttempt + '_>> {
        self.pairing.begin()
    }

    fn is_known(&self, key: &PublicKey) -> bool {
        self.pairing.is_known(key)
    }

    fn allows_same_account(&self) -> bool {
        self.same_account.load(Ordering::Relaxed)
    }
}

pub struct Host {
    shared: Arc<Shared>,
    cmd: mpsc::UnboundedSender<HostCmd>,
    task: JoinHandle<()>,
}

impl Host {
    pub fn start(cfg: HostConfig) -> Result<Arc<Host>> {
        let events = Arc::new(Queue::new(1024));
        let link = Arc::new(cfg.link.link(events.clone())?);
        let identity = cfg.link.identity(&events);
        let host_key_hex = hex(identity.public());
        events.push(json!({ "type": "hostKey", "key": host_key_hex }).to_string());
        let pairing = Pairing::new(cfg.pairing, KotlinStore(events.clone()));
        KotlinStore(events.clone()).changed(&pairing.state());
        let auth_token = link.auth_token.clone();
        let allow_same = cfg.same_account.unwrap_or(auth_token.is_some());
        let (broadcast, _) = broadcast::channel(32);
        let shared = Arc::new(Shared {
            info: Mutex::new(Info {
                hostname: cfg.link.name.clone(),
                os: cfg.link.os.clone(),
                version: cfg.version,
                displays: cfg.displays,
                codecs: cfg.codecs.clone(),
                encoder: None,
                input: cfg.input,
                touch: cfg.touch,
                actions: cfg.actions,
                capture_failure: None,
                platform: cfg.platform,
            }),
            video: video::VideoHub::new(events.clone(), &cfg.codecs),
            audio: audio::AudioHub::new(events.clone()),
            events,
            broadcast,
            controllers: Mutex::default(),
            pairing,
            identity,
            auth_token: Mutex::new(auth_token),
            same_account: AtomicBool::new(allow_same),
            files: Mutex::default(),
        });
        let reclaim = cfg.reclaim.and_then(|s| {
            Some(Reclaim {
                code: s.code,
                secret: unhex::<16>(&s.secret)?,
            })
        });
        let (cmd, rx) = mpsc::unbounded_channel();
        let sh = shared.clone();
        let task = rt().spawn(airhand_link::host::run(
            link,
            true,
            reclaim,
            shared.clone(),
            move |inc| {
                let sh = sh.clone();
                async move {
                    let _ = session::run(inc, sh).await;
                }
            },
            rx,
        ));
        Ok(Arc::new(Host { shared, cmd, task }))
    }

    pub fn poll_event(&self, timeout: Duration) -> Option<String> {
        self.shared.events.pop(timeout)
    }

    pub fn video_hub(&self) -> &video::VideoHub {
        &self.shared.video
    }

    pub fn audio_hub(&self) -> &audio::AudioHub {
        &self.shared.audio
    }

    pub fn call(&self, json: &str) -> Result<()> {
        let op: Op = serde_json::from_str(json)?;
        let sh = &self.shared;
        match op {
            Op::KickAll => {
                let _ = self.cmd.send(HostCmd::KickAll);
            }
            Op::NewCode => {
                let _ = self.cmd.send(HostCmd::NewCode);
            }
            Op::Displays { displays } => {
                let mut info = sh.info.lock().unwrap_or_else(|e| e.into_inner());
                if info.displays != displays {
                    info.displays = displays.clone();
                    drop(info);
                    sh.broadcast(&HostMsg::Displays {
                        displays,
                        shown: vec![0],
                    });
                }
            }
            Op::Encoder { info: e } => {
                sh.video.reset_config();
                sh.info.lock().unwrap_or_else(|e| e.into_inner()).encoder = Some(e.clone());
                sh.broadcast(&HostMsg::Encoder(e));
            }
            Op::Permissions { input } => {
                let mut info = sh.info.lock().unwrap_or_else(|e| e.into_inner());
                if info.input != input && info.platform != Platform::Ios {
                    info.input = input;
                    drop(info);
                    sh.notice(Notice::MissingPermissions {
                        screen: false,
                        input: !input,
                    });
                }
            }
            Op::Capture { failure } => {
                let mut info = sh.info.lock().unwrap_or_else(|e| e.into_inner());
                if info.capture_failure != failure {
                    info.capture_failure = failure.clone();
                    drop(info);
                    sh.notice(match failure {
                        Some(detail) => Notice::CaptureFailed { detail },
                        None => Notice::CaptureRecovered,
                    });
                }
            }
            Op::Audio { failure } => sh.audio.set_failure(failure),
            Op::Clipboard { text } => {
                if !text.is_empty() && text.len() <= airhand_proto::session::MAX_CLIPBOARD_TEXT {
                    sh.broadcast(&HostMsg::Clipboard { text });
                }
            }
            Op::NewPairingCode => sh.pairing.new_code(),
            Op::ForgetPaired => sh.pairing.forget(),
            Op::RefreshAuth {
                token,
                same_account,
            } => {
                let norm = token
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let allow = same_account.unwrap_or(norm.is_some());
                *sh.auth_token.lock().unwrap_or_else(|e| e.into_inner()) = norm;
                sh.same_account.store(allow, Ordering::Relaxed);
                let _ = self.cmd.send(HostCmd::RefreshAuth);
            }
        }
        Ok(())
    }

    pub fn offer_files(&self, metas: Vec<crate::files::FileMeta>, fds: &[i32]) {
        let provider = Arc::new(crate::files::FdFiles::from_fds(metas, fds));
        if !provider.is_empty() {
            for f in self
                .shared
                .files
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .values()
            {
                f.offer(provider.clone());
            }
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.task.abort();
        self.shared.events.close();
    }
}

impl HostEvents for Shared {
    fn server(&self, state: ServerState) {
        self.event(json!({ "type": "server", "state": state }));
    }

    fn host_key(&self) -> Option<[u8; 32]> {
        Some(*self.identity.public())
    }

    fn auth_token(&self) -> Option<String> {
        self.auth_token
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn hello(&self, api_url: Option<&str>, account: Option<&AccountInfo>) {
        self.event(json!({
            "type": "serverMeta",
            "apiUrl": api_url,
            "account": account,
        }));
    }

    fn auth_changed(&self, account: Option<&AccountInfo>) {
        self.event(json!({
            "type": "authChanged",
            "account": account,
        }));
    }

    fn unbound(&self, device_id: &str) {
        *self.auth_token.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.same_account.store(false, Ordering::Relaxed);
        self.event(json!({ "type": "deviceUnbound", "deviceId": device_id }));
    }

    async fn registered(&self, code: Reclaim, _changed: bool) {
        self.event(json!({
            "type": "registered",
            "code": code.code,
            "secret": hex(&code.secret),
            "hostKey": hex(self.identity.public()),
        }));
    }

    async fn released(&self) {
        self.event(json!({ "type": "released" }));
    }

    fn ended(&self, session_id: u64) {
        self.controllers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|c| c.id != session_id);
        self.report_controllers();
    }

    fn offline(&self) {
        self.controllers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.report_controllers();
    }

    fn kicked(&self, cmd: HostCmd) {
        if cmd == HostCmd::NewCode {
            self.pairing.reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controller_ids_are_strings() {
        let v = ControllerView {
            id: u64::MAX,
            key: "ab".repeat(32),
            name: "PC".into(),
            ip: "1.2.3.4".into(),
            safety: "482-913".into(),
            just_paired: true,
            view_only: true,
        };
        assert_eq!(
            serde_json::to_value(&v).unwrap(),
            json!({ "id": "18446744073709551615", "key": "ab".repeat(32), "name": "PC", "ip": "1.2.3.4", "safety": "482-913", "justPaired": true, "viewOnly": true })
        );
    }

    #[test]
    fn config_and_ops_parse() {
        let cfg: HostConfig = serde_json::from_str(
            r#"{"server":"127.0.0.1:4433","fingerprint":"","name":"Pixel 8","os":"Android 15",
                "version":"0.1.0","reclaim":{"code":123456,"secret":"00112233445566778899aabbccddeeff"},
                "displays":[{"index":0,"name":"Screen","x":0,"y":0,"width":1080,"height":2400,"primary":true}],
                "codecs":["h264","h265"],"input":false,"touch":true,"actions":["back","home","volumeUp"],
                "pairing":{"code":"482913","locked":false,"paired":[{"key":"ab","name":"PC","since":1}]},
                "authToken":"ahd_dev","sameAccount":true}"#,
        )
        .unwrap();
        assert_eq!(cfg.link.auth_token.as_deref(), Some("ahd_dev"));
        assert_eq!(cfg.same_account, Some(true));
        assert_eq!(cfg.link.name, "Pixel 8");
        assert_eq!(cfg.codecs, [Codec::H264, Codec::H265]);
        assert_eq!(cfg.reclaim.unwrap().code, 123456);
        assert!(cfg.touch);
        assert_eq!(
            cfg.actions,
            [
                SystemAction::Back,
                SystemAction::Home,
                SystemAction::VolumeUp
            ]
        );
        let pairing = cfg.pairing.unwrap();
        assert_eq!((pairing.code.as_str(), pairing.paired.len()), ("482913", 1));

        for op in [
            r#"{"op":"kickAll"}"#,
            r#"{"op":"newCode"}"#,
            r#"{"op":"permissions","input":true}"#,
            r#"{"op":"capture","failure":null}"#,
            r#"{"op":"audio","failure":"no RECORD_AUDIO permission"}"#,
            r#"{"op":"clipboard","text":"hi"}"#,
            r#"{"op":"encoder","info":{"codec":"h264","name":"c2.qti.avc.encoder","hardware":true,"width":1080,"height":2400}}"#,
            r#"{"op":"displays","displays":[]}"#,
            r#"{"op":"newPairingCode"}"#,
            r#"{"op":"forgetPaired"}"#,
            r#"{"op":"refreshAuth","token":"ahd_new","sameAccount":true}"#,
            r#"{"op":"refreshAuth","token":null,"sameAccount":false}"#,
        ] {
            serde_json::from_str::<Op>(op).unwrap_or_else(|e| panic!("{op}: {e}"));
        }
    }

    #[test]
    fn same_account_false_is_respected_with_auth_token() {
        let cfg_false: HostConfig = serde_json::from_str(
            r#"{"server":"127.0.0.1:1","fingerprint":"","name":"Phone","os":"Android","version":"0.1.0","displays":[],"codecs":["h264"],"input":false,"authToken":"ahd_dev","sameAccount":false}"#,
        )
        .unwrap();
        assert_eq!(cfg_false.link.auth_token.as_deref(), Some("ahd_dev"));
        assert_eq!(cfg_false.same_account, Some(false));
        let host_false = Host::start(cfg_false).unwrap();
        assert_eq!(host_false.shared.auth_token().as_deref(), Some("ahd_dev"));
        assert!(!host_false.shared.allows_same_account());
        drop(host_false);

        let cfg_default: HostConfig = serde_json::from_str(
            r#"{"server":"127.0.0.1:1","fingerprint":"","name":"Phone","os":"Android","version":"0.1.0","displays":[],"codecs":["h264"],"input":false,"authToken":"ahd_dev"}"#,
        )
        .unwrap();
        assert_eq!(cfg_default.link.auth_token.as_deref(), Some("ahd_dev"));
        assert_eq!(cfg_default.same_account, None);
        let host_default = Host::start(cfg_default).unwrap();
        assert!(host_default.shared.allows_same_account());
        drop(host_default);
    }

    #[test]
    fn pairing_state_goes_to_kotlin() {
        let events = Arc::new(Queue::new(16));
        let pairing = Pairing::new(None, KotlinStore(events.clone()));
        let next = |events: &Queue<String>| -> PairingState {
            let v: serde_json::Value =
                serde_json::from_str(&events.pop(Duration::ZERO).unwrap()).unwrap();
            assert_eq!(v["type"], "pairing");
            serde_json::from_value(v["state"].clone()).unwrap()
        };
        assert_eq!(next(&events), pairing.state());
        pairing.new_code();
        let s = next(&events);
        assert_eq!(s, pairing.state());
        assert_eq!(s.code.len(), airhand_proto::PAIRING_DIGITS);
        let key = *Identity::generate().public();
        assert!(pairing.begin().unwrap().complete(key, "PC"));
        assert_eq!(next(&events).paired[0].name, "PC");
        assert!(events.pop(Duration::ZERO).is_none());
    }
}
