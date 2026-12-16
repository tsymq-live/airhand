use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_proto::minicbor::Encode;
use bytes::Bytes;
use quinn::{Connection, SendDatagramError, SendStream};
use tokio::sync::{mpsc, watch};
use tracing::debug;

use crate::lanes::Via;
use crate::secure::Sealer;

const MIRROR_QUEUE: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    #[default]
    System,
    PhysicalBypass,
}

impl PathKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::PhysicalBypass => "physical_bypass",
        }
    }
}

pub(crate) async fn send_datagram(
    conn: &Connection,
    d: Bytes,
    wait: Duration,
) -> Result<(), SendDatagramError> {
    if conn.datagram_send_buffer_space() >= d.len() {
        return conn.send_datagram(d);
    }
    match tokio::time::timeout(wait, conn.send_datagram_wait(d)).await {
        Ok(r) => r,
        Err(_) => {
            debug!("the datagram send buffer stayed full, dropped a datagram");
            Ok(())
        }
    }
}

#[derive(Clone)]
pub struct Paths(Arc<Shared>);

struct Shared {
    relay: Connection,
    state: Mutex<State>,
    broken: watch::Sender<(u64, Option<Via>)>,
}

struct State {
    direct: [Option<DirectSlot>; 2],
    media: Via,
}

impl Default for State {
    fn default() -> Self {
        Self {
            direct: [None, None],
            media: Via::Relay,
        }
    }
}

struct DirectSlot {
    conn: Connection,
    control: Option<mpsc::Sender<Bytes>>,
    kind: PathKind,
}

fn slot_index(via: Via) -> Option<usize> {
    match via {
        Via::Direct => Some(0),
        Via::DirectAlt => Some(1),
        Via::Relay => None,
    }
}

fn index_via(idx: usize) -> Via {
    if idx == 0 {
        Via::Direct
    } else {
        Via::DirectAlt
    }
}

impl Paths {
    pub fn new(relay: Connection) -> Self {
        Self(Arc::new(Shared {
            relay,
            state: Mutex::default(),
            broken: watch::Sender::new((0, None)),
        }))
    }

    pub fn relay(&self) -> &Connection {
        &self.0.relay
    }

    pub fn direct(&self) -> Option<Connection> {
        let st = self.0.state.lock().unwrap();
        if let Some(idx) = slot_index(st.media)
            && let Some(slot) = &st.direct[idx]
        {
            return Some(slot.conn.clone());
        }
        st.direct[0]
            .as_ref()
            .or(st.direct[1].as_ref())
            .map(|d| d.conn.clone())
    }

    pub fn direct_slot(&self, via: Via) -> Option<Connection> {
        let idx = slot_index(via)?;
        let st = self.0.state.lock().unwrap();
        st.direct[idx].as_ref().map(|d| d.conn.clone())
    }

    pub fn direct_slot_kind(&self, via: Via) -> Option<PathKind> {
        let idx = slot_index(via)?;
        let st = self.0.state.lock().unwrap();
        st.direct[idx].as_ref().map(|d| d.kind)
    }

    pub fn alt_direct(&self) -> Option<(Connection, PathKind)> {
        let st = self.0.state.lock().unwrap();
        let active_idx = slot_index(st.media);
        let alt_idx = match active_idx {
            Some(0) => Some(1),
            Some(1) => Some(0),
            _ => {
                if st.direct[0].is_some() && st.direct[1].is_some() {
                    Some(1)
                } else {
                    None
                }
            }
        }?;
        st.direct[alt_idx]
            .as_ref()
            .map(|d| (d.conn.clone(), d.kind))
    }

    pub fn active_direct_via(&self) -> Option<Via> {
        let st = self.0.state.lock().unwrap();
        if let Some(idx) = slot_index(st.media)
            && st.direct[idx].is_some()
        {
            return Some(st.media);
        }
        if st.direct[0].is_some() {
            Some(Via::Direct)
        } else if st.direct[1].is_some() {
            Some(Via::DirectAlt)
        } else {
            None
        }
    }

    pub fn active_direct_kind(&self) -> Option<PathKind> {
        let st = self.0.state.lock().unwrap();
        if let Some(idx) = slot_index(st.media)
            && let Some(slot) = &st.direct[idx]
        {
            return Some(slot.kind);
        }
        st.direct[0]
            .as_ref()
            .or(st.direct[1].as_ref())
            .map(|d| d.kind)
    }

    pub fn media(&self) -> Option<Connection> {
        let st = self.0.state.lock().unwrap();
        let idx = slot_index(st.media)?;
        st.direct[idx].as_ref().map(|d| d.conn.clone())
    }

    pub fn media_via(&self) -> Via {
        let st = self.0.state.lock().unwrap();
        match slot_index(st.media) {
            Some(idx) if st.direct[idx].is_some() => st.media,
            _ => Via::Relay,
        }
    }

    pub fn media_is_direct(&self) -> bool {
        self.media_via().is_direct()
    }

    #[cfg(test)]
    pub(crate) fn attach(
        &self,
        conn: Connection,
        control: SendStream,
    ) -> impl Future<Output = ()> + Send + 'static {
        self.attach_slot(Via::Direct, conn, control, PathKind::System)
    }

    pub(crate) fn attach_slot(
        &self,
        via: Via,
        conn: Connection,
        mut control: SendStream,
        kind: PathKind,
    ) -> impl Future<Output = ()> + Send + 'static {
        let (tx, mut rx) = mpsc::channel::<Bytes>(MIRROR_QUEUE);
        if let Some(idx) = slot_index(via) {
            let mut st = self.0.state.lock().unwrap();
            st.direct[idx] = Some(DirectSlot {
                conn,
                control: Some(tx),
                kind,
            });
            if st.media == via {
                // keep existing media selection if explicitly set for this slot
            }
        }
        async move {
            while let Some(b) = rx.recv().await {
                if control.write_chunk(b).await.is_err() {
                    return;
                }
            }
            let _ = control.finish();
        }
    }

    pub(crate) fn detach_slot(&self, via: Via) {
        let Some(idx) = slot_index(via) else {
            return;
        };
        let mut st = self.0.state.lock().unwrap();
        st.direct[idx] = None;
        if st.media == via {
            st.media = Via::Relay;
        }
    }

    pub(crate) fn detach(&self) {
        *self.0.state.lock().unwrap() = State::default();
    }

    pub(crate) fn set_media(&self, via: Via) -> bool {
        let mut st = self.0.state.lock().unwrap();
        st.media = match slot_index(via) {
            Some(idx) if st.direct[idx].is_some() => via,
            _ => Via::Relay,
        };
        st.media.is_direct()
    }

    pub(crate) fn mirror(&self, sealed: &Bytes) {
        let mut st = self.0.state.lock().unwrap();
        for slot in st.direct.iter_mut().flatten() {
            if let Some(c) = &slot.control
                && let Err(mpsc::error::TrySendError::Closed(_)) = c.try_send(sealed.clone())
            {
                slot.control = None;
            }
        }
    }

    pub(crate) fn report_broken(&self, conn: &Connection) {
        let found = {
            let mut st = self.0.state.lock().unwrap();
            let hit = st
                .direct
                .iter()
                .enumerate()
                .find_map(|(idx, slot)| {
                    slot.as_ref()
                        .filter(|d| d.conn.stable_id() == conn.stable_id())
                        .map(|_| index_via(idx))
                });
            if let Some(via) = hit
                && st.media == via
            {
                st.media = Via::Relay;
            }
            hit
        };
        if let Some(via) = found {
            self.0.broken.send_modify(|(n, last)| {
                *n += 1;
                *last = Some(via);
            });
        }
    }

    pub(crate) fn broken(&self) -> watch::Receiver<(u64, Option<Via>)> {
        self.0.broken.subscribe()
    }
}

#[derive(Clone)]
pub struct DatagramSender(Arc<Datagrams>);

struct Datagrams {
    session_id: u64,
    paths: Paths,
    sealer: Mutex<Sealer>,
}

impl DatagramSender {
    pub fn new(session_id: u64, paths: Paths, sealer: Sealer) -> Self {
        Self(Arc::new(Datagrams {
            session_id,
            paths,
            sealer: Mutex::new(sealer),
        }))
    }

    pub fn send<T: Encode<()>>(&self, msg: &T) {
        let Some(d) = self.seal(msg) else { return };
        if let Some(direct) = self.0.paths.direct_slot(Via::Direct) {
            let _ = direct.send_datagram(d.clone());
        }
        if let Some(alt) = self.0.paths.direct_slot(Via::DirectAlt) {
            let _ = alt.send_datagram(d.clone());
        }
        if let Err(e) = self.0.paths.relay().send_datagram(d) {
            debug!("dropped a control datagram: {e}");
        }
    }

    pub fn send_on<T: Encode<()>>(&self, via: Via, msg: &T) {
        let paths = &self.0.paths;
        let target = match via {
            Via::Relay => None,
            Via::Direct | Via::DirectAlt => match paths.direct_slot(via) {
                Some(conn) => Some(conn),
                None => return,
            },
        };
        if let Some(d) = self.seal(msg) {
            let _ = target.as_ref().unwrap_or(paths.relay()).send_datagram(d);
        }
    }

    fn seal<T: Encode<()>>(&self, msg: &T) -> Option<Bytes> {
        let d = &self.0;
        let sealed = d.sealer.lock().unwrap().seal_control(d.session_id, msg);
        sealed
            .inspect_err(|e| debug!("can't seal a control datagram: {e:#}"))
            .ok()
            .map(Bytes::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dual_direct_slots_attach_mirror_route_and_detach_independently() {
        let (relay, _relay_peer) = crate::tests::quic_pair().await;
        let (d1, d1_peer) = crate::tests::quic_pair().await;
        let (d2, d2_peer) = crate::tests::quic_pair().await;
        let paths = Paths::new(relay.clone());

        let m1 = tokio::spawn(paths.attach_slot(
            Via::Direct,
            d1.clone(),
            d1.open_uni().await.unwrap(),
            PathKind::System,
        ));
        let m2 = tokio::spawn(paths.attach_slot(
            Via::DirectAlt,
            d2.clone(),
            d2.open_uni().await.unwrap(),
            PathKind::PhysicalBypass,
        ));

        assert_eq!(paths.media_via(), Via::Relay);
        assert_eq!(paths.active_direct_via(), Some(Via::Direct));
        assert!(paths.set_media(Via::Direct));
        assert_eq!(paths.media_via(), Via::Direct);
        assert_eq!(paths.active_direct_via(), Some(Via::Direct));
        assert_eq!(paths.active_direct_kind(), Some(PathKind::System));
        assert_eq!(paths.alt_direct().unwrap().1, PathKind::PhysicalBypass);

        assert!(paths.set_media(Via::DirectAlt));
        assert_eq!(paths.media_via(), Via::DirectAlt);
        assert_eq!(paths.active_direct_via(), Some(Via::DirectAlt));
        assert_eq!(paths.active_direct_kind(), Some(PathKind::PhysicalBypass));
        assert_eq!(paths.direct().unwrap().stable_id(), d2.stable_id());
        assert_eq!(paths.alt_direct().unwrap().1, PathKind::System);

        paths.mirror(&Bytes::from_static(b"hello"));
        let mut r1 = d1_peer.accept_uni().await.unwrap();
        let mut r2 = d2_peer.accept_uni().await.unwrap();
        let mut buf1 = [0u8; 5];
        let mut buf2 = [0u8; 5];
        r1.read_exact(&mut buf1).await.unwrap();
        r2.read_exact(&mut buf2).await.unwrap();
        assert_eq!(&buf1, b"hello");
        assert_eq!(&buf2, b"hello");

        let mut broken_rx = paths.broken();
        paths.report_broken(&d2);
        assert!(broken_rx.has_changed().unwrap());
        assert_eq!(broken_rx.borrow_and_update().1, Some(Via::DirectAlt));

        paths.detach_slot(Via::DirectAlt);
        assert_eq!(paths.media_via(), Via::Relay);
        assert!(paths.direct_slot(Via::DirectAlt).is_none());
        assert!(paths.direct_slot(Via::Direct).is_some());

        assert!(paths.set_media(Via::Direct));
        paths.detach();
        assert!(!paths.set_media(Via::Direct));
        assert!(paths.direct().is_none());
        m1.abort();
        m2.abort();
    }
}
