use crate::Problem;
use crate::clock::now_us;
use crate::queue::{Item, Limit, Mail, Mailbox};
use crate::transport::Frames;
use airhand_proto::{
    framing,
    session::{ControllerMsg, INPUT_MAX_AGE, InputEvent, MAX_GAMEPADS},
};
use bytes::Bytes;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tracing::warn;

const LIMIT: Limit = Limit {
    messages: 128,
    bytes: 2 * 1024 * 1024,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Annotation,
    Input,
    Move,
    Delta,
    Pad(u8, u16),
    Command,
}

impl Kind {
    fn is_input(self) -> bool {
        !matches!(self, Kind::Command | Kind::Annotation)
    }
}

struct Meta {
    kind: Kind,
    delta: (i32, i32),
    at: Instant,
    t: u64,
    removed: u8,
}

pub(super) const PAD_REFRESH: Duration = Duration::from_millis(500);

#[derive(Default)]
struct Pads([Option<InputEvent>; MAX_GAMEPADS as usize]);

impl Pads {
    fn saw(&mut self, events: &[InputEvent]) {
        for e in events {
            match *e {
                InputEvent::Gamepad { pad, .. } if pad < MAX_GAMEPADS => {
                    self.0[pad as usize] = Some(e.clone());
                }
                InputEvent::GamepadRemoved { pad } if pad < MAX_GAMEPADS => {
                    self.0[pad as usize] = None
                }
                InputEvent::ReleaseAll => {
                    for (pad, s) in (0..).zip(&mut self.0) {
                        if s.is_some() {
                            *s = Some(at_rest(pad));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn held(&self) -> impl Iterator<Item = &InputEvent> {
        self.0
            .iter()
            .zip(0..)
            .filter_map(|(s, pad)| s.as_ref().filter(|s| **s != at_rest(pad)))
    }
}

fn at_rest(pad: u8) -> InputEvent {
    InputEvent::Gamepad {
        pad,
        buttons: 0,
        left_trigger: 0,
        right_trigger: 0,
        left_x: 0,
        left_y: 0,
        right_x: 0,
        right_y: 0,
    }
}

fn removed_pads(events: &[InputEvent]) -> u8 {
    events.iter().fold(0, |r, e| match *e {
        InputEvent::GamepadRemoved { pad } if pad < MAX_GAMEPADS => r | (1 << pad),
        _ => r,
    })
}

const SETTINGS: usize = 0;
const SLOTS: usize = 1;

struct Shared {
    mail: Mailbox<Meta>,
    failed: AtomicBool,
    disconnected: AtomicBool,
    pads: Mutex<Pads>,
    space: Notify,
}

#[derive(Clone)]
pub(super) struct Sender(Arc<Shared>);
pub(super) struct Receiver(Arc<Shared>);

pub(super) fn channel() -> (Sender, Receiver) {
    let shared = Arc::new(Shared {
        mail: Mailbox::new(SLOTS),
        failed: AtomicBool::new(false),
        disconnected: AtomicBool::new(false),
        pads: Mutex::default(),
        space: Notify::new(),
    });
    (Sender(shared.clone()), Receiver(shared))
}

fn encode(msg: &ControllerMsg) -> Result<Bytes, Problem> {
    let bytes = framing::encode_with_spare(msg, airhand_proto::handshake::SEAL_OVERHEAD);
    if msg.lane() != airhand_proto::SessionLane::Control
        || bytes.len() - framing::PREFIX + airhand_proto::handshake::SEAL_OVERHEAD
            > airhand_proto::MAX_CONTROL_MSG
    {
        return Err(Problem::failed(
            "controller message exceeds its lane budget",
        ));
    }
    Ok(Bytes::from(bytes))
}

pub(super) fn input(events: Vec<InputEvent>) -> ControllerMsg {
    ControllerMsg::Input {
        t: now_us(),
        events,
    }
}

fn delta_msg(t: u64, (dx, dy): (i32, i32)) -> ControllerMsg {
    ControllerMsg::Input {
        t,
        events: vec![InputEvent::MouseDelta { dx, dy }],
    }
}

fn drop_input(m: &mut Mail<Meta>, pads: &Mutex<Pads>) -> usize {
    let removed = m
        .items()
        .filter(|i| i.meta.kind.is_input())
        .fold(0, |r, i| r | i.meta.removed);
    let dropped = m.retain(|i| !i.meta.kind.is_input());
    if dropped > 0 {
        let mut events = vec![InputEvent::ReleaseAll];
        events.extend(
            (0..MAX_GAMEPADS)
                .filter(|pad| removed & (1 << pad) != 0)
                .map(|pad| InputEvent::GamepadRemoved { pad }),
        );
        events.extend(pads.lock().unwrap().0.iter().flatten().cloned());
        let t = now_us();
        let release = encode(&ControllerMsg::Input { t, events })
            .expect("releasing keys and at most every gamepad fits the control lane");
        m.push_front(
            release,
            Meta {
                kind: Kind::Input,
                delta: (0, 0),
                at: Instant::now(),
                t,
                removed,
            },
        );
    }
    dropped
}

const INPUT_BUDGET: usize = airhand_proto::MAX_CONTROL_MSG - 128;
fn input_cost(event: &InputEvent) -> usize {
    64 + match event {
        InputEvent::Text { text } => text.len(),
        InputEvent::Key { code, .. } => code.len(),
        _ => 0,
    }
}

impl Sender {
    pub fn send(&self, msg: ControllerMsg) -> Result<(), Problem> {
        let ControllerMsg::Input { t, mut events } = msg else {
            return self.send_one(msg);
        };
        InputEvent::coalesce(&mut events);
        if events.is_empty() {
            return Ok(());
        }
        if events.iter().map(input_cost).sum::<usize>() <= INPUT_BUDGET {
            return self.send_one(ControllerMsg::Input { t, events });
        }
        let mut batch = Vec::new();
        let mut size = 0;
        let mut push = |event: InputEvent| -> Result<(), Problem> {
            let cost = input_cost(&event);
            if cost > INPUT_BUDGET {
                return Err(Problem::failed(
                    "input event exceeds the control lane budget",
                ));
            }
            if size + cost > INPUT_BUDGET {
                self.send_one(ControllerMsg::Input {
                    t,
                    events: std::mem::take(&mut batch),
                })?;
                size = 0;
            }
            size += cost;
            batch.push(event);
            Ok(())
        };
        for event in events {
            match event {
                InputEvent::Text { text } if text.len() + 64 > INPUT_BUDGET => {
                    let mut rest = text.as_str();
                    while !rest.is_empty() {
                        let mut end = rest.len().min(INPUT_BUDGET - 64);
                        while !rest.is_char_boundary(end) {
                            end -= 1;
                        }
                        push(InputEvent::Text {
                            text: rest[..end].to_owned(),
                        })?;
                        rest = &rest[end..];
                    }
                }
                event => push(event)?,
            }
        }
        if !batch.is_empty() {
            self.send_one(ControllerMsg::Input { t, events: batch })?;
        }
        Ok(())
    }

    pub fn failed(&self) -> bool {
        self.0.failed.load(Ordering::Relaxed)
    }

    pub fn disconnected(&self) -> bool {
        self.0.disconnected.load(Ordering::Acquire)
    }

    pub fn disconnect_with_release_all(&self) {
        self.0.disconnected.store(true, Ordering::Release);
        let mail = &self.0.mail;
        let mut m = mail.lock();
        if !m.closed {
            m.retain(|i| !i.meta.kind.is_input());
            if let Ok(bytes) = encode(&input(vec![InputEvent::ReleaseAll])) {
                m.set_tail(bytes);
            }
            m.finished = true;
        }
        drop(m);
        mail.wake();
        self.0.space.notify_waiters();
    }

    pub async fn send_paced(&self, msg: ControllerMsg) -> Result<(), Problem> {
        let bytes = encode(&msg)?;
        let mail = &self.0.mail;
        loop {
            let notified = self.0.space.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut m = mail.lock();
                if m.closed || m.finished {
                    return Err(Problem::SessionEnded);
                }
                if !m.full(LIMIT, bytes.len()) {
                    let res = self.queue(&mut m, &msg, bytes);
                    drop(m);
                    mail.wake();
                    return res;
                }
            }
            notified.await;
        }
    }

    pub fn refresh_pads(&self) -> Result<(), Problem> {
        let mail = &self.0.mail;
        let mut m = mail.lock();
        let held: Vec<InputEvent> = self.0.pads.lock().unwrap().held().cloned().collect();
        let mut result = Ok(());
        for e in held {
            let msg = input(vec![e]);
            result = encode(&msg).and_then(|bytes| self.queue(&mut m, &msg, bytes));
            if result.is_err() {
                break;
            }
        }
        drop(m);
        mail.wake();
        result
    }

    fn send_one(&self, msg: ControllerMsg) -> Result<(), Problem> {
        let bytes = encode(&msg)?;
        let mail = &self.0.mail;
        let mut m = mail.lock();
        let result = self.queue(&mut m, &msg, bytes);
        drop(m);
        mail.wake();
        result
    }

    fn queue(
        &self,
        m: &mut Mail<Meta>,
        msg: &ControllerMsg,
        mut bytes: Bytes,
    ) -> Result<(), Problem> {
        if m.closed || m.finished {
            return Err(Problem::SessionEnded);
        }
        if matches!(msg, ControllerMsg::Settings(_)) {
            m.set(SETTINGS, bytes);
            return Ok(());
        }
        let (kind, delta, t) = match msg {
            ControllerMsg::Input { t, events } => match events[..] {
                [InputEvent::MouseMove { .. }] => (Kind::Move, (0, 0), *t),
                [InputEvent::MouseDelta { dx, dy }] => (Kind::Delta, (dx, dy), *t),
                [InputEvent::Gamepad { pad, buttons, .. }] => (Kind::Pad(pad, buttons), (0, 0), *t),
                _ => (Kind::Input, (0, 0), *t),
            },
            ControllerMsg::Annotate { .. } => (Kind::Annotation, (0, 0), 0),
            _ => (Kind::Command, (0, 0), 0),
        };
        let removed = match msg {
            ControllerMsg::Input { events, .. } => removed_pads(events),
            _ => 0,
        };
        let mut meta = Meta {
            kind,
            delta,
            at: Instant::now(),
            t,
            removed,
        };
        if matches!(kind, Kind::Move | Kind::Delta | Kind::Pad(..))
            && m.back().is_some_and(|i| i.meta.kind == kind)
        {
            let old = m.pop_back().expect("checked above").meta;
            if kind == Kind::Delta {
                meta.delta = (
                    old.delta.0.saturating_add(delta.0),
                    old.delta.1.saturating_add(delta.1),
                );
                meta.at = old.at;
                meta.t = old.t;
                bytes = encode(&delta_msg(meta.t, meta.delta))?;
            }
        }
        if m.full(LIMIT, bytes.len()) {
            let dropped = drop_input(m, &self.0.pads);
            warn!(
                dropped,
                "controller command queue full, dropped the queued input"
            );
            if m.full(LIMIT, bytes.len()) {
                self.0.failed.store(true, Ordering::Relaxed);
                m.close();
                self.0.space.notify_waiters();
                return Err(Problem::failed("controller command queue overflow"));
            }
        }
        m.push_back(Item {
            bytes,
            before: None,
            meta,
        });
        if let ControllerMsg::Input { events, .. } = msg {
            self.0.pads.lock().unwrap().saw(events);
        }
        Ok(())
    }
}

impl Receiver {
    pub async fn recv(&mut self) -> Option<Bytes> {
        let got = self
            .0
            .mail
            .recv(|m| {
                if m.items()
                    .find(|i| i.meta.kind.is_input())
                    .is_some_and(|i| i.meta.at.elapsed() > INPUT_MAX_AGE)
                {
                    let dropped = drop_input(m, &self.0.pads);
                    warn!(
                        dropped,
                        "dropped stale input queued for more than {INPUT_MAX_AGE:?}"
                    );
                }
            })
            .await;
        if got.is_some() {
            self.0.space.notify_waiters();
        }
        got
    }
}

impl Frames for Receiver {
    async fn next(&mut self) -> Option<Bytes> {
        self.recv().await
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.0.mail.close();
        self.0.space.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_proto::session::{MouseButton, QualitySettings, StreamView};
    use std::time::Duration;

    fn decode(b: &Bytes) -> ControllerMsg {
        framing::decode_known(&b[4..]).unwrap()
    }

    fn queued(tx: &Sender) -> Vec<ControllerMsg> {
        tx.0.mail.lock().items().map(|i| decode(&i.bytes)).collect()
    }

    fn events(m: &ControllerMsg) -> &[InputEvent] {
        match m {
            ControllerMsg::Input { events, .. } => events,
            _ => &[],
        }
    }

    fn is_release(m: &ControllerMsg) -> bool {
        events(m) == [InputEvent::ReleaseAll]
    }

    fn settings(fps: u8) -> ControllerMsg {
        ControllerMsg::Settings(QualitySettings {
            fps,
            ..QualitySettings::default()
        })
    }

    const KEYFRAME: ControllerMsg = ControllerMsg::RequestKeyframe {
        after: 0,
        stream: 0,
    };

    #[test]
    fn large_text_batches_keep_order_and_fit_the_control_lane() {
        let (tx, _rx) = channel();
        let text = "😀汉字".repeat(20_000);
        tx.send(ControllerMsg::Input {
            t: 42,
            events: vec![
                InputEvent::Key {
                    code: "ShiftLeft".into(),
                    down: true,
                    caps_lock: Some(false),
                },
                InputEvent::Text { text: text.clone() },
                InputEvent::ReleaseAll,
            ],
        })
        .unwrap();
        let messages = queued(&tx);
        assert!(messages.len() > 1);
        let mut joined = String::new();
        let mut nontext = Vec::new();
        for m in messages {
            let wire = encode(&m).unwrap();
            assert!(
                wire.len() - 4 + airhand_proto::handshake::SEAL_OVERHEAD
                    <= airhand_proto::MAX_CONTROL_MSG
            );
            let ControllerMsg::Input { t, events } = m else {
                panic!()
            };
            assert_eq!(t, 42);
            for e in events {
                match e {
                    InputEvent::Text { text } => joined.push_str(&text),
                    e => nontext.push(e),
                }
            }
        }
        assert_eq!(joined, text);
        assert_eq!(
            nontext,
            [
                InputEvent::Key {
                    code: "ShiftLeft".into(),
                    down: true,
                    caps_lock: Some(false),
                },
                InputEvent::ReleaseAll
            ]
        );
    }

    #[test]
    fn movement_coalesces_without_crossing_key_release() {
        let (tx, _rx) = channel();
        for _ in 0..1000 {
            tx.send(input(vec![InputEvent::MouseMove {
                x: 0.5,
                y: 0.5,
                stream: 0,
            }]))
            .unwrap();
        }
        tx.send(input(vec![InputEvent::ReleaseAll])).unwrap();
        tx.send(input(vec![InputEvent::MouseMove {
            x: 1.0,
            y: 1.0,
            stream: 0,
        }]))
        .unwrap();
        assert_eq!(queued(&tx).len(), 3);
    }

    #[test]
    fn settings_do_not_break_movement_coalescing() {
        let (tx, _rx) = channel();
        for fps in 0..50 {
            tx.send(input(vec![InputEvent::MouseMove {
                x: 0.5,
                y: 0.5,
                stream: 0,
            }]))
            .unwrap();
            tx.send(settings(fps)).unwrap();
            tx.send(input(vec![InputEvent::MouseDelta { dx: 1, dy: 0 }]))
                .unwrap();
        }
        assert_eq!(queued(&tx).len(), 100);
        let (tx, _rx) = channel();
        for fps in 0..50 {
            tx.send(input(vec![InputEvent::MouseMove {
                x: 0.5,
                y: 0.5,
                stream: 0,
            }]))
            .unwrap();
            tx.send(settings(fps)).unwrap();
        }
        assert_eq!(queued(&tx).len(), 1);
    }

    #[tokio::test]
    async fn settings_go_first_and_keep_only_the_latest() {
        let (tx, mut rx) = channel();
        let click = InputEvent::MouseButton {
            button: MouseButton::Left,
            down: true,
        };
        tx.send(input(vec![click.clone()])).unwrap();
        tx.send(KEYFRAME).unwrap();
        tx.send(settings(30)).unwrap();
        tx.send(settings(60)).unwrap();
        let mut out = Vec::new();
        for _ in 0..3 {
            out.push(decode(&rx.recv().await.unwrap()));
        }
        assert!(matches!(out[0], ControllerMsg::Settings(s) if s.fps == 60));
        assert_eq!(events(&out[1]), [click]);
        assert!(matches!(out[2], ControllerMsg::RequestKeyframe { .. }));
        assert!(
            tokio::time::timeout(Duration::from_millis(10), rx.recv())
                .await
                .is_err()
        );
    }

    #[test]
    fn relative_movement_adds_up() {
        let (tx, _rx) = channel();
        for _ in 0..500 {
            tx.send(input(vec![
                InputEvent::MouseDelta { dx: 1, dy: -2 },
                InputEvent::MouseDelta { dx: 1, dy: 0 },
            ]))
            .unwrap();
        }
        let up = InputEvent::MouseButton {
            button: MouseButton::Right,
            down: false,
        };
        tx.send(input(vec![up.clone()])).unwrap();
        tx.send(input(vec![InputEvent::MouseDelta { dx: 5, dy: 5 }]))
            .unwrap();
        let q = queued(&tx);
        assert_eq!(q.len(), 3);
        assert_eq!(
            events(&q[0]),
            [InputEvent::MouseDelta {
                dx: 1000,
                dy: -1000
            }]
        );
        assert_eq!(events(&q[1]), [up]);
        assert_eq!(events(&q[2]), [InputEvent::MouseDelta { dx: 5, dy: 5 }]);
        tx.send(input(vec![InputEvent::MouseMove {
            x: 0.1,
            y: 0.1,
            stream: 0,
        }]))
        .unwrap();
        tx.send(input(vec![InputEvent::MouseDelta { dx: 1, dy: 1 }]))
            .unwrap();
        assert_eq!(queued(&tx).len(), 5);
    }

    #[test]
    fn gamepad_states_coalesce_until_a_button_changes() {
        let (tx, _rx) = channel();
        let pad = |pad, buttons, left_x| {
            input(vec![InputEvent::Gamepad {
                pad,
                buttons,
                left_trigger: 0,
                right_trigger: 0,
                left_x,
                left_y: 0,
                right_x: 0,
                right_y: 0,
            }])
        };
        for x in 0..100 {
            tx.send(pad(0, 0, x)).unwrap();
        }
        tx.send(pad(0, 0x1000, 100)).unwrap();
        tx.send(pad(0, 0, 101)).unwrap();
        tx.send(pad(1, 0, 102)).unwrap();
        tx.send(pad(0, 0, 103)).unwrap();
        let x = |m: &ControllerMsg| match events(m) {
            [InputEvent::Gamepad { left_x, .. }] => *left_x,
            other => panic!("{other:?}"),
        };
        let q = queued(&tx);
        assert_eq!(
            q.iter().map(x).collect::<Vec<_>>(),
            [99, 100, 101, 102, 103]
        );
    }

    fn gamepad(pad: u8, buttons: u16, left_x: i16) -> InputEvent {
        InputEvent::Gamepad {
            pad,
            buttons,
            left_trigger: 0,
            right_trigger: 0,
            left_x,
            left_y: 0,
            right_x: 0,
            right_y: 0,
        }
    }

    #[tokio::test]
    async fn dropping_input_restores_the_gamepads() {
        let (tx, mut rx) = channel();
        tx.send(input(vec![gamepad(0, 0x1000, 100)])).unwrap();
        tx.send(input(vec![gamepad(1, 0, 0)])).unwrap();
        tx.send(input(vec![gamepad(2, 0, 5)])).unwrap();
        tx.send(input(vec![InputEvent::GamepadRemoved { pad: 2 }]))
            .unwrap();
        tx.send(input(vec![gamepad(2, 0x2000, 0)])).unwrap();
        let restore = [
            InputEvent::ReleaseAll,
            InputEvent::GamepadRemoved { pad: 2 },
            gamepad(0, 0x1000, 100),
            gamepad(1, 0, 0),
            gamepad(2, 0x2000, 0),
        ];
        assert_eq!(drop_input(&mut tx.0.mail.lock(), &tx.0.pads), 5);
        assert_eq!(events(&queued(&tx)[0]), restore);
        assert_eq!(drop_input(&mut tx.0.mail.lock(), &tx.0.pads), 1);
        assert_eq!(events(&queued(&tx)[0]), restore);
        assert_eq!(events(&decode(&rx.recv().await.unwrap())), restore);

        tx.send(input(vec![InputEvent::ReleaseAll])).unwrap();
        drop_input(&mut tx.0.mail.lock(), &tx.0.pads);
        assert_eq!(
            events(&queued(&tx)[0]),
            [
                InputEvent::ReleaseAll,
                gamepad(0, 0, 0),
                gamepad(1, 0, 0),
                gamepad(2, 0, 0)
            ]
        );
        let (tx, _rx) = channel();
        tx.send(input(vec![InputEvent::Key {
            code: "KeyA".into(),
            down: true,
            caps_lock: None,
        }]))
        .unwrap();
        drop_input(&mut tx.0.mail.lock(), &tx.0.pads);
        assert!(is_release(&queued(&tx)[0]));
    }

    #[test]
    fn held_gamepads_are_refreshed() {
        let (tx, _rx) = channel();
        tx.send(input(vec![gamepad(0, 0x1000, 0), gamepad(1, 0, 0)]))
            .unwrap();
        tx.refresh_pads().unwrap();
        let q = queued(&tx);
        assert_eq!(q.len(), 2);
        assert_eq!(events(&q[1]), [gamepad(0, 0x1000, 0)]);
        tx.refresh_pads().unwrap();
        assert_eq!(queued(&tx).len(), 2, "merged with the queued state");
        tx.send(input(vec![InputEvent::ReleaseAll])).unwrap();
        tx.refresh_pads().unwrap();
        assert_eq!(queued(&tx).len(), 3, "at rest after releasing all");
        tx.send(input(vec![gamepad(1, 0, -300)])).unwrap();
        tx.refresh_pads().unwrap();
        let q = queued(&tx);
        assert_eq!(q.len(), 4);
        assert_eq!(events(&q[3]), [gamepad(1, 0, -300)]);
        tx.send(input(vec![gamepad(1, 0, 0)])).unwrap();
        tx.refresh_pads().unwrap();
        assert_eq!(events(queued(&tx).last().unwrap()), [gamepad(1, 0, 0)]);
        tx.send(input(vec![InputEvent::GamepadRemoved { pad: 1 }]))
            .unwrap();
        let n = queued(&tx).len();
        tx.refresh_pads().unwrap();
        assert_eq!(queued(&tx).len(), n, "unplugged");
    }

    #[test]
    fn refreshing_never_overtakes_a_release() {
        for _ in 0..20 {
            let (tx, _rx) = channel();
            let refresher = tx.clone();
            let done = Arc::new(AtomicBool::new(false));
            let stop = done.clone();
            let t = std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    refresher.refresh_pads().unwrap();
                }
            });
            for x in 0..200 {
                tx.send(input(vec![gamepad(0, 0x1000, x)])).unwrap();
                tx.send(input(vec![gamepad(0, 0, 0)])).unwrap();
            }
            done.store(true, Ordering::Relaxed);
            t.join().unwrap();
            let last = queued(&tx)
                .iter()
                .flat_map(|m| events(m).to_vec())
                .rfind(|e| matches!(e, InputEvent::Gamepad { pad: 0, .. }));
            assert_eq!(last, Some(gamepad(0, 0, 0)));
        }
    }

    #[tokio::test]
    async fn stale_input_is_dropped_and_keys_released() {
        let (tx, mut rx) = channel();
        let key = |down| {
            input(vec![InputEvent::Key {
                code: "KeyA".into(),
                down,
                caps_lock: None,
            }])
        };
        tx.send(key(true)).unwrap();
        tx.send(ControllerMsg::View {
            streams: vec![StreamView::display(1)],
        })
        .unwrap();
        tx.send(key(false)).unwrap();
        for i in tx.0.mail.lock().items_mut() {
            i.meta.at = Instant::now() - INPUT_MAX_AGE - Duration::from_millis(1);
        }
        assert!(is_release(&decode(&rx.recv().await.unwrap())));
        assert!(matches!(
            decode(&rx.recv().await.unwrap()),
            ControllerMsg::View { ref streams } if streams == &[StreamView::display(1)]
        ));
        tx.send(key(true)).unwrap();
        assert!(matches!(
            decode(&rx.recv().await.unwrap()),
            ControllerMsg::Input { .. }
        ));
        assert!(queued(&tx).is_empty());
    }

    #[test]
    fn input_carries_the_time_it_was_queued() {
        let (tx, _rx) = channel();
        let delta = |t, dx| ControllerMsg::Input {
            t,
            events: vec![InputEvent::MouseDelta { dx, dy: 0 }],
        };
        tx.send(delta(100, 1)).unwrap();
        tx.send(delta(200, 2)).unwrap();
        assert!(matches!(
            &queued(&tx)[..],
            [ControllerMsg::Input { t: 100, events }] if events[..] == [InputEvent::MouseDelta { dx: 3, dy: 0 }]
        ));
        let before = now_us();
        assert_eq!(drop_input(&mut tx.0.mail.lock(), &tx.0.pads), 1);
        let q = queued(&tx);
        assert!(is_release(&q[0]));
        assert!(matches!(q[0], ControllerMsg::Input { t, .. } if t >= before));
        assert!(matches!(input(vec![]), ControllerMsg::Input { t, .. } if t >= before));
    }

    #[tokio::test]
    async fn overflow_drops_input_and_only_fails_without_input_to_drop() {
        let (tx, mut rx) = channel();
        for i in 0..LIMIT.messages * 2 {
            tx.send(input(vec![InputEvent::Key {
                code: "KeyA".into(),
                down: i % 2 == 0,
                caps_lock: None,
            }]))
            .unwrap();
        }
        let q = queued(&tx);
        assert!(q.len() <= LIMIT.messages);
        assert!(q.iter().any(is_release));
        assert!(is_release(&decode(&rx.recv().await.unwrap())));
        assert!(!tx.failed());

        let (tx, mut rx) = channel();
        for _ in 0..LIMIT.messages {
            tx.send(KEYFRAME).unwrap();
        }
        assert!(tx.send(KEYFRAME).is_err());
        assert!(tx.failed());
        assert!(rx.recv().await.is_none());
        assert!(tx.send(settings(1)).is_err());
    }

    #[tokio::test]
    async fn send_paced_waits_for_space_without_overflowing() {
        let (tx, mut rx) = channel();
        for _ in 0..LIMIT.messages {
            tx.send(KEYFRAME).unwrap();
        }
        let tx_bg = tx.clone();
        let waiter = tokio::spawn(async move {
            tx_bg
                .send_paced(ControllerMsg::View {
                    streams: vec![StreamView::display(2)],
                })
                .await
        });
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());
        let first = rx.recv().await.unwrap();
        assert!(matches!(decode(&first), ControllerMsg::RequestKeyframe { .. }));
        waiter.await.unwrap().unwrap();
        assert!(!tx.failed());
    }

    #[tokio::test]
    async fn disconnect_with_release_all_drains_commands_then_releases_and_ends() {
        let (tx, mut rx) = channel();
        tx.send(input(vec![InputEvent::Key {
            code: "KeyA".into(),
            down: true,
            caps_lock: None,
        }]))
        .unwrap();
        tx.send(ControllerMsg::View {
            streams: vec![StreamView::display(3)],
        })
        .unwrap();
        tx.disconnect_with_release_all();
        assert!(tx.disconnected());
        assert!(
            tx.send(ControllerMsg::View {
                streams: vec![StreamView::display(4)]
            })
            .is_err()
        );

        let m1 = decode(&rx.recv().await.unwrap());
        assert!(matches!(
            m1,
            ControllerMsg::View { ref streams } if streams == &[StreamView::display(3)]
        ));
        let m2 = decode(&rx.recv().await.unwrap());
        assert!(is_release(&m2));
        assert!(rx.recv().await.is_none());
    }
}
