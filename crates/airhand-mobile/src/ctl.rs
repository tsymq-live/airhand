use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_link::controller::{
    Command, ConnectOptions, ControllerService, Frontend, HostOnline, TerminalResume,
};
use airhand_link::net::{Report, TrustStore, format_fingerprint, parse_fingerprint};
use airhand_link::secure::{Identity, hex, unhex32};
use airhand_link::{LinkConfig, Problem, ServerState};
use airhand_proto::handshake::DeviceAction;
use airhand_proto::signal::ResumeToken;
use airhand_proto::terminal::TermSize;
use anyhow::Result;
use serde::Deserialize;
use serde_json::json;

use crate::queue::Queue;
use crate::rt::rt;
pub use crate::session_queue::Pop;
use crate::session_queue::SessionQueue;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkSettings {
    pub server: String,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub trusts: HashMap<String, String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub identity: Option<String>,
    #[serde(default)]
    pub auth_token: Option<String>,
}

pub const IDENTITY_EVENT: &str = "identity";

pub const TRUST_EVENT: &str = "serverTrust";

struct EventTrust {
    map: Mutex<HashMap<String, [u8; 32]>>,
    events: Arc<Queue<String>>,
}

impl TrustStore for EventTrust {
    fn load(&self, server: &str) -> Option<[u8; 32]> {
        let key = server.trim().to_ascii_lowercase();
        self.map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .copied()
    }

    fn save(&self, server: &str, fp: [u8; 32]) {
        let canonical = server.trim();
        let key = canonical.to_ascii_lowercase();
        self.map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, fp);
        self.events.push(
            json!({ "type": TRUST_EVENT, "server": canonical, "fp": format_fingerprint(&fp) })
                .to_string(),
        );
    }
}

impl LinkSettings {
    pub fn identity(&self, events: &Queue<String>) -> Identity {
        if let Some(k) = self.identity.as_deref().and_then(unhex32) {
            return Identity::from_private(k);
        }
        let id = Identity::generate();
        events.push(json!({ "type": IDENTITY_EVENT, "key": hex(id.private()) }).to_string());
        id
    }

    pub fn link(&self, events: Arc<Queue<String>>) -> Result<LinkConfig> {
        let active_key = self.server.trim().to_ascii_lowercase();
        let fail_on_invalid = self.fingerprint.trim().is_empty();
        let mut map = HashMap::new();
        for (raw_server, raw_fp) in &self.trusts {
            let key = raw_server.trim().to_ascii_lowercase();
            if key.is_empty() || raw_fp.trim().is_empty() {
                continue;
            }
            match parse_fingerprint(raw_fp) {
                Ok(Some(fp)) => {
                    map.insert(key, fp);
                }
                Ok(None) => {}
                Err(e) => {
                    if fail_on_invalid && key == active_key {
                        return Err(e);
                    }
                }
            }
        }
        let token = self
            .auth_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Ok(LinkConfig::new(
            self.server.trim(),
            &self.fingerprint,
            self.name.clone(),
            self.os.clone(),
        )?
        .with_app_version(env!("CARGO_PKG_VERSION"))
        .with_auth_token(token)
        .with_store(Arc::new(EventTrust {
            map: Mutex::new(map),
            events,
        })))
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Cmd {
    SetAuthToken {
        #[serde(default)]
        token: Option<String>,
    },
    Connect {
        code: String,
        #[serde(flatten)]
        opts: ConnectOptions,
    },
    /// 已保存或同账号绑定设备的一次性请求。必须指定对方公钥，不能在这里配对。
    DeviceAction {
        code: String,
        host_key: String,
        resume: Option<ResumeToken>,
        action: DeviceAction,
    },
    RemoteFiles { sid: u32, clip: u32 },
    /// Bind before sending Open: even the first prompt goes to the local emulator.
    OpenScreen {
        sid: u32,
        term: u32,
        screen: i64,
        size: TermSize,
        resume: Option<TerminalResume>,
    },
    #[serde(untagged)]
    Session(Command),
}

pub struct Ctl {
    svc: ControllerService,
    events: Arc<Queue<String>>,
    sessions: Mutex<HashMap<u32, Arc<SessionQueue>>>,
}

impl Ctl {
    pub fn start(cfg: &LinkSettings) -> Result<Arc<Ctl>> {
        let events = Arc::new(Queue::new(256));
        let link = Arc::new(cfg.link(events.clone())?);
        let ev = events.clone();
        let report: Report = Arc::new(move |s: ServerState| {
            ev.push(json!({ "type": "server", "state": s }).to_string());
        });
        let ev = events.clone();
        let host_online: HostOnline = Arc::new(move |code: u32| {
            ev.push(json!({ "type": "hostOnline", "code": code }).to_string());
        });
        let identity = cfg.identity(&events);
        let svc =
            ControllerService::start(link, rt().handle().clone(), report, host_online, identity);
        let ev = events.clone();
        svc.set_meta_handler(Arc::new(move |api_url, account| {
            ev.push(
                json!({
                    "type": "serverMeta",
                    "apiUrl": api_url,
                    "account": account.map(|a| json!({
                        "userId": a.user_id,
                        "username": a.username,
                    })),
                })
                .to_string(),
            );
        }));
        let ev = events.clone();
        svc.set_device_status_handler(Arc::new(move |u| {
            ev.push_lossy(
                json!({
                    "type": "deviceStatus",
                    "deviceId": u.device_id,
                    "code": u.code,
                    "online": u.online,
                    "name": u.name,
                    "os": u.os,
                })
                .to_string(),
            );
        }));
        Ok(Arc::new(Ctl {
            svc,
            events,
            sessions: Mutex::default(),
        }))
    }

    pub fn poll_event(&self, timeout: Duration) -> Option<String> {
        self.events.pop(timeout)
    }

    pub fn has_session(&self, sid: u32) -> bool {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&sid)
    }

    pub fn poll_session(&self, sid: u32, timeout: Duration) -> Pop {
        let Some(q) = self
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&sid)
            .cloned()
        else {
            return Pop::Closed;
        };
        let pop = q.pop(timeout);
        if matches!(pop, Pop::Closed) {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            if map.get(&sid).is_some_and(|cur| Arc::ptr_eq(cur, &q)) {
                map.remove(&sid);
            }
        }
        pop
    }

    pub fn ack_stream(&self, sid: u32, stream: u8, seq: u32) {
        let _ = self.svc.ack(sid, stream, seq);
    }

    pub fn mic(&self, sid: u32, packet: &[u8]) {
        let _ = self.svc.mic(sid, bytes::Bytes::copy_from_slice(packet));
    }

    pub fn offer_files(
        &self,
        sid: u32,
        metas: Vec<crate::files::FileMeta>,
        fds: &[i32],
    ) -> Result<(), Problem> {
        let provider = crate::files::FdFiles::from_fds(metas, fds);
        if provider.is_empty() {
            Ok(())
        } else {
            self.svc.offer_files(sid, Arc::new(provider))
        }
    }

    pub fn call(&self, json: &str) -> String {
        let cmd: Cmd = match serde_json::from_str(json) {
            Ok(c) => c,
            Err(e) => return err(Problem::failed(format!("bad command: {e}"))),
        };
        let r = match cmd {
            Cmd::SetAuthToken { token } => {
                let norm = token
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                self.svc.set_auth_token(norm);
                Ok(())
            }
            Cmd::Connect { code, opts } => return self.connect(&code, opts),
            Cmd::DeviceAction {
                code,
                host_key,
                resume,
                action,
            } => {
                return match rt().block_on(self.svc.device_action(&code, &host_key, resume, action))
                {
                    Ok(status) => json!({ "ok": status }).to_string(),
                    Err(p) => err(p),
                };
            }
            Cmd::OpenScreen {
                sid,
                term,
                screen,
                size,
                resume,
            } => {
                let Some(screen) = crate::terminal::lookup(screen) else {
                    return err(Problem::failed("terminal screen closed"));
                };
                let Some(queue) = self
                    .sessions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&sid)
                    .cloned()
                else {
                    return err(Problem::failed("the session has ended"));
                };
                queue.bind(term, &screen);
                self.svc.command(Command::TerminalOpen {
                    sid,
                    term,
                    size,
                    resume,
                })
            }
            Cmd::RemoteFiles { sid, clip } => {
                return match self.svc.remote_files(sid, clip) {
                    Ok(o) => json!({ "ok": crate::files::register(o) }).to_string(),
                    Err(p) => err(p),
                };
            }
            Cmd::Session(c) => {
                if let Command::TerminalClose { sid, term } = c
                    && let Some(q) = self
                        .sessions
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&sid)
                {
                    q.unbind(term);
                }
                if let Command::Disconnect { sid } = c
                    && let Some(q) = self
                        .sessions
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&sid)
                {
                    q.close();
                }
                self.svc.command(c)
            }
        };
        match r {
            Ok(()) => json!({ "ok": null }).to_string(),
            Err(p) => err(p),
        }
    }

    fn connect(&self, code: &str, opts: ConnectOptions) -> String {
        let queue = Arc::new(SessionQueue::default());
        let result = rt().block_on(
            self.svc
                .connect(code, opts, queue.clone(), Frontend::Browser),
        );
        match result {
            Ok(info) => {
                self.sessions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(info.sid, queue);
                json!({ "ok": info }).to_string()
            }
            Err(p) => err(p),
        }
    }
}

impl Drop for Ctl {
    fn drop(&mut self) {
        self.events.close();
        for (_, q) in self.sessions.lock().unwrap_or_else(|e| e.into_inner()).drain() {
            q.close();
        }
    }
}

fn err(p: Problem) -> String {
    json!({ "err": p }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_parse() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../airhand-link/tests/protocol.json")).unwrap();
        for c in fixture["commands"].as_array().unwrap() {
            let parsed: Cmd =
                serde_json::from_value(c.clone()).unwrap_or_else(|e| panic!("{c}: {e}"));
            assert!(matches!(parsed, Cmd::Session(_)), "{c}");
        }

        let mut connect = fixture["connectOptions"].clone();
        connect["cmd"] = json!("connect");
        connect["code"] = json!("123 456");
        let Cmd::Connect { code, opts } = serde_json::from_value(connect).unwrap() else {
            panic!("not a connect");
        };
        assert_eq!(code, "123 456");
        assert_eq!(
            opts,
            serde_json::from_value::<ConnectOptions>(fixture["connectOptions"].clone()).unwrap()
        );
        assert!(opts.audio && opts.resume.is_some_and(|r| r[15] == 16));
        let c: Cmd = serde_json::from_str(r#"{"cmd":"connect","code":"123456"}"#).unwrap();
        assert!(matches!(c, Cmd::Connect { opts, .. } if opts == ConnectOptions::default()));
    }

    #[test]
    fn device_actions_are_typed_and_require_a_host_key() {
        let mut cmd = json!({
            "cmd": "deviceAction", "code": "123456", "hostKey": "ab".repeat(32), "action": "lockScreen",
        });
        assert!(matches!(
            serde_json::from_value::<Cmd>(cmd.clone()).unwrap(),
            Cmd::DeviceAction {
                action: DeviceAction::LockScreen,
                resume: None,
                ..
            }
        ));
        cmd["action"] = json!("unknown");
        assert!(serde_json::from_value::<Cmd>(cmd.clone()).is_err());
        cmd["action"] = json!("shutdown");
        cmd["hostKey"] = json!(null);
        assert!(serde_json::from_value::<Cmd>(cmd).is_err());
    }

    #[test]
    fn bad_config_is_an_error() {
        let cfg = LinkSettings {
            server: "127.0.0.1:4433".into(),
            fingerprint: "zz".into(),
            trusts: HashMap::new(),
            name: String::new(),
            os: String::new(),
            identity: None,
            auth_token: None,
        };
        assert!(cfg.link(Arc::new(Queue::new(4))).is_err());
    }

    #[test]
    fn learned_fingerprint_roundtrip() {
        let cfg: LinkSettings = serde_json::from_str(&format!(
            r#"{{"server":" relay:4433 ","fingerprint":"","trusts":{{"relay:4433":"{}"}}}}"#,
            "ab".repeat(32)
        ))
        .unwrap();
        let events = Arc::new(Queue::new(4));
        let link = cfg.link(events.clone()).unwrap();
        assert!(!link.pinned());
        let airhand_link::net::Trust::FirstUse(store) = &link.trust else {
            panic!("expected trust on first use");
        };
        assert_eq!(store.load("relay:4433"), Some([0xab; 32]));
        assert_eq!(store.load("other:4433"), None);
        store.save("other:4433", [1; 32]);
        let e: serde_json::Value =
            serde_json::from_str(&events.pop(Duration::ZERO).unwrap()).unwrap();
        assert_eq!(
            e,
            json!({ "type": "serverTrust", "server": "other:4433", "fp": "01".repeat(32) })
        );
        let old: LinkSettings =
            serde_json::from_str(r#"{"server":"relay:4433","fingerprint":""}"#).unwrap();
        assert!(old.trusts.is_empty());
    }

    #[test]
    fn auth_token_and_set_auth_token_command_parse() {
        let cfg: LinkSettings = serde_json::from_str(
            r#"{"server":"127.0.0.1:4433","fingerprint":"","authToken":" ahs_tok "}"#,
        )
        .unwrap();
        let link = cfg.link(Arc::new(Queue::new(4))).unwrap();
        assert_eq!(link.auth_token.as_deref(), Some("ahs_tok"));

        let cmd: Cmd =
            serde_json::from_str(r#"{"cmd":"setAuthToken","token":"ahs_next"}"#).unwrap();
        assert!(matches!(cmd, Cmd::SetAuthToken { token: Some(ref t) } if t == "ahs_next"));
        let clear: Cmd = serde_json::from_str(r#"{"cmd":"setAuthToken","token":null}"#).unwrap();
        assert!(matches!(clear, Cmd::SetAuthToken { token: None }));
    }

    #[test]
    fn invalid_code() {
        let ctl = Ctl::start(&LinkSettings {
            server: "127.0.0.1:1".into(),
            fingerprint: String::new(),
            trusts: HashMap::new(),
            name: "test".into(),
            os: "test".into(),
            identity: Some("11".repeat(32)),
            auth_token: None,
        })
        .unwrap();
        let set_tok: serde_json::Value =
            serde_json::from_str(&ctl.call(r#"{"cmd":"setAuthToken","token":"ahs_1"}"#)).unwrap();
        assert_eq!(set_tok, json!({ "ok": null }));
        let r: serde_json::Value = serde_json::from_str(&ctl.call(
            r#"{"cmd":"connect","code":"12","resume":null,"settings":{"fps":30,"bitrateKbps":4000,"maxShort":1080,"adaptive":true,"codec":"h264"},"audio":false}"#,
        ))
        .unwrap();
        assert_eq!(r, json!({ "err": { "kind": "invalidCode" } }));
        let r: serde_json::Value =
            serde_json::from_str(&ctl.call(r#"{"cmd":"keyframe","sid":9}"#)).unwrap();
        assert_eq!(r, json!({ "err": { "kind": "noSession" } }));
        let e: serde_json::Value =
            serde_json::from_str(&ctl.poll_event(Duration::from_secs(5)).unwrap()).unwrap();
        assert_eq!(
            e,
            json!({ "type": "server", "state": { "state": "connecting" } })
        );
    }

    #[test]
    fn virtual_display_and_clipboard_sync_commands_parse() {
        let connect: Cmd = serde_json::from_str(
            r#"{"cmd":"connect","code":"123456","virtualDisplay":{"on":true,"width":2560,"height":1440}}"#,
        )
        .unwrap();
        assert!(matches!(
            connect,
            Cmd::Connect { code, opts }
                if code == "123456"
                    && opts.virtual_display
                        == Some(airhand_proto::session::VirtualDisplayConfig {
                            on: true,
                            width: 2560,
                            height: 1440,
                            scale: None,
                            position: None,
                        })
        ));

        let vd: Cmd = serde_json::from_str(
            r#"{"cmd":"virtualDisplay","sid":3,"on":true,"width":1920,"height":1080}"#,
        )
        .unwrap();
        assert!(matches!(
            vd,
            Cmd::Session(Command::VirtualDisplay {
                sid: 3,
                on: true,
                width: 1920,
                height: 1080,
                scale: None,
                position: None,
            })
        ));

        let cs: Cmd =
            serde_json::from_str(r#"{"cmd":"clipboardSync","sid":3,"enabled":false}"#).unwrap();
        assert!(matches!(
            cs,
            Cmd::Session(Command::ClipboardSync {
                sid: 3,
                enabled: false,
            })
        ));
    }

    #[test]
    fn trusts_map_retains_multiple_hosts() {
        let fp_a = "aa".repeat(32);
        let fp_b = "bb".repeat(32);
        let cfg: LinkSettings = serde_json::from_str(&format!(
            r#"{{
                "server": "RelayA.example:4433",
                "fingerprint": "",
                "trusts": {{
                    "relaya.example:4433": "{fp_a}",
                    "relayb.example:4433": "{fp_b}"
                }}
            }}"#
        ))
        .unwrap();
        let link = cfg.link(Arc::new(Queue::new(4))).unwrap();
        let airhand_link::net::Trust::FirstUse(store) = &link.trust else {
            panic!("expected trust on first use");
        };
        assert_eq!(store.load("relaya.example:4433"), Some([0xaa; 32]));
        assert_eq!(store.load("RELAYB.EXAMPLE:4433"), Some([0xbb; 32]));

        let bad_active: LinkSettings = serde_json::from_str(
            r#"{
                "server": "relaya.example:4433",
                "fingerprint": "",
                "trusts": { "relaya.example:4433": "not-hex" }
            }"#,
        )
        .unwrap();
        assert!(bad_active.link(Arc::new(Queue::new(4))).is_err());
    }

    #[test]
    fn poll_session_returns_closed_and_reaps_closed_queue() {
        let ctl = Ctl::start(&LinkSettings {
            server: "127.0.0.1:1".into(),
            fingerprint: String::new(),
            trusts: HashMap::new(),
            name: "test".into(),
            os: "test".into(),
            identity: Some("11".repeat(32)),
            auth_token: None,
        })
        .unwrap();
        assert!(matches!(ctl.poll_session(999, Duration::ZERO), Pop::Closed));

        let q = Arc::new(SessionQueue::default());
        ctl.sessions.lock().unwrap().insert(42, q.clone());
        assert!(ctl.has_session(42));
        assert!(matches!(ctl.poll_session(42, Duration::ZERO), Pop::Timeout));
        assert!(ctl.has_session(42));

        q.close();
        assert!(matches!(ctl.poll_session(42, Duration::ZERO), Pop::Closed));
        assert!(!ctl.has_session(42));
    }
}
