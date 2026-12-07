use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_link::controller::{Command, ConnectOptions, ControllerService, Frontend, HostOnline};
use airhand_link::net::{MemoryTrust, Report, TrustStore, format_fingerprint, parse_fingerprint};
use airhand_link::secure::{Identity, hex, unhex32};
use airhand_link::{LinkConfig, Problem, ServerState};
use anyhow::Result;
use serde::Deserialize;
use serde_json::json;

use crate::queue::Queue;
use crate::rt::rt;
use crate::session_queue::SessionQueue;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkSettings {
    pub server: String,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub trust: Option<Learned>,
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

#[derive(Debug, Deserialize)]
pub struct Learned {
    pub server: String,
    pub fp: String,
}

pub const TRUST_EVENT: &str = "serverTrust";

struct EventTrust {
    mem: MemoryTrust,
    events: Arc<Queue<String>>,
}

impl TrustStore for EventTrust {
    fn load(&self, server: &str) -> Option<[u8; 32]> {
        self.mem.load(server)
    }

    fn save(&self, server: &str, fp: [u8; 32]) {
        self.mem.save(server, fp);
        self.events.push(
            json!({ "type": TRUST_EVENT, "server": server, "fp": format_fingerprint(&fp) })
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
        let learned = self.trust.as_ref().and_then(|t| {
            let fp = parse_fingerprint(&t.fp).ok()??;
            Some((t.server.trim(), fp))
        });
        let mem = match learned {
            Some((server, fp)) => MemoryTrust::with(server, Some(fp)),
            None => MemoryTrust::default(),
        };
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
        .with_store(Arc::new(EventTrust { mem, events })))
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
    RemoteFiles { sid: u32, clip: u32 },
    OfferFiles {
        sid: u32,
        files: Vec<crate::files::FdFile>,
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
            ev.push(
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
        self.sessions.lock().unwrap().contains_key(&sid)
    }

    pub fn poll_session(&self, sid: u32, timeout: Duration) -> Option<Vec<u8>> {
        let q = self.sessions.lock().unwrap().get(&sid).cloned()?;
        q.pop(timeout)
    }

    pub fn ack(&self, sid: u32, seq: u32) {
        let _ = self.svc.ack(sid, 0, seq);
    }

    pub fn mic(&self, sid: u32, packet: &[u8]) {
        let _ = self.svc.mic(sid, bytes::Bytes::copy_from_slice(packet));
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
            Cmd::RemoteFiles { sid, clip } => {
                return match self.svc.remote_files(sid, clip) {
                    Ok(o) => json!({ "ok": crate::files::register(o) }).to_string(),
                    Err(p) => err(p),
                };
            }
            Cmd::OfferFiles { sid, files } => {
                let provider = crate::files::FdFiles::new(files);
                if provider.is_empty() {
                    Ok(())
                } else {
                    self.svc.offer_files(sid, Arc::new(provider))
                }
            }
            Cmd::Session(c) => {
                if let Command::Disconnect { sid } = c
                    && let Some(q) = self.sessions.lock().unwrap().remove(&sid)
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
                self.sessions.lock().unwrap().insert(info.sid, queue);
                json!({ "ok": info }).to_string()
            }
            Err(p) => err(p),
        }
    }
}

impl Drop for Ctl {
    fn drop(&mut self) {
        self.events.close();
        for (_, q) in self.sessions.lock().unwrap().drain() {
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
    fn bad_config_is_an_error() {
        let cfg = LinkSettings {
            server: "127.0.0.1:4433".into(),
            fingerprint: "zz".into(),
            trust: None,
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
            r#"{{"server":" relay:4433 ","fingerprint":"","trust":{{"server":"relay:4433","fp":"{}"}}}}"#,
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
        assert!(old.trust.is_none());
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
            trust: None,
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
}
