use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_proto::SessionLane;
use airhand_proto::media::{Kind, VideoHeader};
use airhand_proto::session::VideoReport;
use anyhow::{Context, Result, bail};
use quinn::RecvStream;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::Instant;
use tracing::debug;

use crate::clock::now_us;
use crate::debug::MergeDebug;
use crate::lanes::{LaneStream, LaneStreams, Via};
use crate::secure::{Opener, counter_of};
use crate::wire::read_packet_watched;

pub const VIDEO_WAIT: Duration = Duration::from_secs(1);
const MAX_HELD_FRAMES: usize = 2 * crate::flow::MAX_WINDOW as usize;
const MAX_HELD_VIDEO_BYTES: usize = 8 * crate::flow::MAX_INFLIGHT_BYTES;
const MAX_HELD_BYTES: usize = 8 * 1024 * 1024;
const DECODED: usize = 1024;
const DEFAULT_RTT_MS: f64 = 100.0;
pub const STALL: Duration = Duration::from_millis(15);
const MAX_FRAME_READERS: usize = 64;
const MAX_DIRECT_READERS: usize = 4;

pub fn loss_wait(rtt_ms: f64) -> Duration {
    let rtt = if rtt_ms.is_finite() {
        rtt_ms
    } else {
        DEFAULT_RTT_MS
    };
    Duration::from_secs_f64(((rtt * 1.5 + 30.0) / 1000.0).clamp(0.06, 0.8))
}

fn loss_repeat(rtt_ms: f64) -> Duration {
    let rtt = if rtt_ms.is_finite() {
        rtt_ms
    } else {
        DEFAULT_RTT_MS
    };
    Duration::from_secs_f64((rtt * 2.0 / 1000.0).clamp(0.1, 1.0))
}

#[derive(Debug)]
pub struct Frame {
    pub data: Vec<u8>,
    pub arrived: u64,
    pub direct: bool,
}

#[derive(Clone, Default)]
pub struct VideoStats(Arc<Mutex<VideoReport>>);

impl VideoStats {
    pub fn take(&self) -> VideoReport {
        std::mem::take(&mut *self.0.lock().unwrap())
    }

    fn record(&self, stalled: bool) {
        let mut report = self.0.lock().unwrap();
        report.frames += 1;
        report.stalled += u32::from(stalled);
    }
}

#[derive(Debug)]
pub enum Video {
    Frame(Frame),
    Skipped { seq: u32, arrived: u64 },
    Lost { decoded: u32 },
    Keyframe { after: u32 },
}

struct Held {
    data: Vec<u8>,
    arrived: u64,
    direct: bool,
}

struct Core {
    opener: Opener,
    next: u64,
    held: BTreeMap<u64, Held>,
    held_bytes: usize,
}

impl Core {
    fn new(opener: Opener) -> Self {
        Self {
            next: opener.expected(),
            opener,
            held: BTreeMap::new(),
            held_bytes: 0,
        }
    }

    fn push(&mut self, direct: bool, data: Vec<u8>, arrived: u64) -> Result<()> {
        let c = counter_of(&data).context("a session frame is too short")?;
        if c < self.next || self.held.contains_key(&c) {
            return Ok(());
        }
        if !direct && c != self.next {
            bail!("a session frame was dropped or reordered");
        }
        if c != self.next && self.held_bytes + data.len() > MAX_HELD_BYTES {
            return Ok(());
        }
        self.held_bytes += data.len();
        self.held.insert(
            c,
            Held {
                data,
                arrived,
                direct,
            },
        );
        Ok(())
    }

    fn pop(&mut self) -> Result<Option<Frame>> {
        let Some(mut h) = self.held.remove(&self.next) else {
            return Ok(None);
        };
        self.held_bytes -= h.data.len();
        self.opener.open(&mut h.data)?;
        self.next = self.next.checked_add(1).context("counter exhausted")?;
        Ok(Some(Frame {
            data: h.data,
            arrived: h.arrived,
            direct: h.direct,
        }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dep {
    Key,
    Ref(u32),
    Prev,
}

struct HeldVideo {
    data: Vec<u8>,
    arrived: u64,
    arrived_at: Instant,
    direct: bool,
    seq: u32,
    dep: Dep,
}

struct VideoCore {
    opener: Opener,
    next: u64,
    held: BTreeMap<u64, HeldVideo>,
    held_bytes: usize,
    decoded: VecDeque<u32>,
    last: Option<(u64, u32)>,
    waiting: Option<Instant>,
    progress: Option<Instant>,
    lost_at: Option<Instant>,
    asked_key: bool,
    need_recovery: bool,
    rtt_ms: f64,
    stats: VideoStats,
    debug: MergeDebug,
    handed: u64,
    anchor: (Instant, u64),
}

impl VideoCore {
    fn new(stream: u8, opener: Opener) -> Self {
        Self {
            next: opener.expected(),
            opener,
            held: BTreeMap::new(),
            held_bytes: 0,
            decoded: VecDeque::new(),
            last: None,
            waiting: None,
            progress: None,
            lost_at: None,
            asked_key: false,
            need_recovery: false,
            rtt_ms: DEFAULT_RTT_MS,
            stats: VideoStats::default(),
            debug: MergeDebug::new(stream),
            handed: 0,
            anchor: (Instant::now(), now_us()),
        }
    }

    fn clock_us(&self, now: Instant) -> u64 {
        let (at, us) = self.anchor;
        us + now.saturating_duration_since(at).as_micros() as u64
    }

    fn hand_over(&mut self, h: &HeldVideo, now: Instant) -> u64 {
        let arrived = h.arrived.max(self.handed);
        self.handed = self.clock_us(now);
        arrived
    }

    #[cfg(test)]
    fn push(&mut self, direct: bool, data: Vec<u8>, arrived: u64) -> Result<()> {
        self.receive(direct, data, arrived, Duration::ZERO)
    }

    fn receive(
        &mut self,
        direct: bool,
        mut data: Vec<u8>,
        arrived: u64,
        gap: Duration,
    ) -> Result<()> {
        let c = counter_of(&data).context("a session frame is too short")?;
        if c < self.next || self.held.contains_key(&c) || !self.opener.is_fresh(c) {
            if c < self.next && self.opener.is_fresh(c) {
                self.stats.record(true);
                self.debug.on_stalled();
            }
            return Ok(());
        }
        self.opener.open(&mut data)?;
        anyhow::ensure!(
            Kind::of(&data) == Some(Kind::Video),
            "unexpected packet on the video stream"
        );
        let h = VideoHeader::decode_any(&data).expect("a video packet");
        let dep = match (h.key, h.reference) {
            (true, _) => Dep::Key,
            (false, Some(r)) => Dep::Ref(r),
            (false, None) => Dep::Prev,
        };
        let overtaken = self.held.keys().next_back().is_some_and(|&l| l > c);
        let stalled = gap >= STALL && overtaken;
        self.stats.record(stalled);
        if stalled {
            self.debug.on_stalled();
        }
        self.held_bytes += data.len();
        self.held.insert(
            c,
            HeldVideo {
                data,
                arrived,
                arrived_at: Instant::now(),
                direct,
                seq: h.seq,
                dep,
            },
        );
        self.debug.set_held(self.held.len(), self.held_bytes);
        Ok(())
    }

    fn decodable(&self, c: u64, h: &HeldVideo) -> bool {
        match h.dep {
            Dep::Key => true,
            Dep::Ref(r) => self.decoded.contains(&r),
            Dep::Prev => self.last.is_some_and(|(last, _)| last + 1 == c),
        }
    }

    fn take(&mut self, c: u64) -> Option<HeldVideo> {
        let h = self.held.remove(&c)?;
        self.held_bytes -= h.data.len();
        Some(h)
    }

    fn last_seq(&self) -> u32 {
        self.last.map_or(0, |(_, s)| s)
    }

    fn pop(&mut self, now: Instant) -> Option<Video> {
        loop {
            let c = self.next;
            if let Some(h) = self.take(c) {
                let next = self.next.checked_add(1)?;
                self.next = next;
                let arrived = self.hand_over(&h, now);
                if !self.decodable(c, &h) {
                    self.need_recovery = true;
                    self.waiting.get_or_insert(now);
                    self.debug.on_skipped(self.held.len(), self.held_bytes);
                    return Some(Video::Skipped {
                        seq: h.seq,
                        arrived,
                    });
                }
                let wait_ms = now.saturating_duration_since(h.arrived_at).as_secs_f64() * 1000.0;
                self.debug.on_delivered(wait_ms, self.held.len(), self.held_bytes);
                self.last = Some((c, h.seq));
                if self.decoded.len() == DECODED {
                    self.decoded.pop_front();
                }
                self.decoded.push_back(h.seq);
                self.need_recovery = false;
                self.waiting = None;
                self.lost_at = None;
                self.asked_key = false;
                return Some(Video::Frame(Frame {
                    data: h.data,
                    arrived,
                    direct: h.direct,
                }));
            }
            if let Some(first) = self.held.keys().next().copied() {
                let has_decodable = self.held.iter().any(|(c, h)| self.decodable(*c, h));
                if has_decodable
                    || self.held.len() >= MAX_HELD_FRAMES
                    || self.held_bytes > MAX_HELD_VIDEO_BYTES
                {
                    if !has_decodable {
                        self.need_recovery = true;
                        self.waiting.get_or_insert(now);
                    }
                    debug!(
                        from = self.next,
                        to = first,
                        "video: not waiting for missing frames"
                    );
                    self.next = first;
                    continue;
                }
            } else if !self.need_recovery {
                self.waiting = None;
                return None;
            }
            let since = *self.waiting.get_or_insert(now);
            let decoded = self.last_seq();
            if let Some(due) = self.lost_due()
                && now >= due
            {
                debug!(missing = self.next, decoded, "video: a frame isn't coming");
                self.lost_at = Some(now);
                self.debug.on_lost();
                return Some(Video::Lost { decoded });
            }
            if !self.asked_key && now >= since + VIDEO_WAIT {
                self.asked_key = true;
                self.debug.on_keyframe();
                return Some(Video::Keyframe { after: decoded });
            }
            return None;
        }
    }

    fn lost_due(&self) -> Option<Instant> {
        let since = self.waiting?;
        let (from, wait) = match self.lost_at {
            None => (since, loss_wait(self.rtt_ms)),
            Some(t) => (t, loss_repeat(self.rtt_ms)),
        };
        let progress = self.progress.map(|p| p.min(since + VIDEO_WAIT));
        Some(progress.map_or(from, |p| p.max(from)) + wait)
    }

    fn deadline(&self) -> Option<Instant> {
        let since = self.waiting?;
        let key = (!self.asked_key).then_some(since + VIDEO_WAIT);
        self.lost_due().into_iter().chain(key).min()
    }
}

enum Cores {
    Complete(Core),
    Video(VideoCore),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Relay,
    Direct,
    Frame { direct: bool, reader: u64 },
}

impl Source {
    fn direct(self) -> bool {
        matches!(self, Source::Direct | Source::Frame { direct: true, .. })
    }
}

struct Event {
    source: Source,
    packet: Result<Option<(Vec<u8>, u64)>>,
    gap: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relay {
    Waiting,
    Open,
    Ended,
}

pub struct Merge {
    lane: SessionLane,
    core: Cores,
    tx: mpsc::Sender<Event>,
    rx: mpsc::Receiver<Event>,
    streams: LaneStreams,
    streams_open: bool,
    relay: Relay,
    frames: usize,
    direct_readers: usize,
    partial: Arc<Mutex<HashMap<u64, Instant>>>,
    ticks: Arc<Mutex<Ticks>>,
    readers: JoinSet<()>,
}

struct PartialGuard {
    id: u64,
    partial: Arc<Mutex<HashMap<u64, Instant>>>,
    armed: bool,
}

impl PartialGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PartialGuard {
    fn drop(&mut self) {
        if self.armed {
            self.partial.lock().unwrap().remove(&self.id);
        }
    }
}

static READERS: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct Ticks(VecDeque<Instant>);

impl Ticks {
    const KEEP: Duration = Duration::from_secs(2);

    fn push(&mut self, now: Instant) {
        while self
            .0
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) > Self::KEEP)
        {
            self.0.pop_front();
        }
        self.0.push_back(now);
    }

    fn blocked(&self, last: Instant, now: Instant) -> Duration {
        let first_other = self.0.partition_point(|t| *t <= last);
        self.0
            .get(first_other)
            .map_or(Duration::ZERO, |t| now.saturating_duration_since(*t))
    }
}

impl Merge {
    pub fn new(lane: SessionLane, opener: Opener, streams: LaneStreams) -> Self {
        let capacity = (4 * 1024 * 1024 / lane.max_frame_size()).clamp(2, 16);
        let (tx, rx) = mpsc::channel(capacity);
        let core = match lane {
            SessionLane::Video(s) => Cores::Video(VideoCore::new(s, opener)),
            _ => Cores::Complete(Core::new(opener)),
        };
        Self {
            lane,
            core,
            tx,
            rx,
            streams,
            streams_open: true,
            relay: Relay::Waiting,
            frames: 0,
            direct_readers: 0,
            partial: Arc::default(),
            ticks: Arc::default(),
            readers: JoinSet::new(),
        }
    }

    pub fn stats(&self) -> VideoStats {
        match &self.core {
            Cores::Video(v) => v.stats.clone(),
            Cores::Complete(_) => VideoStats::default(),
        }
    }

    pub fn debug(&self) -> MergeDebug {
        match &self.core {
            Cores::Video(v) => v.debug.clone(),
            Cores::Complete(_) => MergeDebug::default(),
        }
    }

    pub fn set_rtt(&mut self, rtt_ms: f64) {
        if let Cores::Video(v) = &mut self.core
            && rtt_ms.is_finite()
        {
            v.rtt_ms = rtt_ms;
        }
    }

    pub fn add(&mut self, recv: RecvStream, via: Via) -> Result<()> {
        self.add_stream(LaneStream { recv, via })
    }

    fn add_stream(&mut self, mut s: LaneStream) -> Result<()> {
        let direct = s.via.is_direct();
        if matches!(self.core, Cores::Video(_)) {
            if self.frames >= MAX_FRAME_READERS {
                debug!(
                    lane = ?self.lane,
                    frames = self.frames,
                    "dropping excess frame stream reader"
                );
                let _ = s.recv.stop(quinn::VarInt::from_u32(0));
                return Ok(());
            }
            self.frames += 1;
            self.read(
                s.recv,
                Source::Frame {
                    direct,
                    reader: READERS.fetch_add(1, Ordering::Relaxed),
                },
            );
            return Ok(());
        }
        if direct {
            if self.direct_readers >= MAX_DIRECT_READERS {
                debug!(
                    lane = ?self.lane,
                    readers = self.direct_readers,
                    "dropping excess direct stream reader"
                );
                let _ = s.recv.stop(quinn::VarInt::from_u32(0));
                return Ok(());
            }
            self.direct_readers += 1;
            self.read(s.recv, Source::Direct);
            return Ok(());
        }
        anyhow::ensure!(
            self.relay == Relay::Waiting,
            "the relay opened {:?} twice",
            self.lane
        );
        self.relay = Relay::Open;
        self.read(s.recv, Source::Relay);
        Ok(())
    }

    fn read(&mut self, mut recv: RecvStream, source: Source) {
        let tx = self.tx.clone();
        let max = self.lane.max_frame_size();
        let progress = match source {
            Source::Frame { reader, .. } => {
                Some((reader, self.partial.clone(), self.ticks.clone()))
            }
            _ => None,
        };
        self.readers.spawn(async move {
            let mut guard = progress.as_ref().map(|(id, partial, _)| PartialGuard {
                id: *id,
                partial: partial.clone(),
                armed: true,
            });
            loop {
                let mut last = None;
                let mut gap = Duration::ZERO;
                let tick = |_| {
                    let Some((id, partial, ticks)) = &progress else {
                        return;
                    };
                    let now = Instant::now();
                    let mut ticks = ticks.lock().unwrap();
                    if let Some(l) = last {
                        gap = gap.max(ticks.blocked(l, now));
                    }
                    ticks.push(now);
                    last = Some(now);
                    partial.lock().unwrap().insert(*id, now);
                };
                let packet = read_packet_watched(&mut recv, max, now_us, tick)
                    .await
                    .map_err(Into::into);
                let end = progress.is_some() || !matches!(packet, Ok(Some(_)));
                let sent = tx
                    .send(Event {
                        source,
                        packet,
                        gap,
                    })
                    .await;
                if sent.is_err() {
                    return;
                }
                if end {
                    if let Some(g) = &mut guard {
                        g.disarm();
                    }
                    return;
                }
            }
        });
    }

    fn received(
        &mut self,
        Event {
            source,
            packet,
            gap,
        }: Event,
    ) -> Result<()> {
        if let Source::Frame { reader, .. } = source {
            self.partial.lock().unwrap().remove(&reader);
            self.frames = self.frames.saturating_sub(1);
        }
        if source == Source::Direct && !matches!(packet, Ok(Some(_))) {
            self.direct_readers = self.direct_readers.saturating_sub(1);
        }
        match packet {
            Ok(Some((data, arrived))) => match &mut self.core {
                Cores::Complete(c) => c.push(source.direct(), data, arrived)?,
                Cores::Video(v) => v.receive(source.direct(), data, arrived, gap)?,
            },
            end if source == Source::Relay => {
                end?;
                self.relay = Relay::Ended;
            }
            Err(e) => debug!(lane = ?self.lane, ?source, "a session stream ended: {e:#}"),
            Ok(None) => {}
        }
        Ok(())
    }

    pub async fn next(&mut self) -> Result<Option<Frame>> {
        loop {
            match self.next_video().await? {
                Some(Video::Frame(f)) => return Ok(Some(f)),
                Some(_) => {}
                None => return Ok(None),
            }
        }
    }

    pub async fn next_video(&mut self) -> Result<Option<Video>> {
        loop {
            let now = Instant::now();
            if let Cores::Video(v) = &mut self.core {
                v.progress = self.partial.lock().unwrap().values().min().copied();
            }
            let out = match &mut self.core {
                Cores::Complete(c) => c.pop()?.map(Video::Frame),
                Cores::Video(v) => v.pop(now),
            };
            if let Some(out) = out {
                return Ok(Some(out));
            }
            let relay_done = match self.relay {
                Relay::Ended => true,
                Relay::Waiting => !self.streams_open,
                Relay::Open => false,
            };
            let (ended, deadline) = match &self.core {
                Cores::Complete(_) => (relay_done, None),
                Cores::Video(v) => (!self.streams_open && self.frames == 0, v.deadline()),
            };
            if ended {
                return Ok(None);
            }
            tokio::select! {
                biased;
                ev = self.rx.recv() => self.received(ev.expect("we keep a sender"))?,
                Some(done) = self.readers.join_next(), if !self.readers.is_empty() => {
                    done.context("session stream reader failed")?;
                }
                s = self.streams.recv(), if self.streams_open => match s {
                    Some(s) => self.add_stream(s)?,
                    None => self.streams_open = false,
                },
                () = sleep_until(deadline) => {}
            }
        }
    }
}

async fn sleep_until(t: Option<Instant>) {
    match t {
        Some(t) => tokio::time::sleep_until(t).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secure::{Sealer, test_lane};
    use airhand_proto::media::{self, VIDEO_HEADER_LEN};
    use airhand_proto::session::Codec;

    fn sealed(s: &mut Sealer, body: &[u8]) -> Vec<u8> {
        s.seal(body).unwrap()
    }

    fn frame(s: &mut Sealer, seq: u32, key: bool, reference: Option<u32>) -> Vec<u8> {
        let h = VideoHeader {
            seq,
            stream: 0,
            key,
            codec: Codec::H264,
            width: 8,
            height: 8,
            capture_us: 0,
            reference,
        };
        let p = media::frame(&h.encode(), &[&[seq as u8]]);
        s.seal(&p[4..]).unwrap()
    }

    fn video(s: &mut Sealer, seq: u32, key: bool) -> Vec<u8> {
        frame(s, seq, key, None)
    }

    fn seq_of(f: &Frame) -> u32 {
        VideoHeader::decode_any(&f.data).unwrap().seq
    }

    #[derive(Debug, PartialEq)]
    enum Got {
        F(u32),
        S(u32),
        L(u32),
        K(u32),
    }

    fn drain(m: &mut VideoCore, now: Instant) -> Vec<Got> {
        std::iter::from_fn(|| m.pop(now))
            .map(|v| match v {
                Video::Frame(f) => Got::F(seq_of(&f)),
                Video::Skipped { seq, .. } => Got::S(seq),
                Video::Lost { decoded } => Got::L(decoded),
                Video::Keyframe { after } => Got::K(after),
            })
            .collect()
    }

    #[test]
    fn complete_lanes_take_the_first_copy() {
        let (mut s, o) = test_lane(true);
        let frames: Vec<Vec<u8>> = (0..6u8).map(|i| sealed(&mut s, &[i])).collect();
        let mut m = Core::new(o);
        let mut got = Vec::new();
        let pop = |m: &mut Core, got: &mut Vec<(u8, bool)>| {
            while let Some(f) = m.pop().unwrap() {
                got.push((f.data[0], f.direct));
            }
        };
        m.push(true, frames[0].clone(), 0).unwrap();
        m.push(true, frames[1].clone(), 0).unwrap();
        pop(&mut m, &mut got);
        m.push(false, frames[0].clone(), 0).unwrap();
        m.push(false, frames[1].clone(), 0).unwrap();
        m.push(true, frames[3].clone(), 0).unwrap();
        m.push(true, frames[4].clone(), 0).unwrap();
        pop(&mut m, &mut got);
        assert_eq!(got, [(0, true), (1, true)]);
        m.push(false, frames[2].clone(), 0).unwrap();
        pop(&mut m, &mut got);
        m.push(false, frames[3].clone(), 0).unwrap();
        m.push(false, frames[4].clone(), 0).unwrap();
        m.push(false, frames[5].clone(), 0).unwrap();
        pop(&mut m, &mut got);
        assert_eq!(
            got,
            [
                (0, true),
                (1, true),
                (2, false),
                (3, true),
                (4, true),
                (5, false)
            ]
        );
        assert!(m.held.is_empty());
    }

    #[test]
    fn the_relay_copy_cannot_skip_frames() {
        let (mut s, o) = test_lane(true);
        let frames: Vec<Vec<u8>> = (0..3u8).map(|i| sealed(&mut s, &[i])).collect();
        let mut m = Core::new(o);
        m.push(false, frames[0].clone(), 0).unwrap();
        assert_eq!(m.pop().unwrap().unwrap().data, [0]);
        m.push(false, frames[0].clone(), 0).unwrap();
        assert!(m.pop().unwrap().is_none());
        assert!(m.push(false, frames[2].clone(), 0).is_err());
        let mut bad = frames[1].clone();
        bad[0] ^= 1;
        m.push(false, bad, 0).unwrap();
        assert!(m.pop().is_err());
    }

    #[test]
    fn early_direct_frames_are_bounded() {
        let (mut s, o) = test_lane(true);
        let big = vec![0u8; MAX_HELD_BYTES / 2];
        let frames: Vec<Vec<u8>> = (0..4).map(|_| sealed(&mut s, &big)).collect();
        let mut m = Core::new(o);
        for f in &frames[1..] {
            m.push(true, f.clone(), 0).unwrap();
        }
        assert_eq!(m.held.len(), 1);
        for f in &frames {
            m.push(false, f.clone(), 0).unwrap();
            assert!(m.pop().unwrap().is_some());
        }
        assert!(m.held.is_empty() && m.held_bytes == 0);
    }

    #[test]
    fn video_waits_for_the_old_path() {
        let (mut s, o) = test_lane(false);
        let f: Vec<Vec<u8>> = (0..6).map(|i| video(&mut s, i, i == 0)).collect();
        let mut m = VideoCore::new(0, o);
        let now = Instant::now();
        m.push(false, f[0].clone(), 0).unwrap();
        m.push(true, f[2].clone(), 0).unwrap();
        m.push(true, f[3].clone(), 0).unwrap();
        assert_eq!(drain(&mut m, now), [Got::F(0)]);
        m.push(false, f[1].clone(), 0).unwrap();
        let mut order = Vec::new();
        while let Some(Video::Frame(f)) = m.pop(now) {
            order.push((seq_of(&f), f.direct));
        }
        assert_eq!(order, [(1, false), (2, true), (3, true)]);
        m.push(false, f[2].clone(), 0).unwrap();
        assert!(m.pop(now).is_none());
        m.push(false, f[5].clone(), 0).unwrap();
        m.push(true, f[4].clone(), 0).unwrap();
        assert_eq!(drain(&mut m, now), [Got::F(4), Got::F(5)]);
    }

    #[test]
    fn video_does_not_wait_for_frames_lost_on_a_dead_path() {
        let (mut s, o) = test_lane(false);
        let f: Vec<Vec<u8>> = (0..10)
            .map(|i| video(&mut s, i, i == 0 || i == 4 || i == 9))
            .collect();
        let mut m = VideoCore::new(0, o);
        let t0 = Instant::now();
        m.push(true, f[0].clone(), 0).unwrap();
        m.push(true, f[1].clone(), 0).unwrap();
        m.push(false, f[4].clone(), 0).unwrap();
        m.push(false, f[5].clone(), 0).unwrap();
        assert_eq!(
            drain(&mut m, t0),
            [Got::F(0), Got::F(1), Got::F(4), Got::F(5)]
        );
        m.push(true, f[3].clone(), 0).unwrap();
        assert!(m.pop(t0).is_none());
    }

    #[test]
    fn a_large_frame_that_is_still_arriving_is_not_lost() {
        let (mut s, o) = test_lane(false);
        let mut m = VideoCore::new(0, o);
        m.rtt_ms = 60.0;
        let t0 = Instant::now();
        let _big_key = frame(&mut s, 1, true, None);
        let d2 = frame(&mut s, 2, false, Some(1));
        m.push(false, d2, 0).unwrap();
        assert!(m.pop(t0).is_none());
        let wait = loss_wait(60.0);
        for i in 1..=3 {
            let now = t0 + wait * i;
            m.progress = Some(now - wait / 2);
            assert!(m.pop(now).is_none(), "{i}");
        }
        let stalled = t0 + wait * 3 + wait / 2;
        assert_eq!(m.deadline(), Some(stalled));
        assert_eq!(drain(&mut m, stalled), [Got::L(0)]);
        let resumed = stalled + loss_repeat(60.0);
        m.progress = Some(resumed);
        assert!(m.pop(resumed).is_none());
        assert_eq!(m.deadline(), Some(resumed + loss_repeat(60.0)));
    }

    #[test]
    fn frames_waiting_for_earlier_ones_arrive_late() {
        let (mut s, o) = test_lane(false);
        let mut m = VideoCore::new(0, o);
        let t0 = Instant::now();
        let base = m.clock_us(t0);
        let ms = Duration::from_millis;
        let f: Vec<Vec<u8>> = (1..=4)
            .map(|seq| frame(&mut s, seq, seq == 1, (seq > 1).then(|| seq - 1)))
            .collect();
        let arrived = |v: Option<Video>| match v {
            Some(Video::Frame(f)) => f.arrived,
            other => panic!("{other:?}"),
        };
        m.push(false, f[0].clone(), base + 1_000).unwrap();
        assert_eq!(arrived(m.pop(t0 + ms(2))), base + 1_000);
        m.push(false, f[2].clone(), base + 20_000).unwrap();
        assert!(m.pop(t0 + ms(21)).is_none());
        m.push(false, f[1].clone(), base + 15_000).unwrap();
        assert_eq!(arrived(m.pop(t0 + ms(90))), base + 15_000);
        assert_eq!(arrived(m.pop(t0 + ms(90))), base + 90_000);
        m.push(false, f[3].clone(), base + 100_000).unwrap();
        assert_eq!(arrived(m.pop(t0 + ms(101))), base + 100_000);
    }

    #[test]
    fn frames_wait_for_their_reference_to_be_retransmitted() {
        let (mut s, o) = test_lane(false);
        let f: Vec<Vec<u8>> = (0..5)
            .map(|i| frame(&mut s, i, i == 0, (i > 0).then(|| i - 1)))
            .collect();
        let mut m = VideoCore::new(0, o);
        m.rtt_ms = 80.0;
        let t0 = Instant::now();
        m.push(false, f[0].clone(), 0).unwrap();
        m.push(false, f[1].clone(), 0).unwrap();
        m.push(false, f[3].clone(), 0).unwrap();
        m.push(false, f[4].clone(), 0).unwrap();
        assert_eq!(drain(&mut m, t0), [Got::F(0), Got::F(1)]);
        assert_eq!(m.deadline(), Some(t0 + loss_wait(80.0)));
        m.push(false, f[2].clone(), 0).unwrap();
        assert_eq!(
            drain(&mut m, t0 + Duration::from_millis(60)),
            [Got::F(2), Got::F(3), Got::F(4)]
        );
        assert_eq!(m.deadline(), None);
    }

    #[test]
    fn a_lost_frame_is_reported_and_recovered_from() {
        let (mut s, o) = test_lane(false);
        let mut m = VideoCore::new(0, o);
        m.rtt_ms = 100.0;
        let t0 = Instant::now();
        let k = frame(&mut s, 1, true, None);
        let d2 = frame(&mut s, 2, false, Some(1));
        let lost = frame(&mut s, 3, false, Some(2));
        let d4 = frame(&mut s, 4, false, Some(3));
        let d5 = frame(&mut s, 5, false, Some(4));
        for f in [&k, &d2, &d4, &d5] {
            m.push(false, f.clone(), 0).unwrap();
        }
        assert_eq!(drain(&mut m, t0), [Got::F(1), Got::F(2)]);
        let wait = loss_wait(100.0);
        assert!(m.pop(t0 + wait / 2).is_none());
        assert_eq!(drain(&mut m, t0 + wait), [Got::L(2)]);
        assert_eq!(m.deadline(), Some(t0 + wait + loss_repeat(100.0)));
        assert!(m.pop(t0 + wait).is_none());
        let again = t0 + wait + loss_repeat(100.0);
        assert_eq!(drain(&mut m, again), [Got::L(2)]);
        let r6 = frame(&mut s, 6, false, Some(1));
        let d7 = frame(&mut s, 7, false, Some(6));
        m.push(false, r6, 0).unwrap();
        m.push(false, d7, 0).unwrap();
        assert_eq!(
            drain(&mut m, again),
            [Got::S(4), Got::S(5), Got::F(6), Got::F(7)]
        );
        m.push(false, lost, 0).unwrap();
        assert!(m.pop(again).is_none() && m.held.is_empty());
        assert_eq!(m.deadline(), None);
    }

    #[test]
    fn a_late_retransmission_is_still_used() {
        let (mut s, o) = test_lane(false);
        let mut m = VideoCore::new(0, o);
        let t0 = Instant::now();
        let k = frame(&mut s, 1, true, None);
        let slow = frame(&mut s, 2, false, Some(1));
        let d3 = frame(&mut s, 3, false, Some(2));
        m.push(false, k, 0).unwrap();
        m.push(false, d3, 0).unwrap();
        assert_eq!(drain(&mut m, t0), [Got::F(1)]);
        let late = t0 + loss_wait(DEFAULT_RTT_MS);
        assert_eq!(drain(&mut m, late), [Got::L(1)]);
        m.push(false, slow, 0).unwrap();
        assert_eq!(drain(&mut m, late), [Got::F(2), Got::F(3)]);
        let r = frame(&mut s, 4, false, Some(1));
        m.push(false, r, 0).unwrap();
        assert_eq!(drain(&mut m, late), [Got::F(4)]);
    }

    #[test]
    fn frames_fall_back_to_a_keyframe() {
        let (mut s, o) = test_lane(false);
        let mut m = VideoCore::new(0, o);
        let t0 = Instant::now();
        let k = frame(&mut s, 1, true, None);
        let _lost = frame(&mut s, 2, false, Some(1));
        let d3 = frame(&mut s, 3, false, Some(2));
        m.push(false, k, 0).unwrap();
        m.push(false, d3, 0).unwrap();
        assert_eq!(drain(&mut m, t0), [Got::F(1)]);
        let got = drain(&mut m, t0 + VIDEO_WAIT);
        assert_eq!(got, [Got::L(1), Got::K(1)]);
        assert_eq!(m.held.len(), 1);
        let key = frame(&mut s, 4, true, None);
        m.push(false, key, 0).unwrap();
        assert_eq!(drain(&mut m, t0 + VIDEO_WAIT), [Got::S(3), Got::F(4)]);
    }

    #[test]
    fn a_reference_that_was_never_decoded_is_not_decodable() {
        let (mut s, o) = test_lane(false);
        let mut m = VideoCore::new(0, o);
        let t0 = Instant::now();
        m.push(false, frame(&mut s, 1, true, None), 0).unwrap();
        m.push(false, frame(&mut s, 2, false, Some(77)), 0).unwrap();
        assert_eq!(drain(&mut m, t0), [Got::F(1), Got::S(2)]);
    }

    #[tokio::test]
    async fn frame_streams_come_and_go() {
        let (client, server) = crate::tests::quic_pair().await;
        let (mut s, o) = test_lane(false);
        let (tx, rx) = mpsc::unbounded_channel();
        let mut m = Merge::new(SessionLane::Video(0), o, rx);
        let accept = async || server.accept_uni().await.unwrap();
        for seq in 0..3u32 {
            let mut send = client.open_uni().await.unwrap();
            let f = frame(&mut s, seq, seq == 0, seq.checked_sub(1));
            let mut wire = (f.len() as u32).to_le_bytes().to_vec();
            wire.extend_from_slice(&f);
            send.write_all(&wire).await.unwrap();
            if seq == 1 {
                send.reset(0u32.into()).unwrap();
            } else {
                send.finish().unwrap();
            }
            tx.send(LaneStream {
                recv: accept().await,
                via: Via::Relay,
            })
            .unwrap();
        }
        let first = tokio::time::timeout(Duration::from_secs(2), m.next_video())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(first, Some(Video::Frame(f)) if seq_of(&f) == 0));
        drop(tx);
        let mut rest = Vec::new();
        while let Some(v) = tokio::time::timeout(Duration::from_secs(3), m.next_video())
            .await
            .unwrap()
            .unwrap()
        {
            rest.push(match v {
                Video::Frame(f) => Got::F(seq_of(&f)),
                Video::Skipped { seq, .. } => Got::S(seq),
                Video::Lost { decoded } => Got::L(decoded),
                Video::Keyframe { after } => Got::K(after),
            });
            assert!(rest.len() <= 2, "unexpected frame events: {rest:?}");
        }
        assert!(
            rest.is_empty() || rest == [Got::F(1), Got::F(2)],
            "{rest:?}"
        );
    }

    #[tokio::test]
    async fn a_video_stream_delivers_only_its_first_frame() {
        let (client, server) = crate::tests::quic_pair().await;
        let (mut sealer, opener) = test_lane(false);
        let (tx, rx) = mpsc::unbounded_channel();
        let mut video = Merge::new(SessionLane::Video(0), opener, rx);
        let mut send = client.open_uni().await.unwrap();
        for seq in [1, 2] {
            let data = frame(&mut sealer, seq, true, None);
            send.write_all(&(data.len() as u32).to_le_bytes())
                .await
                .unwrap();
            send.write_all(&data).await.unwrap();
        }
        send.finish().unwrap();
        tx.send(LaneStream {
            recv: server.accept_uni().await.unwrap(),
            via: Via::Relay,
        })
        .unwrap();
        drop(tx);
        assert!(
            matches!(video.next_video().await.unwrap(), Some(Video::Frame(f)) if seq_of(&f) == 1)
        );
        assert!(video.next_video().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_stalled_frame_stream_is_reported_but_a_slow_one_is_not() {
        let (client, server) = crate::tests::quic_pair().await;
        let (mut s, o) = test_lane(false);
        let (tx, rx) = mpsc::unbounded_channel();
        let mut m = Merge::new(SessionLane::Video(0), o, rx);
        m.set_rtt(100.0);
        let wire = |f: Vec<u8>| [&(f.len() as u32).to_le_bytes()[..], &f].concat();
        let accept = async |tx: &mpsc::UnboundedSender<LaneStream>| {
            let recv = server.accept_uni().await.unwrap();
            tx.send(LaneStream {
                recv,
                via: Via::Relay,
            })
            .unwrap();
        };
        let big = async |s: &mut Sealer, seq: u32, key: bool, reference: Option<u32>| {
            let h = VideoHeader {
                seq,
                stream: 0,
                key,
                codec: Codec::H264,
                width: 8,
                height: 8,
                capture_us: 0,
                reference,
            };
            let p = media::frame(&h.encode(), &[&vec![seq as u8; 100_000]]);
            let bytes = wire(s.seal(&p[4..]).unwrap());
            let mut send = client.open_uni().await.unwrap();
            send.write_all(&bytes[..10_000]).await.unwrap();
            (send, bytes)
        };
        let small = async |s: &mut Sealer, seq: u32, reference: u32| {
            let mut send = client.open_uni().await.unwrap();
            send.write_all(&wire(frame(s, seq, false, Some(reference))))
                .await
                .unwrap();
            send.finish().unwrap();
        };
        let next = async |m: &mut Merge| match tokio::time::timeout(
            Duration::from_secs(3),
            m.next_video(),
        )
        .await
        .expect("nothing came")
        .unwrap()
        .unwrap()
        {
            Video::Frame(f) => Got::F(seq_of(&f)),
            Video::Skipped { seq, .. } => Got::S(seq),
            Video::Lost { decoded } => Got::L(decoded),
            Video::Keyframe { after } => Got::K(after),
        };

        let (mut key, bytes) = big(&mut s, 1, true, None).await;
        accept(&tx).await;
        small(&mut s, 2, 1).await;
        accept(&tx).await;
        let slowly = tokio::spawn(async move {
            for piece in bytes[10_000..].chunks(10_000) {
                tokio::time::sleep(Duration::from_millis(20)).await;
                key.write_all(piece).await.unwrap();
            }
            key.finish().unwrap();
            key
        });
        assert_eq!(next(&mut m).await, Got::F(1));
        assert_eq!(next(&mut m).await, Got::F(2));
        let _key = slowly.await.unwrap();

        let (_stuck, _) = big(&mut s, 3, false, Some(2)).await;
        accept(&tx).await;
        let started = Instant::now();
        let mut reference = 3;
        let got = loop {
            tokio::select! {
                got = next(&mut m) => break got,
                () = tokio::time::sleep(Duration::from_millis(16)) => {
                    reference += 1;
                    small(&mut s, reference, reference - 1).await;
                    accept(&tx).await;
                }
            }
        };
        assert_eq!(got, Got::L(2));
        assert!(
            started.elapsed() < Duration::from_millis(600),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn stalls_are_counted_for_the_report() {
        let (mut s, o) = test_lane(false);
        let mut m = VideoCore::new(0, o);
        let t0 = Instant::now();
        let f: Vec<Vec<u8>> = (0..7)
            .map(|i| frame(&mut s, i, i == 0, (i > 0).then(|| i - 1)))
            .collect();
        let stalled = STALL * 2;
        let short = STALL / 2;
        m.receive(false, f[0].clone(), 0, stalled).unwrap();
        m.receive(false, f[2].clone(), 0, short).unwrap();
        m.receive(false, f[1].clone(), 0, stalled).unwrap();
        m.receive(false, f[4].clone(), 0, short).unwrap();
        m.receive(false, f[3].clone(), 0, short).unwrap();
        assert_eq!(drain(&mut m, t0).len(), 5);
        m.receive(false, f[6].clone(), 0, Duration::ZERO).unwrap();
        assert!(drain(&mut m, t0).is_empty());
        let late = t0 + loss_wait(DEFAULT_RTT_MS);
        assert_eq!(drain(&mut m, late), [Got::L(4)]);
        let r = frame(&mut s, 7, true, None);
        m.push(false, r, 0).unwrap();
        assert_eq!(drain(&mut m, late), [Got::S(6), Got::F(7)]);
        m.receive(false, f[5].clone(), 0, short).unwrap();
        let r = m.stats.take();
        assert_eq!((r.frames, r.stalled), (8, 2));
    }

    #[test]
    fn delivered_frames_carry_their_payload() {
        let (mut s, o) = test_lane(false);
        let mut m = VideoCore::new(0, o);
        m.push(false, video(&mut s, 0, true), 7).unwrap();
        let Some(Video::Frame(f)) = m.pop(Instant::now()) else {
            panic!()
        };
        assert_eq!((f.data.len(), f.arrived), (VIDEO_HEADER_LEN + 1, 7));
    }

    #[test]
    fn skipped_frames_still_trigger_recovery_when_buffer_drains() {
        let (mut s, o) = test_lane(false);
        let mut m = VideoCore::new(0, o);
        m.rtt_ms = 100.0;
        let t0 = Instant::now();
        m.push(false, frame(&mut s, 1, true, None), 0).unwrap();
        let _lost_2 = frame(&mut s, 2, false, Some(1));
        assert_eq!(drain(&mut m, t0), [Got::F(1)]);

        // Fill buffer to MAX_HELD_FRAMES with chained undecodable deltas (3..=66).
        for seq in 3..=(MAX_HELD_FRAMES as u32 + 2) {
            m.push(false, frame(&mut s, seq, false, Some(seq - 1)), 0)
                .unwrap();
        }
        let popped = drain(&mut m, t0);
        assert_eq!(popped.len(), MAX_HELD_FRAMES);
        assert!(popped.iter().all(|g| matches!(g, Got::S(_))));
        assert!(m.held.is_empty());

        let wait = loss_wait(100.0);
        assert_eq!(drain(&mut m, t0 + wait), [Got::L(1)]);
        assert_eq!(drain(&mut m, t0 + VIDEO_WAIT), [Got::L(1), Got::K(1)]);
    }
}
