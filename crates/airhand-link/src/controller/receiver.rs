use std::collections::VecDeque;

use airhand_proto::SessionLane;
use airhand_proto::datagram;
use airhand_proto::session::{ControllerDatagram, HostDatagram, HostMsg};
use anyhow::{Context, Result};
use bytes::Bytes;
use tokio::sync::{mpsc, watch};
use tracing::debug;

use crate::audio::Unbundler;
use crate::lanes::Via;
use crate::merge::{Merge, Video, VideoStats};
use crate::paths::DatagramSender;
use crate::secure::Opener;
use crate::tasks::OwnedTask;
use crate::transport::{next_msg, open_datagram};

#[derive(Debug)]
pub enum FromHost {
    Control(HostMsg),
    Pong(u64),
    Video {
        stream: u8,
        packet: Vec<u8>,
        arrived: u64,
        direct: bool,
    },
    VideoEvent(u8, Video),
    Audio(Vec<u8>),
}

pub struct HostReceiver {
    control: Merge,
    bulk: Merge,
    video: VideoLanes,
    audio: (mpsc::Receiver<Bytes>, Opener),
    datagrams: (mpsc::Receiver<(Via, Bytes)>, Opener),
    echo: DatagramSender,
    bulk_open: bool,
    audio_open: bool,
    datagrams_open: bool,
    unbundler: Unbundler,
    audio_out: VecDeque<Vec<u8>>,
}

impl HostReceiver {
    pub(crate) fn new(
        control: Merge,
        bulk: Merge,
        video: Vec<Merge>,
        audio: (mpsc::Receiver<Bytes>, Opener),
        datagrams: (mpsc::Receiver<(Via, Bytes)>, Opener),
        echo: DatagramSender,
    ) -> Self {
        Self {
            control,
            bulk,
            video: VideoLanes::start(video),
            audio,
            datagrams,
            echo,
            bulk_open: true,
            audio_open: true,
            datagrams_open: true,
            unbundler: Unbundler::default(),
            audio_out: VecDeque::new(),
        }
    }

    pub fn set_rtt(&mut self, rtt_ms: f64) {
        self.video.rtt.send_replace(rtt_ms);
    }

    pub fn video_stats(&self) -> Vec<VideoStats> {
        self.video.stats.clone()
    }

    pub fn merge_debug(&self) -> Vec<crate::debug::MergeDebug> {
        self.video.debug.clone()
    }

    pub async fn recv(&mut self) -> Result<FromHost> {
        loop {
            if let Some(p) = self.audio_out.pop_front() {
                return Ok(FromHost::Audio(p));
            }
            tokio::select! {
                biased;
                m = next_msg::<HostMsg>(&mut self.control, SessionLane::Control) => {
                    return Ok(FromHost::Control(m?.context("control stream ended")?));
                }
                d = self.datagrams.0.recv(), if self.datagrams_open => match d {
                    Some((via, d)) => match open_datagram(&mut self.datagrams.1, &d) {
                        Some(HostDatagram::Pong { t }) => return Ok(FromHost::Pong(t)),
                        Some(HostDatagram::Probe { t }) => {
                            self.echo.send_on(via, &ControllerDatagram::Echo { t });
                        }
                        None => {}
                    },
                    None => self.datagrams_open = false,
                },
                m = next_msg::<HostMsg>(&mut self.bulk, SessionLane::Bulk), if self.bulk_open => match m? {
                    Some(m) => return Ok(FromHost::Control(m)),
                    None => self.bulk_open = false,
                },
                d = self.audio.0.recv(), if self.audio_open => match d {
                    Some(d) => self.open_audio(&d),
                    None => self.audio_open = false,
                },
                v = self.video.rx.recv(), if self.video.open > 0 => match v {
                    Some((stream, f)) => match f? {
                        Some(Video::Frame(f)) => {
                            return Ok(FromHost::Video {
                                stream,
                                packet: f.data,
                                arrived: f.arrived,
                                direct: f.direct,
                            });
                        }
                        Some(other) => return Ok(FromHost::VideoEvent(stream, other)),
                        None => self.video.open -= 1,
                    },
                    None => self.video.open = 0,
                },
            }
        }
    }

    fn open_audio(&mut self, d: &[u8]) {
        let Some(sealed) = d.get(datagram::HEADER..) else {
            return;
        };
        let mut plain = sealed.to_vec();
        if let Err(e) = self.audio.1.open(&mut plain) {
            debug!("dropped an audio datagram: {e:#}");
            return;
        }
        let recovered = self.unbundler.unbundle(&plain, &mut self.audio_out);
        if recovered > 0 {
            debug!(
                recovered,
                "recovered audio packets that didn't arrive on their own"
            );
        }
    }
}

type VideoOut = (u8, Result<Option<Video>>);

struct VideoLanes {
    rx: mpsc::Receiver<VideoOut>,
    rtt: watch::Sender<f64>,
    stats: Vec<VideoStats>,
    debug: Vec<crate::debug::MergeDebug>,
    open: usize,
    _tasks: Vec<OwnedTask<()>>,
}

impl VideoLanes {
    const QUEUE: usize = 2;

    fn start(video: Vec<Merge>) -> Self {
        let (tx, rx) = mpsc::channel(Self::QUEUE * video.len().max(1));
        let (rtt, _) = watch::channel(0.0);
        let stats = video.iter().map(Merge::stats).collect();
        let debug = video.iter().map(Merge::debug).collect();
        let open = video.len();
        let tasks = video
            .into_iter()
            .enumerate()
            .map(|(stream, merge)| {
                OwnedTask(tokio::spawn(pump(
                    stream as u8,
                    merge,
                    tx.clone(),
                    rtt.subscribe(),
                )))
            })
            .collect();
        Self {
            rx,
            rtt,
            stats,
            debug,
            open,
            _tasks: tasks,
        }
    }
}

async fn pump(
    stream: u8,
    mut merge: Merge,
    tx: mpsc::Sender<VideoOut>,
    mut rtt: watch::Receiver<f64>,
) {
    loop {
        tokio::select! {
            changed = rtt.changed() => {
                if changed.is_err() {
                    return;
                }
                merge.set_rtt(*rtt.borrow_and_update());
            }
            v = merge.next_video() => {
                let end = !matches!(v, Ok(Some(_)));
                if tx.send((stream, v)).await.is_err() || end {
                    return;
                }
            }
        }
    }
}
