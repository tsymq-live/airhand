use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use airhand_proto::{SessionHeader, SessionLane, datagram};
use anyhow::{Context, Result};
use bytes::Bytes;
use quinn::{Connection, RecvStream, SendStream};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::tasks::OwnedTask;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Via {
    Relay = 0,
    Direct = 1,
    DirectAlt = 2,
}

impl Via {
    pub const fn is_direct(self) -> bool {
        matches!(self, Self::Direct | Self::DirectAlt)
    }
}

pub struct LaneStream {
    pub recv: RecvStream,
    pub via: Via,
}

pub type LaneStreams = mpsc::UnboundedReceiver<LaneStream>;

const AUDIO_QUEUE: usize = 16;
const CONTROL_QUEUE: usize = 64;
const HEADER_TIMEOUT: Duration = Duration::from_secs(5);
const EARLY_STREAMS: usize = 16;
const EARLY_TTL: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct Feed {
    lanes: [mpsc::UnboundedSender<LaneStream>; SessionLane::COUNT],
    audio: mpsc::Sender<Bytes>,
    control: mpsc::Sender<(Via, Bytes)>,
}

pub struct Inbox {
    pub control: LaneStreams,
    pub video: Vec<LaneStreams>,
    pub bulk: LaneStreams,
    pub files: LaneStreams,
    pub port_forward: LaneStreams,
    pub audio: mpsc::Receiver<Bytes>,
    pub datagrams: mpsc::Receiver<(Via, Bytes)>,
    pub feed: Feed,
}

impl Inbox {
    pub fn new() -> Self {
        let mut streams = [const { None }; SessionLane::COUNT];
        let lanes = std::array::from_fn(|i| {
            let (tx, rx) = mpsc::unbounded_channel();
            streams[i] = Some(rx);
            tx
        });
        let mut take = |lane: SessionLane| streams[lane.number() as usize].take().unwrap();
        let control = take(SessionLane::Control);
        let bulk = take(SessionLane::Bulk);
        let files = take(SessionLane::File);
        let port_forward = take(SessionLane::PortForward);
        let video = (0..airhand_proto::MAX_STREAMS)
            .map(|s| take(SessionLane::Video(s)))
            .collect();
        let (audio_tx, audio) = mpsc::channel(AUDIO_QUEUE);
        let (datagrams_tx, datagrams) = mpsc::channel(CONTROL_QUEUE);
        Self {
            control,
            video,
            bulk,
            files,
            port_forward,
            audio,
            datagrams,
            feed: Feed {
                lanes,
                audio: audio_tx,
                control: datagrams_tx,
            },
        }
    }
}

impl Default for Inbox {
    fn default() -> Self {
        Self::new()
    }
}

impl Feed {
    fn stream(&self, lane: SessionLane, recv: RecvStream, via: Via) {
        let s = LaneStream { recv, via };
        if let Err(mpsc::error::SendError(s)) = self.lanes[lane.number() as usize].send(s) {
            stop(s.recv);
        }
    }

    pub fn datagram(&self, d: Bytes, via: Via) {
        match datagram::kind(&d) {
            Some(datagram::AUDIO) => {
                let _ = self.audio.try_send(d);
            }
            Some(datagram::CONTROL) => {
                let _ = self.control.try_send((via, d));
            }
            _ => {}
        }
    }
}

fn stop(mut recv: RecvStream) {
    let _ = recv.stop(0u32.into());
}

pub async fn open_lane(
    conn: &Connection,
    session_id: u64,
    lane: SessionLane,
) -> Result<SendStream> {
    let mut send = tokio::time::timeout(HEADER_TIMEOUT, conn.open_uni())
        .await
        .context("timed out opening a session lane")??;
    send.set_priority(lane.priority())?;
    let header = SessionHeader::new(session_id, lane).encode();
    let written = tokio::time::timeout(HEADER_TIMEOUT, send.write_all(&header))
        .await
        .context("timed out writing a session header")
        .and_then(|r| r.map_err(Into::into));
    if written.is_err() {
        let _ = send.reset(0u32.into());
    }
    written.map(|()| send)
}

pub async fn first_stream(lane: &mut LaneStreams, wait: Duration) -> Result<RecvStream> {
    let s = tokio::time::timeout(wait, lane.recv())
        .await
        .context("the peer didn't open its lane")?
        .context("the session ended")?;
    Ok(s.recv)
}

async fn header(mut recv: RecvStream) -> Option<(SessionHeader, RecvStream)> {
    let mut b = [0u8; SessionHeader::LEN];
    let read = tokio::time::timeout(HEADER_TIMEOUT, recv.read_exact(&mut b)).await;
    match read {
        Ok(Ok(())) => match SessionHeader::decode(&b) {
            Some(h) => Some((h, recv)),
            None => {
                stop(recv);
                None
            }
        },
        _ => {
            stop(recv);
            None
        }
    }
}

pub struct Router {
    state: Mutex<RouterState>,
}

#[derive(Default)]
struct RouterState {
    next_token: u64,
    sessions: HashMap<u64, (u64, Feed)>,
    early: VecDeque<(Instant, SessionHeader, RecvStream)>,
}

pub struct Registration {
    router: Arc<Router>,
    session_id: u64,
    token: u64,
}

impl Drop for Registration {
    fn drop(&mut self) {
        let mut st = self.router.state.lock().unwrap();
        if st
            .sessions
            .get(&self.session_id)
            .is_some_and(|(t, _)| *t == self.token)
        {
            st.sessions.remove(&self.session_id);
        }
    }
}

impl Router {
    pub fn start(conn: &Connection) -> (Arc<Self>, OwnedTask<()>) {
        let router = Arc::new(Self {
            state: Mutex::default(),
        });
        let task = OwnedTask(tokio::spawn(router.clone().run(conn.clone())));
        (router, task)
    }

    pub fn register(self: &Arc<Self>, session_id: u64) -> (Inbox, Registration) {
        let inbox = Inbox::new();
        let now = Instant::now();
        let mut st = self.state.lock().unwrap();
        st.next_token = st.next_token.wrapping_add(1);
        let token = st.next_token;
        st.sessions.insert(session_id, (token, inbox.feed.clone()));
        let early = std::mem::take(&mut st.early);
        for (at, h, recv) in early {
            if now.saturating_duration_since(at) > EARLY_TTL {
                stop(recv);
            } else if h.session_id == session_id {
                inbox.feed.stream(h.lane, recv, Via::Relay);
            } else {
                st.early.push_back((at, h, recv));
            }
        }
        drop(st);
        let reg = Registration {
            router: self.clone(),
            session_id,
            token,
        };
        (inbox, reg)
    }

    fn stream(&self, h: SessionHeader, recv: RecvStream) {
        let mut st = self.state.lock().unwrap();
        if let Some((_, feed)) = st.sessions.get(&h.session_id) {
            return feed.stream(h.lane, recv, Via::Relay);
        }
        let now = Instant::now();
        while st
            .early
            .front()
            .is_some_and(|(at, ..)| now.saturating_duration_since(*at) > EARLY_TTL)
            || st.early.len() >= EARLY_STREAMS
        {
            if let Some((_, _, old)) = st.early.pop_front() {
                stop(old);
            }
        }
        st.early.push_back((now, h, recv));
    }

    fn datagram(&self, d: Bytes) {
        let Some(session_id) = datagram::session(&d) else {
            return;
        };
        if let Some((_, feed)) = self.state.lock().unwrap().sessions.get(&session_id) {
            feed.datagram(d, Via::Relay);
        }
    }

    async fn run(self: Arc<Self>, conn: Connection) {
        let mut headers = JoinSet::new();
        loop {
            tokio::select! {
                s = conn.accept_uni() => match s {
                    Ok(recv) => {
                        headers.spawn(header(recv));
                    }
                    Err(_) => break,
                },
                d = conn.read_datagram() => match d {
                    Ok(d) => self.datagram(d),
                    Err(_) => break,
                },
                Some(r) = headers.join_next() => {
                    if let Ok(Some((h, recv))) = r {
                        self.stream(h, recv);
                    }
                }
            }
        }
        let mut st = self.state.lock().unwrap();
        st.sessions.clear();
        while let Some((_, _, old)) = st.early.pop_front() {
            stop(old);
        }
    }
}

pub async fn accept_direct(
    conn: Connection,
    session_id: u64,
    feed: Feed,
    first: Option<RecvStream>,
) {
    accept_direct_via(conn, session_id, feed, first, Via::Direct).await
}

pub async fn accept_direct_via(
    conn: Connection,
    session_id: u64,
    feed: Feed,
    first: Option<RecvStream>,
    via: Via,
) {
    let mut headers = JoinSet::new();
    if let Some(recv) = first {
        headers.spawn(header(recv));
    }
    loop {
        tokio::select! {
            s = conn.accept_uni() => match s {
                Ok(recv) => {
                    headers.spawn(header(recv));
                }
                Err(_) => break,
            },
            d = conn.read_datagram() => match d {
                Ok(d) if datagram::session(&d) == Some(session_id) => feed.datagram(d, via),
                Ok(_) => {}
                Err(_) => break,
            },
            Some(r) = headers.join_next() => match r {
                Ok(Some((h, recv))) if h.session_id == session_id => {
                    feed.stream(h.lane, recv, via);
                }
                Ok(Some((_, recv))) => stop(recv),
                _ => {}
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_broken_lane_does_not_hold_up_the_next_one() {
        let (client, server) = crate::tests::quic_pair().await;
        let (router, _task) = Router::start(&server);
        let (mut inbox, _registration) = router.register(7);
        let header = SessionHeader::new(7, SessionLane::Control).encode();
        let mut broken = client.open_uni().await.unwrap();
        broken.write_all(&header[..4]).await.unwrap();
        let mut lane = client.open_uni().await.unwrap();
        lane.write_all(&header[..8]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        broken.reset(0u32.into()).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        lane.write_all(&header[8..]).await.unwrap();
        let got = tokio::time::timeout(Duration::from_secs(2), inbox.control.recv()).await;
        assert!(
            matches!(
                got,
                Ok(Some(LaneStream {
                    via: Via::Relay,
                    ..
                }))
            ),
            "the lane was held up"
        );
    }
}
