use std::sync::Arc;

use airhand_link::host::{Admitted, Gate, Pairing, PairingState, PairingStore};
use airhand_link::secure::{Identity, PairingAttempt, hex};
use airhand_proto::handshake::PublicKey;
use tracing::{info, warn};

use crate::config;
use crate::status::StatusHub;

pub struct DesktopGate {
    identity: Identity,
    pairing: Pairing,
    hub: StatusHub,
    same_account: std::sync::atomic::AtomicBool,
}

struct ConfigStore(StatusHub);

impl PairingStore for ConfigStore {
    fn changed(&self, state: &PairingState) {
        if let Err(e) = config::save_pairing_state(state) {
            warn!("can't save the pairing state: {e:#}");
        }
        publish(&self.0, state);
    }
}

fn publish(hub: &StatusHub, state: &PairingState) {
    let pairing = Some(state.code.clone());
    let (locked, paired) = (state.locked, state.paired.len());
    let updated_at = config::pairing_updated_at();
    hub.send_if_modified(|s| {
        let changed = s.host.pairing != pairing
            || s.host.pairing_locked != locked
            || s.host.paired != paired
            || s.host.pairing_updated_at != updated_at;
        s.host.pairing = pairing;
        s.host.pairing_locked = locked;
        s.host.paired = paired;
        s.host.pairing_updated_at = updated_at;
        changed
    });
}

impl DesktopGate {
    pub fn load(hub: StatusHub) -> Arc<Self> {
        let saved = config::host_security();
        let identity = match saved.key {
            Some(k) => Identity::from_private(k),
            None => {
                let id = Identity::generate();
                if let Err(e) = config::save_host_key(id.private()) {
                    warn!(
                        "can't save this computer's identity ({e:#}); controllers will see a new one after a restart"
                    );
                }
                info!(key = %hex(id.public()), "created this computer's end-to-end identity");
                id
            }
        };
        let pairing = Pairing::new(Some(saved.pairing), ConfigStore(hub.clone()));
        let state = pairing.state();
        let bound = config::host_binding(&config::link().server).is_some();
        let pub_hex = hex(identity.public());
        info!(key = %pub_hex, paired = state.paired.len(), bound, "host identity loaded");
        hub.send_modify(|s| s.host.host_key = Some(pub_hex));
        publish(&hub, &state);
        Arc::new(Self {
            identity,
            pairing,
            hub,
            same_account: std::sync::atomic::AtomicBool::new(bound),
        })
    }

    pub fn set_same_account(&self, allow: bool) {
        self.same_account
            .store(allow, std::sync::atomic::Ordering::Release);
    }

    pub fn public_key_hex(&self) -> String {
        hex(self.identity.public())
    }

    pub fn new_pairing_code(&self) {
        self.pairing.new_code();
    }

    pub fn forget_paired(&self) {
        self.pairing.forget();
    }

    pub fn reset(&self) {
        self.pairing.reset();
    }

    pub fn admitted(&self, session_id: u64, ip: std::net::IpAddr, a: &Admitted) {
        self.hub.send_modify(|s| {
            s.host.controllers.push(crate::status::Controller {
                session_id,
                peer: airhand_proto::signal::Peer {
                    name: a.name.clone(),
                    ip,
                },
                safety: Some(a.safety.clone()),
                terminal: a.mode == airhand_proto::handshake::SessionMode::Terminal,
                application: a.mode == airhand_proto::handshake::SessionMode::Application,
                view_only: a.mode == airhand_proto::handshake::SessionMode::ViewOnly,
            });
        });
    }
}

impl Gate for DesktopGate {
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
        self.same_account.load(std::sync::atomic::Ordering::Acquire)
    }

    fn terminal(&self) -> bool {
        super::terminal::allowed()
    }

    #[cfg(windows)]
    fn application(&self) -> bool {
        super::capture::window::supported()
    }

    fn view_only_policy(&self) -> Option<tokio::sync::watch::Receiver<bool>> {
        Some(crate::client_settings::FORCE_VIEW_ONLY.subscribe())
    }

    fn incoming_policy(&self) -> airhand_link::host::IncomingPolicy {
        crate::client_settings::current_incoming_policy()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_link::host::pairing::MAX_FAILURES;

    #[tokio::test]
    async fn reserved_pairing_budget_rejects_a_real_handshake_without_publishing_a_controller() {
        use airhand_link::secure::{
            InitiatorParams, ResponderParams, controller_intro, initiate, respond,
        };
        let hub = crate::status::new_hub();
        let gate = DesktopGate::load(hub.clone());
        let reserved: Vec<_> = (0..MAX_FAILURES)
            .map(|_| gate.begin_pairing().unwrap())
            .collect();
        let code = reserved[0].code().to_string();
        assert_eq!(hub.borrow().host.pairing.as_deref(), Some(code.as_str()));
        let me = Identity::generate();
        let intro = controller_intro(
            "unverified",
            "test",
            Default::default(),
            false,
            Vec::new(),
            false,
        );
        let (a, b) = tokio::io::duplex(65536);
        let (mut ar, mut aw) = tokio::io::split(a);
        let (br, mut bw) = tokio::io::split(b);
        let (initiator, init) = initiate(InitiatorParams {
            code: 123456,
            me: &me,
            host_key: None,
            pairing: Some(&code),
            intro: &intro,
        })
        .unwrap();
        let (controller, host) = tokio::join!(
            initiator.finish(&mut ar, &mut aw),
            respond(
                &init,
                &mut bw,
                async { Ok(br) },
                ResponderParams {
                    code: 123456,
                    gate: &*gate,
                    same_account: false,
                }
            ),
        );
        let error = controller
            .err()
            .expect("a sixth concurrent attempt must be refused");
        assert_eq!(
            error.downcast_ref::<airhand_link::Problem>(),
            Some(&airhand_link::Problem::PairingUnavailable)
        );
        assert!(host.is_err());
        assert!(hub.borrow().host.controllers.is_empty());
        drop(reserved);
        assert!(hub.borrow().host.pairing_locked);
        gate.new_pairing_code();
        assert!(!hub.borrow().host.pairing_locked);
        assert_ne!(hub.borrow().host.pairing.as_deref(), Some(code.as_str()));
    }

    #[test]
    fn the_tray_follows_the_pairing_state() {
        let hub = crate::status::new_hub();
        let gate = DesktopGate::load(hub.clone());
        let key = *Identity::generate().public();
        assert!(gate.begin_pairing().unwrap().complete(key, "PC"));
        assert!(gate.is_known(&key));
        assert_eq!(hub.borrow().host.paired, 1);
        gate.reset();
        assert!(!gate.is_known(&key));
        assert_eq!(hub.borrow().host.paired, 0);
    }
}
