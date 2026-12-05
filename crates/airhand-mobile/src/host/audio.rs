use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use airhand_link::host::Outbox;
use airhand_proto::media::{self, AudioHeader};
use airhand_proto::session::{HostMsg, Notice};
use bytes::Bytes;
use serde_json::json;
use tokio::sync::mpsc;
use tracing::{debug, info};

use crate::queue::Queue;

pub const QUEUE: usize = 16;

const GAP: Duration = Duration::from_millis(100);

pub struct AudioHub {
    st: Mutex<State>,
    events: Arc<Queue<String>>,
}

#[derive(Default)]
struct State {
    subs: HashMap<u64, Sub>,
    failure: Option<String>,
}

struct Sub {
    tx: mpsc::Sender<Bytes>,
    ctl: Outbox,
    seq: u32,
    last: Option<Instant>,
}

impl AudioHub {
    pub fn new(events: Arc<Queue<String>>) -> Self {
        Self {
            st: Mutex::default(),
            events,
        }
    }

    fn report_active(&self, active: bool) {
        info!(active, "audio wanted");
        self.events
            .push(json!({ "type": "audio", "active": active }).to_string());
    }

    pub fn subscribe(&self, id: u64, tx: mpsc::Sender<Bytes>, ctl: Outbox) {
        let mut st = self.st.lock().unwrap();
        if let Some(detail) = &st.failure {
            let _ = ctl.send(&HostMsg::Notice(Some(Notice::AudioFailed {
                detail: detail.clone(),
            })));
        }
        let first = st.subs.is_empty();
        st.subs.insert(
            id,
            Sub {
                tx,
                ctl,
                seq: 0,
                last: None,
            },
        );
        drop(st);
        if first {
            self.report_active(true);
        }
    }

    pub fn unsubscribe(&self, id: u64) {
        let mut st = self.st.lock().unwrap();
        let removed = st.subs.remove(&id).is_some();
        let empty = st.subs.is_empty();
        drop(st);
        if removed && empty {
            self.report_active(false);
        }
    }

    pub fn push(&self, data: &[u8], capture_us: u64) {
        let mut st = self.st.lock().unwrap();
        let now = Instant::now();
        for (id, s) in st.subs.iter_mut() {
            let start = s.last.is_none_or(|t| now.duration_since(t) > GAP);
            s.last = Some(now);
            s.seq = s.seq.wrapping_add(1);
            let header = AudioHeader {
                seq: s.seq,
                start,
                capture_us,
            };
            let packet = Bytes::from(media::frame(&header.encode(), &[data]));
            if s.tx.try_send(packet).is_err() {
                debug!(session = id, "audio queue full, dropping a packet");
            }
        }
    }

    pub fn set_failure(&self, failure: Option<String>) {
        let mut st = self.st.lock().unwrap();
        if st.failure == failure {
            return;
        }
        st.failure = failure.clone();
        let notice = Outbox::encode(&HostMsg::Notice(Some(match failure {
            Some(detail) => Notice::AudioFailed { detail },
            None => Notice::AudioRecovered,
        })));
        for s in st.subs.values() {
            let _ = s.ctl.send_encoded(notice.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_link::host::queue::{self, LaneReceiver};
    use airhand_proto::framing;

    fn notice(rx: &mut LaneReceiver) -> Notice {
        let b = rx.try_recv().unwrap();
        match framing::decode_known::<HostMsg>(&b[framing::PREFIX..]).unwrap() {
            HostMsg::Notice(Some(n)) => n,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn start_flag_and_failures() {
        let events = Arc::new(Queue::new(16));
        let hub = AudioHub::new(events.clone());
        let (tx, mut rx) = mpsc::channel(QUEUE);
        let (ctl_tx, mut ctl_rx, _bulk) = queue::channel();
        hub.subscribe(1, tx, ctl_tx);
        assert_eq!(
            events.pop(Duration::ZERO).unwrap(),
            r#"{"active":true,"type":"audio"}"#
        );
        hub.push(&[1, 2], 10);
        hub.push(&[3], 20);
        let p = rx.try_recv().unwrap();
        let a = AudioHeader::decode(&p[4..]).unwrap();
        assert!(a.start);
        assert_eq!((a.seq, a.capture_us), (1, 10));
        assert_eq!(media::payload(&p[4..]), Some(&[1, 2][..]));
        let b = AudioHeader::decode(&rx.try_recv().unwrap()[4..]).unwrap();
        assert!(!b.start);
        assert_eq!(b.seq, 2);

        hub.set_failure(Some("no permission".into()));
        assert!(matches!(notice(&mut ctl_rx), Notice::AudioFailed { .. }));
        let (tx2, _rx2) = mpsc::channel(QUEUE);
        let (ctl2_tx, mut ctl2_rx, _bulk2) = queue::channel();
        hub.subscribe(2, tx2, ctl2_tx);
        assert!(matches!(notice(&mut ctl2_rx), Notice::AudioFailed { .. }));
        hub.set_failure(None);
        assert!(matches!(notice(&mut ctl_rx), Notice::AudioRecovered));
        assert!(rx.try_recv().is_err());

        hub.unsubscribe(1);
        assert!(events.pop(Duration::ZERO).is_none());
        hub.unsubscribe(2);
        assert_eq!(
            events.pop(Duration::ZERO).unwrap(),
            r#"{"active":false,"type":"audio"}"#
        );
    }
}
