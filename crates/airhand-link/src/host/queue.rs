use std::sync::Arc;

use airhand_proto::SessionLane;
use airhand_proto::framing;
use airhand_proto::handshake::SEAL_OVERHEAD;
use airhand_proto::session::{HostMsg, MAX_GAMEPADS};
use bytes::Bytes;

use crate::queue::{Item, Limit, Mailbox};
use crate::transport::Frames;

const CONTROL_MESSAGES: usize = 32;
const BULK_MESSAGES: usize = 32;
const BULK_BYTES: usize = 4 * 1024 * 1024;

const CONTROL: usize = 0;
const BULK: usize = 1;
const LIMITS: [Limit; 2] = [
    Limit {
        messages: CONTROL_MESSAGES,
        bytes: usize::MAX,
    },
    Limit {
        messages: BULK_MESSAGES,
        bytes: BULK_BYTES,
    },
];
const DISPLAYS: usize = 0;
const CURSOR: usize = 1;
const RUMBLE: usize = 2;
const MEDIA_PATH: usize = RUMBLE + MAX_GAMEPADS as usize;
const SLOTS: usize = MEDIA_PATH + 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Latest(usize),
    Tail,
    Queued { lane: usize, before: Option<usize> },
}

impl Place {
    fn of(msg: &HostMsg) -> Self {
        let lane = match msg.lane() {
            SessionLane::Bulk => BULK,
            SessionLane::Control | SessionLane::Video(_) | SessionLane::File | SessionLane::PortForward => CONTROL,
        };
        let queued = |before| Place::Queued { lane, before };
        match msg {
            HostMsg::Displays { .. } => Place::Latest(DISPLAYS),
            HostMsg::Hello(_) => queued(Some(DISPLAYS)),
            HostMsg::Cursor { .. } => Place::Latest(CURSOR),
            HostMsg::Rumble { pad, .. } if *pad < MAX_GAMEPADS => Place::Latest(RUMBLE + *pad as usize),
            HostMsg::Rumble { .. } => queued(None),
            HostMsg::MediaPath { .. } => Place::Latest(MEDIA_PATH),
            HostMsg::Bye(_) | HostMsg::DeviceAction(_) => Place::Tail,
            HostMsg::Notice(_)
            | HostMsg::Encoder(_)
            | HostMsg::CursorImage { .. }
            | HostMsg::Clipboard { .. }
            | HostMsg::Direct(_)
            | HostMsg::Mic { .. }
            | HostMsg::Camera { .. }
            | HostMsg::Annotation { .. }
            | HostMsg::HostMute { .. }
            | HostMsg::Privacy { .. }
            | HostMsg::Gamepad { .. }
            | HostMsg::Files(_)
            | HostMsg::Applications { .. }
            | HostMsg::Terminal(_)
            | HostMsg::VirtualDisplay { .. }
            | HostMsg::Unlock { .. } => queued(None),
        }
    }

    fn lane(self) -> usize {
        match self {
            Place::Latest(_) | Place::Tail => CONTROL,
            Place::Queued { lane, .. } => lane,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Encoded {
    bytes: Bytes,
    place: Place,
}

impl Encoded {
    pub fn lane(&self) -> SessionLane {
        match self.place.lane() {
            BULK => SessionLane::Bulk,
            _ => SessionLane::Control,
        }
    }

    pub fn bytes(&self) -> &Bytes {
        &self.bytes
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SendError {
    #[error("the session's send queue is full")]
    Full,
    #[error("the session's send queue is closed")]
    Closed,
    #[error("message exceeds its lane's frame budget")]
    TooLarge,
}

struct Shared {
    lanes: [Mailbox<()>; 2],
}

struct Alive(Arc<Shared>);

impl Drop for Alive {
    fn drop(&mut self) {
        for lane in &self.0.lanes {
            lane.finish();
        }
    }
}

#[derive(Clone)]
pub struct Outbox {
    shared: Arc<Shared>,
    _alive: Arc<Alive>,
}

pub struct LaneReceiver {
    shared: Arc<Shared>,
    lane: usize,
}

pub fn channel() -> (Outbox, LaneReceiver, LaneReceiver) {
    let shared = Arc::new(Shared {
        lanes: [Mailbox::new(SLOTS), Mailbox::new(0)],
    });
    let receiver = |lane| LaneReceiver {
        shared: shared.clone(),
        lane,
    };
    (
        Outbox {
            shared: shared.clone(),
            _alive: Arc::new(Alive(shared.clone())),
        },
        receiver(CONTROL),
        receiver(BULK),
    )
}

impl Outbox {
    pub fn encode(msg: &HostMsg) -> Encoded {
        Encoded {
            bytes: Bytes::from(framing::encode_with_spare(msg, SEAL_OVERHEAD)),
            place: Place::of(msg),
        }
    }

    pub fn send(&self, msg: &HostMsg) -> Result<(), SendError> {
        self.send_encoded(Self::encode(msg))
    }

    pub fn send_encoded(&self, msg: Encoded) -> Result<(), SendError> {
        if msg.bytes.len() - framing::PREFIX + SEAL_OVERHEAD > msg.lane().max_frame_size() {
            return Err(SendError::TooLarge);
        }
        let index = msg.place.lane();
        let lane = &self.shared.lanes[index];
        {
            let mut m = lane.lock();
            if m.closed {
                return Err(SendError::Closed);
            }
            match msg.place {
                Place::Latest(slot) => m.set(slot, msg.bytes),
                Place::Tail => m.set_tail(msg.bytes),
                Place::Queued { before, .. } => {
                    if m.full(LIMITS[index], msg.bytes.len()) {
                        return Err(SendError::Full);
                    }
                    m.push_back(Item {
                        bytes: msg.bytes,
                        before,
                        meta: (),
                    });
                }
            }
        }
        lane.wake();
        Ok(())
    }
}

impl LaneReceiver {
    pub async fn recv(&mut self) -> Option<Bytes> {
        self.shared.lanes[self.lane].recv(|_| {}).await
    }

    pub fn try_recv(&mut self) -> Option<Bytes> {
        self.shared.lanes[self.lane].try_recv()
    }
}

impl Frames for LaneReceiver {
    async fn next(&mut self) -> Option<Bytes> {
        self.recv().await
    }
}

impl Drop for LaneReceiver {
    fn drop(&mut self) {
        self.shared.lanes[self.lane].close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_proto::session::{
        ByeReason, CursorRef, CursorShape, CursorVisibility, DisplayInfo, HostHello, Notice,
        Platform,
    };
    use std::time::Duration;

    fn decode(b: &Bytes) -> HostMsg {
        framing::decode_known(&b[framing::PREFIX..]).unwrap()
    }

    fn drain(rx: &mut LaneReceiver) -> Vec<HostMsg> {
        std::iter::from_fn(|| rx.try_recv())
            .map(|b| decode(&b))
            .collect()
    }

    fn display(name: &str) -> DisplayInfo {
        DisplayInfo {
            index: 0,
            name: name.into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            primary: true,
        }
    }

    fn displays(name: &str) -> HostMsg {
        HostMsg::Displays {
            displays: vec![display(name)],
            shown: vec![0],
        }
    }

    fn hello(name: &str) -> HostMsg {
        HostMsg::Hello(HostHello {
            hostname: "PC".into(),
            os: "test".into(),
            version: "0".into(),
            displays: vec![display(name)],
            codecs: vec![],
            platform: Platform::Linux,
            touch: false,
            actions: vec![],
            shown: vec![0],
            streams: 1,
        })
    }

    fn notice() -> HostMsg {
        HostMsg::Notice(Some(Notice::NoDisplays))
    }

    fn cursor(shown: bool, slot: u8) -> HostMsg {
        HostMsg::Cursor {
            visibility: if shown {
                CursorVisibility::Shown
            } else {
                CursorVisibility::Hidden
            },
            shape: Some(CursorRef {
                slot,
                generation: 1,
            }),
        }
    }

    fn image(slot: u8) -> HostMsg {
        HostMsg::CursorImage {
            reference: CursorRef {
                slot,
                generation: 1,
            },
            image: CursorShape {
                width: 1,
                height: 1,
                hot_x: 0,
                hot_y: 0,
                rgba: vec![slot; 4],
            },
        }
    }

    fn clipboard(len: usize) -> HostMsg {
        HostMsg::Clipboard {
            text: "x".repeat(len),
        }
    }

    fn shown(m: &HostMsg) -> &str {
        match m {
            HostMsg::Hello(h) => &h.displays[0].name,
            HostMsg::Displays { displays, .. } => &displays[0].name,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn messages_go_to_their_lane() {
        for (msg, lane) in [
            (displays("a"), SessionLane::Control),
            (hello("a"), SessionLane::Control),
            (notice(), SessionLane::Control),
            (HostMsg::Bye(ByeReason::Kicked), SessionLane::Control),
            (
                HostMsg::Mic {
                    state: airhand_proto::session::MicState::Ready,
                    detail: None,
                },
                SessionLane::Control,
            ),
            (cursor(true, 1), SessionLane::Control),
            (image(1), SessionLane::Bulk),
            (clipboard(3), SessionLane::Bulk),
        ] {
            assert_eq!(msg.lane(), lane, "{msg:?}");
            assert_eq!(Outbox::encode(&msg).lane(), lane, "{msg:?}");
            let (tx, mut control, mut bulk) = channel();
            tx.send(&msg).unwrap();
            let (here, other) = match lane {
                SessionLane::Bulk => (&mut bulk, &mut control),
                _ => (&mut control, &mut bulk),
            };
            assert_eq!(drain(here).len(), 1, "{msg:?}");
            assert!(drain(other).is_empty(), "{msg:?}");
        }
    }

    #[test]
    fn states_go_first_and_keep_only_the_latest() {
        let (tx, mut control, _bulk) = channel();
        tx.send(&notice()).unwrap();
        tx.send(&cursor(true, 1)).unwrap();
        tx.send(&displays("old")).unwrap();
        tx.send(&HostMsg::Bye(ByeReason::Kicked)).unwrap();
        tx.send(&cursor(false, 2)).unwrap();
        tx.send(&displays("new")).unwrap();
        let out = drain(&mut control);
        assert_eq!(out.len(), 4, "{out:?}");
        assert_eq!(shown(&out[0]), "new");
        assert!(matches!(
            out[1],
            HostMsg::Cursor {
                visibility: CursorVisibility::Hidden,
                ..
            }
        ));
        assert!(matches!(out[2], HostMsg::Notice(_)));
        assert!(matches!(out[3], HostMsg::Bye(ByeReason::Kicked)));
        for _ in 0..CONTROL_MESSAGES {
            tx.send(&notice()).unwrap();
        }
        assert_eq!(tx.send(&notice()), Err(SendError::Full));
        tx.send(&HostMsg::Bye(ByeReason::Kicked)).unwrap();
        for t in 0..1000 {
            tx.send(&cursor(t % 2 == 0, 1)).unwrap();
            tx.send(&displays("x")).unwrap();
            tx.send(&HostMsg::MediaPath { direct: t % 2 == 0 }).unwrap();
        }
        let drained = drain(&mut control);
        assert_eq!(
            drained
                .iter()
                .filter(|m| matches!(m, HostMsg::MediaPath { .. }))
                .count(),
            1
        );
        assert!(
            drained
                .iter()
                .any(|m| matches!(m, HostMsg::MediaPath { direct: false }))
        );
        assert_eq!(drained.len(), CONTROL_MESSAGES + 4);
        assert!(matches!(drained.last(), Some(HostMsg::Bye(ByeReason::Kicked))));
    }

    #[test]
    fn displays_never_overtake_hello() {
        let (tx, mut control, _bulk) = channel();
        tx.send(&notice()).unwrap();
        tx.send(&hello("at start")).unwrap();
        tx.send(&displays("changed")).unwrap();
        tx.send(&cursor(true, 7)).unwrap();
        let out = drain(&mut control);
        assert!(matches!(out[0], HostMsg::Cursor { .. }));
        assert!(matches!(out[1], HostMsg::Notice(_)));
        assert_eq!(shown(&out[2]), "at start");
        assert_eq!(shown(&out[3]), "changed");
        assert_eq!(out.len(), 4);
        tx.send(&notice()).unwrap();
        tx.send(&displays("again")).unwrap();
        let out = drain(&mut control);
        assert_eq!(shown(&out[0]), "again");
        tx.send(&displays("stale")).unwrap();
        tx.send(&hello("fresh")).unwrap();
        let out = drain(&mut control);
        assert_eq!(out.len(), 1);
        assert_eq!(shown(&out[0]), "fresh");
    }

    #[test]
    fn rumble_keeps_the_latest_per_pad() {
        let (tx, mut control, _bulk) = channel();
        let rumble = |pad, large| HostMsg::Rumble {
            pad,
            large,
            small: 0,
        };
        for _ in 0..CONTROL_MESSAGES {
            tx.send(&notice()).unwrap();
        }
        for large in 0..100 {
            tx.send(&rumble(0, large)).unwrap();
            tx.send(&rumble(3, large + 1)).unwrap();
        }
        let out = drain(&mut control);
        assert!(matches!(
            out[0],
            HostMsg::Rumble {
                pad: 0,
                large: 99,
                ..
            }
        ));
        assert!(matches!(
            out[1],
            HostMsg::Rumble {
                pad: 3,
                large: 100,
                ..
            }
        ));
        assert_eq!(out.len(), CONTROL_MESSAGES + 2);
        assert_eq!(
            Place::of(&rumble(MAX_GAMEPADS, 1)),
            Place::Queued {
                lane: CONTROL,
                before: None
            }
        );
    }

    #[test]
    fn cursor_state_bypasses_a_full_bulk_lane() {
        let (tx, mut control, _bulk) = channel();
        while tx.send(&clipboard(1 << 20)).is_ok() {}
        tx.send(&cursor(true, 2)).unwrap();
        tx.send(&cursor(false, 2)).unwrap();
        let messages = drain(&mut control);
        assert_eq!(messages.len(), 1);
        assert!(matches!(
            messages[0],
            HostMsg::Cursor {
                visibility: CursorVisibility::Hidden,
                shape: Some(CursorRef { slot: 2, .. })
            }
        ));
    }

    #[test]
    fn bulk_is_bounded_by_bytes_and_does_not_block_control() {
        let (tx, mut control, mut bulk) = channel();
        let mut queued = 0;
        while tx.send(&clipboard(1 << 20)).is_ok() {
            queued += 1;
            assert!(queued < BULK_MESSAGES, "the byte limit must kick in first");
        }
        assert!((2..=4).contains(&queued), "{queued}");
        assert_eq!(tx.send(&clipboard(1 << 20)), Err(SendError::Full));
        tx.send(&image(1)).unwrap();
        tx.send(&image(2)).unwrap();
        tx.send(&notice()).unwrap();
        assert_eq!(drain(&mut control).len(), 1);
        assert_eq!(drain(&mut bulk).len(), queued + 2);
        for _ in 0..BULK_MESSAGES {
            let _ = tx.send(&image(1));
        }
        assert_eq!(tx.send(&image(1)), Err(SendError::Full));
        drain(&mut bulk);
        let huge = Outbox::encode(&clipboard(BULK_BYTES + 1));
        assert_eq!(tx.send_encoded(huge), Err(SendError::TooLarge));
        assert!(bulk.try_recv().is_none());
        let mut h = hello("large");
        if let HostMsg::Hello(ref mut h) = h {
            h.hostname = "x".repeat(airhand_proto::MAX_CONTROL_MSG);
        }
        assert_eq!(tx.send(&h), Err(SendError::TooLarge));
    }

    #[tokio::test]
    async fn closing() {
        let (tx, mut control, mut bulk) = channel();
        let tx2 = tx.clone();
        tx.send(&cursor(true, 1)).unwrap();
        tx.send(&HostMsg::Bye(ByeReason::Kicked)).unwrap();
        drop(tx);
        assert!(matches!(
            decode(&control.recv().await.unwrap()),
            HostMsg::Cursor { .. }
        ));
        assert!(matches!(
            decode(&control.recv().await.unwrap()),
            HostMsg::Bye(_)
        ));
        assert!(
            tokio::time::timeout(Duration::from_millis(10), control.recv())
                .await
                .is_err()
        );
        tx2.send(&notice()).unwrap();
        drop(tx2);
        assert!(matches!(
            decode(&control.recv().await.unwrap()),
            HostMsg::Notice(_)
        ));
        assert!(control.recv().await.is_none());
        assert!(bulk.recv().await.is_none());

        let (tx, control, mut bulk) = channel();
        tx.send(&notice()).unwrap();
        drop(control);
        assert_eq!(tx.send(&notice()), Err(SendError::Closed));
        assert_eq!(tx.send(&cursor(true, 1)), Err(SendError::Closed));
        tx.send(&clipboard(1)).unwrap();
        assert!(bulk.try_recv().is_some());
    }

    #[tokio::test]
    async fn the_writer_is_woken() {
        let (tx, mut control, _bulk) = channel();
        let writer = tokio::spawn(async move { control.recv().await.map(|b| decode(&b)) });
        tokio::time::sleep(Duration::from_millis(10)).await;
        tx.send(&notice()).unwrap();
        assert!(matches!(writer.await.unwrap(), Some(HostMsg::Notice(_))));
    }
}
