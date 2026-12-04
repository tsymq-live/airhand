//! 会话中转、字节统计、纯游客令牌桶限速、实时路径观测与强制断开。

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use airhand_proto::files::{self, reset};
use airhand_proto::{
    MAX_FILE_STREAMS, MAX_FRAME_STREAMS, Role, SessionHeader, SessionLane, datagram,
};
use anyhow::{Context, Result, anyhow, bail};
use bytes::Bytes;
use quinn::{ReadError, RecvStream, SendStream, VarInt, WriteError};
use rand::Rng;
use tokio::sync::watch;
use tokio::time::timeout;
use tracing::{debug, info};

use super::limits::SlotGuard;
use super::throttle::{BandwidthTracker, SessionThrottle};
use super::{ActiveSessionSnapshot, Broker, HANDSHAKE_TIMEOUT};

/// 两端的控制通道最多等这么久
const PENDING_TTL: Duration = Duration::from_secs(20);

/// 一个会话：从服务器批准开始，到任何一端的控制通道结束为止
pub(super) struct Session {
    /// 两端的连接（编号和连接）
    pub(super) host: (u64, quinn::Connection),
    pub(super) ctrl: (u64, quinn::Connection),
    pub(super) host_code: u32,
    pub(super) host_device_id: Option<String>,
    pub(super) host_user_id: Option<String>,
    pub(super) host_name: String,
    pub(super) ctrl_user_id: Option<String>,
    pub(super) ctrl_username: Option<String>,
    pub(super) ctrl_name: String,
    pub(super) ctrl_ip: String,
    pub(super) same_account: bool,
    pub(super) guest_throttled: bool,
    pub(super) file_limit: Option<u64>,
    pub(super) throttle: Option<Arc<SessionThrottle>>,
    pub(super) created: Instant,
    pub(super) started_at_unix: i64,
    /// 每一端开过哪些通道（第 i 位是 i 号通道），`[被控端, 控制端]`
    pub(super) opened: [u8; 2],
    /// 每一端同时开着几条帧流，`[被控端, 控制端]`
    pub(super) frames: [u16; 2],
    /// 每一端同时开着几条文件流
    pub(super) files: [u16; 2],
    /// 这个会话的文件流一共转发了多少字节
    pub(super) file_bytes: Arc<AtomicU64>,
    /// 这个会话经中转转发的总字节数
    pub(super) relay_bytes: Arc<AtomicU64>,
    /// 上一次 1s 采样时的中转字节数与最近每秒速率（B/s）
    pub(super) prev_relay_bytes: AtomicU64,
    pub(super) current_bps: AtomicU64,
    /// 最近一次经中转转发视频帧流数据的时间（相对于 `created` 的毫秒数；`u64::MAX` 表示尚未通过中转转发过视频）
    pub(super) last_video_ms: Arc<AtomicU64>,
    /// 会话结束时告诉所有转发任务
    pub(super) ended: watch::Sender<bool>,
    /// 被控端的一个会话槽位，会话结束时归还
    pub(super) _slot: SlotGuard,
    pub(super) label: String,
}

const CONTROL: u8 = 1 << SessionLane::Control.number();

impl Session {
    pub(super) fn started(&self) -> bool {
        self.opened.iter().all(|o| o & CONTROL != 0)
    }

    pub(super) fn peer_of(&self, conn_id: u64) -> Option<&quinn::Connection> {
        if conn_id == self.host.0 {
            Some(&self.ctrl.1)
        } else if conn_id == self.ctrl.0 {
            Some(&self.host.1)
        } else {
            None
        }
    }

    fn path_mode(&self) -> &'static str {
        if !self.started() {
            return "starting";
        }
        let last = self.last_video_ms.load(Ordering::Relaxed);
        if last == u64::MAX {
            return "direct";
        }
        let now_rel = self.created.elapsed().as_millis() as u64;
        if now_rel.saturating_sub(last) <= 5_000 {
            "relayed"
        } else {
            "direct"
        }
    }
}

fn reject(recv: RecvStream) {
    reject_with(recv, 1);
}

fn reject_with(mut recv: RecvStream, code: u32) {
    let _ = recv.stop(VarInt::from_u32(code));
}

pub(super) struct Budget {
    left: Option<u64>,
    counted: [Arc<AtomicU64>; 2],
}

struct Meter {
    session_bytes: Arc<AtomicU64>,
    global_bytes: Arc<AtomicU64>,
    bandwidth: Arc<BandwidthTracker>,
    video_tick: Option<(Instant, Arc<AtomicU64>)>,
    throttle: Option<Arc<SessionThrottle>>,
}

enum Stop {
    Reset(VarInt),
    Stopped(VarInt),
    OverLimit,
    Other,
}

async fn pipe(
    mut rx: RecvStream,
    mut tx: SendStream,
    mut ended: watch::Receiver<bool>,
    mut budget: Option<Budget>,
    meter: Meter,
) {
    let stopped = budget.is_some().then(|| tx.stopped());
    let mut ended_wait = ended.clone();
    let copy = async {
        let mut chunks = [const { Bytes::new() }; 16];
        loop {
            let n = match rx.read_chunks(&mut chunks).await {
                Ok(Some(n)) => n,
                Ok(None) => return Ok(()),
                Err(ReadError::Reset(code)) => return Err(Stop::Reset(code)),
                Err(_) => return Err(Stop::Other),
            };
            let batch = &mut chunks[..n];
            let batch_bytes: u64 = batch.iter().map(|chunk| chunk.len() as u64).sum();
            if let Some(b) = &mut budget {
                if let Some(left) = &mut b.left {
                    *left = left.checked_sub(batch_bytes).ok_or(Stop::OverLimit)?;
                }
                for c in &b.counted {
                    c.fetch_add(batch_bytes, Ordering::Relaxed);
                }
            }
            if batch_bytes > 0
                && let Some(t) = &meter.throttle
                && !t.acquire(batch_bytes as usize, &mut ended).await
            {
                return Err(Stop::Other);
            }
            if batch_bytes > 0 {
                meter
                    .session_bytes
                    .fetch_add(batch_bytes, Ordering::Relaxed);
                meter.global_bytes.fetch_add(batch_bytes, Ordering::Relaxed);
                meter.bandwidth.record(batch_bytes as usize);
                if let Some((created, last_video)) = &meter.video_tick {
                    last_video.store(created.elapsed().as_millis() as u64, Ordering::Relaxed);
                }
            }
            match tx.write_all_chunks(batch).await {
                Ok(()) => {}
                Err(WriteError::Stopped(code)) => return Err(Stop::Stopped(code)),
                Err(_) => return Err(Stop::Other),
            }
        }
    };
    let r = tokio::select! {
        r = copy => r,
        _ = ended_wait.wait_for(|e| *e) => Err(Stop::Other),
        r = async {
            match stopped {
                Some(stopped) => stopped.await,
                None => std::future::pending().await,
            }
        } => Err(match r {
            Ok(Some(code)) => Stop::Stopped(code),
            _ => Stop::Other,
        }),
    };
    let zero = VarInt::from_u32(0);
    let limit = VarInt::from_u32(reset::RELAY_LIMIT);
    let (reset_with, stop_with) = match r {
        Ok(()) => {
            let _ = tx.finish();
            return;
        }
        Err(Stop::Reset(code)) => (code, zero),
        Err(Stop::Stopped(code)) => (zero, code),
        Err(Stop::OverLimit) => (limit, limit),
        Err(Stop::Other) => (zero, zero),
    };
    let _ = tx.reset(reset_with);
    let _ = rx.stop(stop_with);
}

impl Broker {
    pub(super) fn add_session(&self, s: Session) -> u64 {
        let mut sessions = self.sessions.lock();
        let mut rng = rand::rng();
        let id = loop {
            let id: u64 = rng.random();
            if id != 0 && !sessions.contains_key(&id) {
                break id;
            }
        };
        sessions.insert(id, s);
        id
    }

    pub(super) fn end_session(&self, id: u64) {
        self.end_session_with_reason(id, "closed");
    }

    pub(super) fn end_session_with_reason(&self, id: u64, reason: &str) -> bool {
        let s = self.sessions.lock().remove(&id);
        let Some(s) = s else {
            return false;
        };
        s.ended.send_replace(true);
        let file_bytes = s.file_bytes.load(Ordering::Relaxed);
        let relay_bytes = s.relay_bytes.load(Ordering::Relaxed);
        if file_bytes > 0 {
            info!(
                session_id = id,
                file_bytes,
                relay_bytes,
                reason,
                "{}: session ended, {} of clipboard files relayed",
                s.label,
                crate::format_size(file_bytes)
            );
        } else {
            info!(
                session_id = id,
                relay_bytes, reason, "{}: session ended", s.label
            );
        }
        if tokio::runtime::Handle::try_current().is_ok() {
            let store = self.store.clone();
            let sid_hex = format!("{id:016x}");
            let reason = reason.to_string();
            tokio::spawn(async move {
                let _ = store
                    .log_connection_end(sid_hex, relay_bytes, file_bytes, reason)
                    .await;
            });
        }
        true
    }

    pub fn force_kick_session(&self, session_id: u64) -> bool {
        self.end_session_with_reason(session_id, "admin_kick")
    }

    pub fn kick_host_sessions(&self, code: u32) -> usize {
        let ids: Vec<u64> = {
            let sessions = self.sessions.lock();
            sessions
                .iter()
                .filter(|(_, s)| s.host_code == code)
                .map(|(&id, _)| id)
                .collect()
        };
        let mut kicked = 0;
        for id in ids {
            if self.end_session_with_reason(id, "admin_kick") {
                kicked += 1;
            }
        }
        kicked
    }

    pub fn kick_user_sessions(&self, user_id: &str) -> usize {
        let ids: Vec<u64> = {
            let sessions = self.sessions.lock();
            sessions
                .iter()
                .filter(|(_, s)| {
                    s.host_user_id.as_deref() == Some(user_id)
                        || s.ctrl_user_id.as_deref() == Some(user_id)
                })
                .map(|(&id, _)| id)
                .collect()
        };
        let mut kicked = 0;
        for id in ids {
            if self.end_session_with_reason(id, "admin_kick") {
                kicked += 1;
            }
        }
        kicked
    }

    pub fn tick_session_rates(&self) {
        let sessions = self.sessions.lock();
        for s in sessions.values() {
            let total = s.relay_bytes.load(Ordering::Relaxed);
            let prev = s.prev_relay_bytes.swap(total, Ordering::Relaxed);
            s.current_bps
                .store(total.saturating_sub(prev), Ordering::Relaxed);
        }
    }

    pub fn active_sessions_snapshot(&self) -> Vec<ActiveSessionSnapshot> {
        let sessions = self.sessions.lock();
        let mut out: Vec<_> = sessions
            .iter()
            .map(|(&id, s)| ActiveSessionSnapshot {
                session_id: format!("{id:016x}"),
                host_code: s.host_code,
                host_device_id: s.host_device_id.clone(),
                host_user_id: s.host_user_id.clone(),
                host_name: s.host_name.clone(),
                controller_user_id: s.ctrl_user_id.clone(),
                controller_username: s.ctrl_username.clone(),
                controller_name: s.ctrl_name.clone(),
                controller_ip: s.ctrl_ip.clone(),
                same_account: s.same_account,
                guest_throttled: s.guest_throttled,
                path_mode: s.path_mode(),
                started_at: s.started_at_unix,
                duration_secs: s.created.elapsed().as_secs(),
                relay_bytes: s.relay_bytes.load(Ordering::Relaxed),
                file_bytes: s.file_bytes.load(Ordering::Relaxed),
                current_bps: s.current_bps.load(Ordering::Relaxed),
            })
            .collect();
        out.sort_by_key(|s| s.started_at);
        out
    }

    pub(super) fn session_counts(&self) -> (usize, usize) {
        let sessions = self.sessions.lock();
        let starting = sessions.values().filter(|s| !s.started()).count();
        (sessions.len(), starting)
    }

    pub(super) fn expire_sessions(&self, now: Instant) {
        let expired: Vec<u64> = self
            .sessions
            .lock()
            .iter()
            .filter(|(_, s)| !s.started() && now - s.created > PENDING_TTL)
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            debug!(session_id = id, "the session never started");
            self.end_session_with_reason(id, "timeout");
        }
    }

    pub(super) async fn relay_datagrams(self: Arc<Self>, conn: quinn::Connection, conn_id: u64) {
        type PeerEntry = (
            quinn::Connection,
            watch::Receiver<bool>,
            Option<Arc<SessionThrottle>>,
            Arc<AtomicU64>,
        );
        let mut peers: HashMap<u64, PeerEntry> = HashMap::new();
        let live = |ended: &watch::Receiver<bool>| matches!(ended.has_changed(), Ok(false));
        while let Ok(d) = conn.read_datagram().await {
            let Some(session_id) = datagram::session(&d) else {
                continue;
            };
            let entry = if let Some(entry) = peers.get(&session_id).filter(|e| live(&e.1)) {
                entry
            } else {
                peers.retain(|_, (_, ended, _, _)| live(ended));
                let found = self.sessions.lock().get(&session_id).and_then(|s| {
                    let to = s.peer_of(conn_id)?.clone();
                    Some((
                        to,
                        s.ended.subscribe(),
                        s.throttle.clone(),
                        s.relay_bytes.clone(),
                    ))
                });
                let Some(entry) = found else {
                    continue;
                };
                peers.entry(session_id).or_insert(entry)
            };
            let (to, _ended, throttle, sess_bytes) = entry;
            // 控制数据报（Ping/Pong/画面确认/直连探测）永远不被限速；仅在纯游客且为音频数据报时限速。
            if datagram::kind(&d) == Some(datagram::AUDIO)
                && let Some(t) = throttle
                && !t.try_consume_datagram(d.len())
            {
                continue;
            }
            let len = d.len();
            if to.send_datagram(d).is_ok() {
                sess_bytes.fetch_add(len as u64, Ordering::Relaxed);
                self.relay_bytes.fetch_add(len as u64, Ordering::Relaxed);
                self.bandwidth.record(len);
            }
        }
    }

    pub(super) async fn accept_lanes(
        self: Arc<Self>,
        conn: quinn::Connection,
        conn_id: u64,
        role: Role,
    ) {
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                stream = conn.accept_uni() => {
                    let Ok(recv) = stream else { break };
                    let me = self.clone();
                    tasks.spawn(async move {
                        if let Err(e) = me.forward(conn_id, role, recv).await {
                            debug!(conn_id, "session lane rejected: {e:#}");
                        }
                    });
                }
                Some(_) = tasks.join_next() => {}
            }
        }
    }

    #[cfg(test)]
    pub(super) fn host_frame_streams(&self, session_id: u64) -> u16 {
        self.sessions
            .lock()
            .get(&session_id)
            .map_or(0, |s| s.frames[0])
    }

    fn frame_done(&self, session_id: u64, side: usize, file: bool) {
        if let Some(s) = self.sessions.lock().get_mut(&session_id) {
            let n = if file {
                &mut s.files[side]
            } else {
                &mut s.frames[side]
            };
            *n = n.saturating_sub(1);
        }
    }

    #[cfg(test)]
    pub(super) fn session_file_bytes(&self, session_id: u64) -> u64 {
        self.sessions
            .lock()
            .get(&session_id)
            .map_or(0, |s| s.file_bytes.load(Ordering::Relaxed))
    }

    async fn forward(
        self: Arc<Self>,
        conn_id: u64,
        role: Role,
        mut recv: RecvStream,
    ) -> Result<()> {
        let mut hdr = [0u8; SessionHeader::LEN];
        timeout(HANDSHAKE_TIMEOUT, recv.read_exact(&mut hdr))
            .await
            .context("timed out reading the session header")??;
        let Some(h) = SessionHeader::decode(&hdr) else {
            reject(recv);
            bail!("invalid session header");
        };
        let session_id = h.session_id;
        let lane = h.lane;
        let file = lane == SessionLane::File;
        let is_video = matches!(lane, SessionLane::Video(_));
        let found = {
            let mut sessions = self.sessions.lock();
            sessions.get_mut(&session_id).and_then(|s| {
                let side = match role {
                    Role::Host if s.host.0 == conn_id => 0,
                    Role::Controller if s.ctrl.0 == conn_id => 1,
                    _ => return None,
                };
                if file && s.file_limit == Some(0) {
                    return Some(Err("file_disabled"));
                }
                if file {
                    if s.files[side] >= MAX_FILE_STREAMS {
                        return Some(Err("too many file streams are open"));
                    }
                    s.files[side] += 1;
                } else if is_video {
                    if s.frames[side] >= MAX_FRAME_STREAMS {
                        return Some(Err("too many frame streams are open"));
                    }
                    s.frames[side] += 1;
                } else {
                    let bit = 1 << lane.number();
                    if s.opened[side] & bit != 0 {
                        return Some(Err("the lane was opened twice"));
                    }
                    s.opened[side] |= bit;
                }
                let peer = s.peer_of(conn_id).expect("one of the two ends").clone();
                let budget = file.then(|| Budget {
                    left: s.file_limit.map(files::wire_size),
                    counted: [s.file_bytes.clone(), self.file_bytes.clone()],
                });
                // 控制通道不限速（确保直连 P2P 打洞协商、输入指令和 Bye 永不堵塞）。
                let throttle = (lane != SessionLane::Control)
                    .then(|| s.throttle.clone())
                    .flatten();
                let meter = Meter {
                    session_bytes: s.relay_bytes.clone(),
                    global_bytes: self.relay_bytes.clone(),
                    bandwidth: self.bandwidth.clone(),
                    video_tick: is_video.then(|| (s.created, s.last_video_ms.clone())),
                    throttle,
                };
                Some(Ok((peer, s.ended.subscribe(), side, budget, meter)))
            })
        };
        let (peer, ended, side, budget, meter) = match found {
            Some(Ok(found)) => found,
            Some(Err("file_disabled")) => {
                reject_with(recv, reset::RELAY_LIMIT);
                bail!("this session doesn't allow relayed files");
            }
            Some(Err(why)) => {
                reject(recv);
                bail!("session lane {lane:?} rejected: {why}");
            }
            None => {
                reject(recv);
                bail!("no such session on this connection: {session_id}");
            }
        };
        let open = async {
            let mut send = peer.open_uni().await?;
            send.set_priority(lane.priority())?;
            send.write_all(&h.encode()).await?;
            anyhow::Ok(send)
        };
        let piped = match timeout(HANDSHAKE_TIMEOUT, open).await {
            Ok(Ok(send)) => {
                pipe(recv, send, ended, budget, meter).await;
                Ok(())
            }
            r => {
                reject(recv);
                Err(anyhow!("can't open the lane to the other end: {r:?}"))
            }
        };
        match lane {
            SessionLane::Video(_) | SessionLane::File => self.frame_done(session_id, side, file),
            SessionLane::Control => self.end_session(session_id),
            SessionLane::Bulk => {}
        }
        piped
    }
}
