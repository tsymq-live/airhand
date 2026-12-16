use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::Duration;

use crate::terminal::Screen;
use airhand_link::Problem;
use airhand_link::controller::{SessionEvent, SessionUi, UiClosed};
use airhand_proto::media::{self, Kind};

const RELIABLE_MESSAGES: usize = 256;
const RELIABLE_BYTES: usize = 32 * 1024 * 1024;
const AUDIO_MESSAGES: usize = 16;

type Binding = Weak<Mutex<Screen>>;

enum Message {
    Bytes(Vec<u8>),
    Output {
        term: u32,
        data: String,
        bytes: u32,
        screen: Binding,
    },
}

impl Message {
    fn len(&self) -> usize {
        match self {
            Self::Bytes(b) => b.len(),
            Self::Output { data, .. } => data.len(),
        }
    }
}

#[derive(Default)]
struct State {
    reliable: VecDeque<Message>,
    screens: HashMap<u32, Binding>,
    bytes: usize,
    audio: VecDeque<Vec<u8>>,
    stats: Option<Vec<u8>>,
    terminal: Option<Vec<u8>>,
    closed: bool,
}

impl State {
    fn end(&mut self, event: SessionEvent) {
        self.reliable.clear();
        self.screens.clear();
        self.bytes = 0;
        self.audio.clear();
        self.stats = None;
        self.terminal = Some(serde_json::to_vec(&event).expect("session event encodes"));
        self.closed = true;
    }

    fn ready(&self) -> bool {
        self.closed || !self.reliable.is_empty() || !self.audio.is_empty() || self.stats.is_some()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Pop {
    Item(Vec<u8>),
    Timeout,
    Closed,
}

#[derive(Default)]
pub(crate) struct SessionQueue {
    state: Mutex<State>,
    ready: Condvar,
}

impl SessionQueue {
    pub fn bind(&self, term: u32, screen: &Arc<Mutex<Screen>>) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .screens
            .insert(term, Arc::downgrade(screen));
    }

    pub fn unbind(&self, term: u32) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .screens
            .remove(&term);
    }

    fn reliable(&self, bytes: Vec<u8>) -> Result<(), UiClosed> {
        self.enqueue(Message::Bytes(bytes))
    }

    fn enqueue(&self, message: Message) -> Result<(), UiClosed> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.closed {
            return Err(UiClosed);
        }
        // Merge adjacent small writes, never across tabs, lifecycle events or ACK windows.
        if message.len() <= RELIABLE_BYTES - s.bytes
            && let Message::Output {
                term, data, bytes, ..
            } = &message
            && let Some(Message::Output {
                term: last,
                data: buf,
                bytes: n,
                ..
            }) = s.reliable.back_mut()
            && last == term
            && n.saturating_add(*bytes) <= 32 * 1024
            && buf.len() + data.len() <= 64 * 1024
        {
            buf.push_str(data);
            *n += bytes;
            s.bytes += data.len();
            return Ok(());
        }
        if s.reliable.len() >= RELIABLE_MESSAGES || message.len() > RELIABLE_BYTES - s.bytes {
            tracing::warn!(
                queued_bytes = s.bytes,
                queued_messages = s.reliable.len(),
                "Android session consumer fell behind"
            );
            s.end(SessionEvent::Closed {
                reason: Problem::failed("the Android session queue exceeded its budget"),
                retry: true,
            });
            drop(s);
            self.ready.notify_all();
            return Err(UiClosed);
        }
        s.bytes += message.len();
        s.reliable.push_back(message);
        drop(s);
        self.ready.notify_one();
        Ok(())
    }

    pub fn pop(&self, timeout: Duration) -> Pop {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let (mut s, _) = self
            .ready
            .wait_timeout_while(s, timeout, |s| !s.ready())
            .unwrap_or_else(|e| e.into_inner());
        if let Some(end) = s.terminal.take() {
            return Pop::Item(end);
        }
        if let Some(message) = s.reliable.pop_front() {
            s.bytes -= message.len();
            drop(s);
            return Pop::Item(match message {
                Message::Bytes(bytes) => bytes,
                Message::Output {
                    term,
                    data,
                    bytes,
                    screen,
                } => {
                    // On the blocking poller, outside the queue lock. No terminal
                    // contents get JSON-encoded or copied across JNI / C ABI.
                    let Some(screen) = screen.upgrade() else {
                        return Pop::Item(Vec::new());
                    };
                    screen
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .feed(term, &data, bytes)
                }
            });
        }
        if let Some(bytes) = s.stats.take().or_else(|| s.audio.pop_front()) {
            return Pop::Item(bytes);
        }
        if s.closed { Pop::Closed } else { Pop::Timeout }
    }

    pub fn close(&self) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        *s = State {
            closed: true,
            ..State::default()
        };
        drop(s);
        self.ready.notify_all();
    }
}

impl SessionUi for SessionQueue {
    fn packet(&self, packet: Vec<u8>) -> Result<(), UiClosed> {
        if Kind::of(&packet) != Some(Kind::Audio) {
            return self.reliable(packet);
        }
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.closed {
            return Err(UiClosed);
        }
        if packet.len() > media::MAX_AUDIO_PACKET {
            return Ok(());
        }
        if s.audio.len() == AUDIO_MESSAGES {
            s.audio.pop_front();
        }
        s.audio.push_back(packet);
        drop(s);
        self.ready.notify_one();
        Ok(())
    }

    fn event(&self, event: SessionEvent) -> Result<(), UiClosed> {
        if let SessionEvent::TerminalOutput { term, .. } = &event {
            let screen = self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .screens
                .get(term)
                .cloned();
            if let Some(screen) = screen
                && let SessionEvent::TerminalOutput { term, data, bytes } = event
            {
                return self.enqueue(Message::Output {
                    term,
                    data,
                    bytes,
                    screen,
                });
            }
        }
        if let SessionEvent::TerminalExited { term, .. }
        | SessionEvent::TerminalFailed { term, .. } = &event
        {
            self.unbind(*term);
        }
        match event {
            SessionEvent::Closed { .. } | SessionEvent::Stats { .. } => {
                let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if s.closed {
                    return Err(UiClosed);
                }
                if matches!(event, SessionEvent::Closed { .. }) {
                    s.end(event);
                } else {
                    s.stats = Some(serde_json::to_vec(&event).map_err(|_| UiClosed)?);
                }
                drop(s);
                self.ready.notify_all();
                Ok(())
            }
            _ => self.reliable(serde_json::to_vec(&event).map_err(|_| UiClosed)?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_link::flow::{FlowState, MAX_WINDOW};
    use airhand_proto::media::{AudioHeader, VideoHeader};
    use airhand_proto::session::Codec;

    #[test]
    fn stalled_kotlin_can_resume_and_ack_video_after_audio_overflows() {
        let q = SessionQueue::default();
        let mut flow = FlowState::default();
        q.event(SessionEvent::Clipboard { text: "hi".into() })
            .unwrap();
        for seq in 1..=MAX_WINDOW {
            let p = VideoHeader {
                seq,
                stream: 0,
                key: seq == 1,
                codec: Codec::H264,
                width: 1920,
                height: 1080,
                capture_us: 0,
                reference: None,
            }
            .encode()
            .to_vec();
            flow.on_sent(seq, p.len());
            q.packet(p).unwrap();
        }
        for seq in 1..=2048 {
            q.packet(
                AudioHeader {
                    seq,
                    start: seq == 1,
                    capture_us: seq as u64 * 20_000,
                }
                .encode()
                .to_vec(),
            )
            .unwrap();
        }
        let Pop::Item(first) = q.pop(Duration::ZERO) else {
            panic!("expected clipboard item");
        };
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&first).unwrap()["type"],
            "clipboard"
        );
        let mut audio = Vec::new();
        while let Pop::Item(p) = q.pop(Duration::ZERO) {
            if let Some(h) = VideoHeader::decode(&p) {
                flow.on_ack(h.seq, None);
            } else if let Some(h) = AudioHeader::decode(&p) {
                audio.push(h.seq);
            }
        }
        assert_eq!(q.pop(Duration::ZERO), Pop::Timeout);
        assert_eq!(flow.inflight(), 0);
        assert_eq!(audio.len(), AUDIO_MESSAGES);
        assert_eq!(audio.last(), Some(&2048));
    }

    #[test]
    fn reliable_overflow_delivers_a_terminal_event_even_when_full() {
        for large in [false, true] {
            let q = SessionQueue::default();
            if large {
                q.reliable(vec![0; RELIABLE_BYTES]).unwrap();
            } else {
                for _ in 0..RELIABLE_MESSAGES {
                    q.event(SessionEvent::Clipboard { text: "hi".into() })
                        .unwrap();
                }
            }
            assert!(
                q.event(SessionEvent::Clipboard { text: "hi".into() })
                    .is_err()
            );
            assert!(q.packet(vec![1]).is_err());
            let Pop::Item(bytes) = q.pop(Duration::ZERO) else {
                panic!("expected terminal item");
            };
            let end: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(end["type"], "closed");
            assert_eq!(end["retry"], true);
            assert_eq!(q.pop(Duration::ZERO), Pop::Closed);
        }
    }

    #[test]
    fn closing_wakes_a_blocked_consumer() {
        let q = std::sync::Arc::new(SessionQueue::default());
        let reader = q.clone();
        let task = std::thread::spawn(move || reader.pop(Duration::from_secs(10)));
        q.close();
        assert_eq!(task.join().unwrap(), Pop::Closed);
    }

    #[test]
    fn virtual_display_event_serializes_reliably() {
        let q = SessionQueue::default();
        q.event(SessionEvent::VirtualDisplay {
            state: airhand_proto::session::VirtualDisplayState::On,
            display: Some(2),
            width: 2560,
            height: 1440,
            detail: None,
        })
        .unwrap();
        let Pop::Item(bytes) = q.pop(Duration::ZERO) else {
            panic!("expected virtualDisplay item");
        };
        let ev: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            ev,
            serde_json::json!({
                "type": "virtualDisplay",
                "state": "on",
                "display": 2,
                "width": 2560,
                "height": 1440,
                "detail": null,
            })
        );
    }
}
