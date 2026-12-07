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
    broken: watch::Sender<u64>,
}

#[derive(Default)]
struct State {
    direct: Option<Direct>,
    media_direct: bool,
}

struct Direct {
    conn: Connection,
    control: Option<mpsc::Sender<Bytes>>,
}

impl Paths {
    pub fn new(relay: Connection) -> Self {
        Self(Arc::new(Shared {
            relay,
            state: Mutex::default(),
            broken: watch::Sender::new(0),
        }))
    }

    pub fn relay(&self) -> &Connection {
        &self.0.relay
    }

    pub fn direct(&self) -> Option<Connection> {
        let st = self.0.state.lock().unwrap();
        st.direct.as_ref().map(|d| d.conn.clone())
    }

    pub fn media(&self) -> Option<Connection> {
        let st = self.0.state.lock().unwrap();
        let direct = st.direct.as_ref().filter(|_| st.media_direct);
        direct.map(|d| d.conn.clone())
    }

    pub fn media_is_direct(&self) -> bool {
        let st = self.0.state.lock().unwrap();
        st.media_direct && st.direct.is_some()
    }

    pub(crate) fn attach(
        &self,
        conn: Connection,
        mut control: SendStream,
    ) -> impl Future<Output = ()> + Send + 'static {
        let (tx, mut rx) = mpsc::channel::<Bytes>(MIRROR_QUEUE);
        *self.0.state.lock().unwrap() = State {
            direct: Some(Direct {
                conn,
                control: Some(tx),
            }),
            media_direct: false,
        };
        async move {
            while let Some(b) = rx.recv().await {
                if control.write_chunk(b).await.is_err() {
                    return;
                }
            }
            let _ = control.finish();
        }
    }

    pub(crate) fn detach(&self) {
        *self.0.state.lock().unwrap() = State::default();
    }

    pub(crate) fn set_media(&self, via: Via) {
        let mut st = self.0.state.lock().unwrap();
        st.media_direct = via == Via::Direct && st.direct.is_some();
    }

    pub(crate) fn mirror(&self, sealed: &Bytes) {
        let mut st = self.0.state.lock().unwrap();
        let Some(d) = &mut st.direct else { return };
        if let Some(c) = &d.control
            && let Err(mpsc::error::TrySendError::Closed(_)) = c.try_send(sealed.clone())
        {
            d.control = None;
        }
    }

    pub(crate) fn report_broken(&self, conn: &Connection) {
        let mut st = self.0.state.lock().unwrap();
        let current = st
            .direct
            .as_ref()
            .is_some_and(|d| d.conn.stable_id() == conn.stable_id());
        if current {
            st.media_direct = false;
            drop(st);
            self.0.broken.send_modify(|n| *n += 1);
        }
    }

    pub(crate) fn broken(&self) -> watch::Receiver<u64> {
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
        if let Some(direct) = self.0.paths.direct() {
            let _ = direct.send_datagram(d.clone());
        }
        if let Err(e) = self.0.paths.relay().send_datagram(d) {
            debug!("dropped a control datagram: {e}");
        }
    }

    pub fn send_on<T: Encode<()>>(&self, via: Via, msg: &T) {
        let paths = &self.0.paths;
        let direct = match via {
            Via::Relay => None,
            Via::Direct => match paths.direct() {
                Some(conn) => Some(conn),
                None => return,
            },
        };
        if let Some(d) = self.seal(msg) {
            let _ = direct.as_ref().unwrap_or(paths.relay()).send_datagram(d);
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
