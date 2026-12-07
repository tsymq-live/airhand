use std::sync::Mutex;

use airhand_proto::handshake::PublicKey;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::secure::{PairingAttempt, hex, unhex32};

pub const MAX_FAILURES: u32 = 5;

pub const MAX_PAIRED: usize = 64;

const MAX_NAME: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paired {
    pub key: String,
    pub name: String,
    pub since: i64,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PairingState {
    pub code: String,
    pub locked: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub failures: u32,
    pub paired: Vec<Paired>,
}

pub trait PairingStore: Send + Sync + 'static {
    fn changed(&self, state: &PairingState);
}

pub struct Pairing {
    state: Mutex<Inner>,
    store: Box<dyn PairingStore>,
}

struct Inner {
    saved: PairingState,
    pending: u32,
    code_gen: u64,
    trust_gen: u64,
}

fn new_code() -> String {
    format!("{:06}", rand::random_range(0..1_000_000u32))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn sanitize(saved: Option<PairingState>) -> (Option<String>, bool, u32, Vec<Paired>) {
    let Some(s) = saved else {
        return (None, false, 0, Vec::new());
    };
    let code = airhand_proto::parse_pairing(&s.code);
    let mut paired: Vec<Paired> = s
        .paired
        .into_iter()
        .filter_map(|p| {
            let key = p.key.trim().to_ascii_lowercase();
            unhex32(&key)?;
            Some(Paired {
                key,
                name: p.name.chars().take(MAX_NAME).collect(),
                since: p.since,
            })
        })
        .collect();
    let extra = paired.len().saturating_sub(MAX_PAIRED);
    paired.drain(..extra);
    let failures = s.failures.min(MAX_FAILURES);
    (code, s.locked, failures, paired)
}

impl Pairing {
    pub fn new(saved: Option<PairingState>, store: impl PairingStore) -> Self {
        let (code, locked, failures, paired) = sanitize(saved);
        let fresh = code.is_none();
        let failures = if fresh { 0 } else { failures };
        let locked = !fresh && (locked || failures >= MAX_FAILURES);
        let pairing = Self {
            state: Mutex::new(Inner {
                saved: PairingState {
                    code: code.unwrap_or_else(new_code),
                    locked,
                    failures,
                    paired,
                },
                pending: 0,
                code_gen: 0,
                trust_gen: 0,
            }),
            store: Box::new(store),
        };
        if fresh {
            let st = pairing.lock();
            pairing.store.changed(&st.saved);
        }
        pairing
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn state(&self) -> PairingState {
        self.lock().saved.clone()
    }

    pub fn new_code(&self) {
        let mut st = self.lock();
        st.saved.code = new_code();
        st.saved.locked = false;
        st.saved.failures = 0;
        st.pending = 0;
        st.code_gen += 1;
        st.trust_gen += 1;
        self.store.changed(&st.saved);
        info!("new pairing code");
    }

    pub fn forget(&self) {
        let mut st = self.lock();
        st.saved.paired.clear();
        st.trust_gen += 1;
        self.store.changed(&st.saved);
        info!("forgot all paired controllers");
    }

    pub fn reset(&self) {
        let mut st = self.lock();
        st.saved = PairingState {
            code: new_code(),
            locked: false,
            failures: 0,
            paired: Vec::new(),
        };
        st.pending = 0;
        st.code_gen += 1;
        st.trust_gen += 1;
        self.store.changed(&st.saved);
        info!("new pairing code, forgot all paired controllers");
    }

    pub fn begin(&self) -> Option<Box<dyn PairingAttempt + '_>> {
        let mut st = self.lock();
        if st.saved.locked || st.saved.failures.saturating_add(st.pending) >= MAX_FAILURES {
            return None;
        }
        st.pending += 1;
        Some(Box::new(Attempt {
            pairing: self,
            code: st.saved.code.clone(),
            code_gen: st.code_gen,
            trust_gen: st.trust_gen,
            completed: false,
        }))
    }

    pub fn is_known(&self, key: &PublicKey) -> bool {
        let k = hex(key);
        self.lock().saved.paired.iter().any(|p| p.key == k)
    }

    #[cfg(test)]
    fn pending(&self) -> u32 {
        self.lock().pending
    }
}

struct Attempt<'a> {
    pairing: &'a Pairing,
    code: String,
    code_gen: u64,
    trust_gen: u64,
    completed: bool,
}

impl PairingAttempt for Attempt<'_> {
    fn code(&self) -> &str {
        &self.code
    }

    fn complete(mut self: Box<Self>, key: PublicKey, name: &str) -> bool {
        let mut st = self.pairing.lock();
        if st.code_gen != self.code_gen || st.trust_gen != self.trust_gen || st.saved.locked {
            return false;
        }
        st.pending = st.pending.saturating_sub(1);
        self.completed = true;
        let k = hex(&key);
        let paired = &mut st.saved.paired;
        paired.retain(|p| p.key != k);
        paired.push(Paired {
            key: k,
            name: name.chars().take(MAX_NAME).collect(),
            since: now_ms(),
        });
        let extra = paired.len().saturating_sub(MAX_PAIRED);
        paired.drain(..extra);
        st.saved.failures = 0;
        self.pairing.store.changed(&st.saved);
        true
    }
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let mut st = self.pairing.lock();
        if st.code_gen != self.code_gen {
            return;
        }
        st.pending = st.pending.saturating_sub(1);
        if st.saved.locked {
            return;
        }
        st.saved.failures = st.saved.failures.saturating_add(1).min(MAX_FAILURES);
        warn!(
            failures = st.saved.failures,
            "a pairing attempt did not complete"
        );
        if st.saved.failures >= MAX_FAILURES {
            st.saved.locked = true;
        }
        self.pairing.store.changed(&st.saved);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secure::Identity;
    use std::sync::Arc;

    #[derive(Clone, Default)]
    struct Saved(Arc<Mutex<Vec<PairingState>>>);

    impl PairingStore for Saved {
        fn changed(&self, state: &PairingState) {
            self.0.lock().unwrap().push(state.clone());
        }
    }

    impl Saved {
        fn last(&self) -> PairingState {
            self.0.lock().unwrap().last().cloned().unwrap()
        }
        fn count(&self) -> usize {
            self.0.lock().unwrap().len()
        }
    }

    fn key() -> PublicKey {
        *Identity::generate().public()
    }

    #[test]
    fn loads_or_creates_the_state() {
        let store = Saved::default();
        let p = Pairing::new(None, store.clone());
        assert_eq!(store.count(), 1);
        assert_eq!(store.last(), p.state());
        assert_eq!(p.state().code.len(), airhand_proto::PAIRING_DIGITS);

        let good = hex(&key());
        let saved = PairingState {
            code: "482 913".into(),
            locked: true,
            failures: 0,
            paired: vec![
                Paired {
                    key: good.to_ascii_uppercase(),
                    name: "x".repeat(100),
                    since: 1,
                },
                Paired {
                    key: "not a key".into(),
                    name: "bad".into(),
                    since: 2,
                },
            ],
        };
        let store = Saved::default();
        let p = Pairing::new(Some(saved.clone()), store.clone());
        assert_eq!(store.count(), 0, "nothing changed, nothing to save");
        let s = p.state();
        assert_eq!((s.code.as_str(), s.locked), ("482913", true));
        assert_eq!(s.paired.len(), 1);
        assert_eq!(s.paired[0].key, good);
        assert_eq!(s.paired[0].name.chars().count(), MAX_NAME);
        assert!(p.begin().is_none(), "paused pairing stays paused");

        let p = Pairing::new(
            Some(PairingState {
                code: "12".into(),
                ..saved
            }),
            store.clone(),
        );
        assert!(!p.state().locked);
        assert_eq!(store.last(), p.state());
        assert_eq!(p.state().paired.len(), 1);
    }

    #[test]
    fn failures_persist_across_restarts_and_forget_keeps_pending_budget() {
        let store = Saved::default();
        let p = Pairing::new(None, store.clone());
        for _ in 0..(MAX_FAILURES - 1) {
            drop(p.begin().unwrap());
        }
        assert_eq!(p.state().failures, MAX_FAILURES - 1);
        assert!(!p.state().locked);
        assert_eq!(store.last().failures, MAX_FAILURES - 1);

        let restored = Pairing::new(Some(p.state()), Saved::default());
        assert_eq!(restored.state().failures, MAX_FAILURES - 1);
        drop(restored.begin().unwrap());
        assert!(restored.state().locked);
        assert!(restored.begin().is_none());

        let p2 = Pairing::new(None, Saved::default());
        let inflight = p2.begin().unwrap();
        p2.forget();
        assert_eq!(p2.pending(), 1);
        drop(inflight);
        assert_eq!(p2.pending(), 0);
        assert_eq!(p2.state().failures, 1);
    }

    #[test]
    fn wrong_codes_pause_pairing_until_a_new_code() {
        let store = Saved::default();
        let p = Pairing::new(None, store.clone());
        let attempts: Vec<_> = (0..MAX_FAILURES).map(|_| p.begin().unwrap()).collect();
        assert_eq!(attempts[0].code(), p.state().code);
        assert!(
            p.begin().is_none(),
            "in-flight attempts already reserve the budget"
        );
        drop(attempts);
        assert!(p.begin().is_none());
        assert!(p.state().locked);
        assert!(store.last().locked, "the pause is saved");
        p.new_code();
        assert!(!p.state().locked);
        assert!(!store.last().locked);

        let stale = p.begin().unwrap();
        p.new_code();
        let k = key();
        assert!(!stale.complete(k, "stale"));
        assert!(!p.is_known(&k));
        assert!(p.begin().unwrap().complete(k, "PC"));
        assert!(p.is_known(&k));
        assert_eq!(store.last().paired[0].name, "PC");
        let stale = p.begin().unwrap();
        p.forget();
        assert!(!stale.complete(k, "stale"));
        assert!(!p.is_known(&k));
        assert!(p.begin().unwrap().complete(k, "PC"));
        let code = p.state().code;
        let stale = p.begin().unwrap();
        p.reset();
        assert!(!stale.complete(k, "stale"));
        assert!(!p.is_known(&k));
        assert_ne!(p.state().code, code);
        assert_eq!(p.pending(), 0);
        assert!(store.last().paired.is_empty());
    }

    #[test]
    fn paired_controllers_are_deduplicated_and_bounded() {
        let p = Pairing::new(None, Saved::default());
        let first = key();
        assert!(p.begin().unwrap().complete(first, "a"));
        assert!(p.begin().unwrap().complete(first, "b"));
        assert_eq!(p.state().paired.len(), 1);
        assert_eq!(p.state().paired[0].name, "b");
        for _ in 0..MAX_PAIRED {
            assert!(p.begin().unwrap().complete(key(), "x"));
        }
        assert_eq!(p.state().paired.len(), MAX_PAIRED);
        assert!(!p.is_known(&first));
    }
}
