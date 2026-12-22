use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;

use airhand_proto::session::{DisplayInfo, InputEvent};
use tracing::warn;

use super::Injector;

const MAX_QUEUED: usize = 4 << 20;

const TEXT_PIECE: usize = 512;

pub(super) trait Inject {
    #[cfg(windows)]
    fn prepare(&mut self) {}
    fn handle(&mut self, events: &[InputEvent], display: &DisplayInfo);
    fn release_all(&mut self);
}

impl Inject for Injector {
    #[cfg(windows)]
    fn prepare(&mut self) {
        self.inner.prepare();
    }

    fn handle(&mut self, events: &[InputEvent], display: &DisplayInfo) {
        Injector::handle(self, events, display);
    }

    fn release_all(&mut self) {
        Injector::release_all(self);
    }
}

enum Job {
    #[cfg(windows)]
    Prepare,
    Input {
        events: Vec<InputEvent>,
        displays: Vec<DisplayInfo>,
        cost: usize,
    },
    ReleaseAll,
}

struct Shared {
    queued: AtomicUsize,
    closed: AtomicBool,
}

pub struct InjectorThread {
    tx: Option<mpsc::Sender<Job>>,
    shared: Arc<Shared>,
    dropping: bool,
}

impl InjectorThread {
    pub fn new() -> Self {
        Self::spawn(Injector::new)
    }

    #[cfg(windows)]
    pub fn window(target: Arc<crate::host::capture::window::Target>) -> Self {
        Self::spawn(move || super::windows::WindowInput::new(target))
    }

    #[cfg(target_os = "linux")]
    pub fn wayland(session: crate::host::wayland::Share) -> Self {
        use crate::host::wayland::Share;
        match session {
            Share::Portal(s) => match &s.eis {
                Some(channel) => {
                    let input = channel.injector();
                    Self::spawn(move || input)
                }
                None => Self::spawn(move || super::wayland::WaylandInjector::new(s)),
            },
            Share::Wlr(s) => Self::spawn(move || super::wlr::Input::new(&s)),
        }
    }

    fn spawn<I: Inject>(make: impl FnOnce() -> I + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            queued: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
        });
        let sh = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("airhand-inject".into())
            .spawn(move || run(make(), rx, &sh));
        if let Err(e) = &spawned {
            warn!("can't start the input thread, this controller's input will be ignored: {e}");
        }
        Self {
            tx: spawned.is_ok().then_some(tx),
            shared,
            dropping: false,
        }
    }

    pub fn handle(&mut self, events: Vec<InputEvent>, displays: &[DisplayInfo]) {
        if self.tx.is_none() || displays.is_empty() {
            return;
        }
        let cost = cost(&events);
        let queued = self.shared.queued.load(Ordering::Acquire);
        let room = !self.dropping || queued == 0;
        if !room || queued.saturating_add(cost) > MAX_QUEUED {
            if !self.dropping {
                warn!(
                    queued,
                    "input arrives faster than it can be injected, dropping it until the backlog is gone"
                );
                self.dropping = true;
                self.send(Job::ReleaseAll);
            }
            return;
        }
        self.dropping = false;
        self.shared.queued.fetch_add(cost, Ordering::AcqRel);
        self.send(Job::Input {
            events,
            displays: displays.to_vec(),
            cost,
        });
    }

    /// 确认了握手：可以插 USB 键鼠了。
    #[cfg(windows)]
    pub fn prepare(&mut self) {
        self.send(Job::Prepare);
    }

    pub fn release_all(&mut self) {
        self.send(Job::ReleaseAll);
    }

    pub fn cancel(&mut self) {
        self.shared.closed.store(true, Ordering::Release);
        self.tx = None;
    }

    fn send(&mut self, job: Job) {
        if let Some(tx) = &self.tx
            && tx.send(job).is_err()
        {
            warn!("the input thread is gone, this controller's input will be ignored");
            self.tx = None;
        }
    }
}

impl Drop for InjectorThread {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Release);
    }
}

fn cost(events: &[InputEvent]) -> usize {
    events
        .iter()
        .map(|e| {
            size_of::<InputEvent>()
                + match e {
                    InputEvent::Text { text } => text.len(),
                    InputEvent::Key { code, .. } => code.len(),
                    _ => 0,
                }
        })
        .sum()
}

fn run<I: Inject>(mut injector: I, jobs: mpsc::Receiver<Job>, shared: &Shared) {
    while let Ok(job) = jobs.recv() {
        if shared.closed.load(Ordering::Acquire) {
            break;
        }
        match job {
            #[cfg(windows)]
            Job::Prepare => injector.prepare(),
            Job::Input {
                events,
                displays,
                cost,
            } => {
                inject(&mut injector, &events, &displays, shared);
                shared.queued.fetch_sub(cost, Ordering::AcqRel);
            }
            Job::ReleaseAll => injector.release_all(),
        }
    }
    injector.release_all();
}

fn display_for<'a>(event: &InputEvent, displays: &'a [DisplayInfo]) -> &'a DisplayInfo {
    let stream = match event {
        InputEvent::MouseMove { stream, .. } => *stream as usize,
        _ => 0,
    };
    displays.get(stream).unwrap_or(&displays[0])
}

fn inject<I: Inject>(
    injector: &mut I,
    events: &[InputEvent],
    displays: &[DisplayInfo],
    shared: &Shared,
) {
    for event in events {
        if shared.closed.load(Ordering::Acquire) {
            return;
        }
        let display = display_for(event, displays);
        let InputEvent::Text { text } = event else {
            injector.handle(std::slice::from_ref(event), display);
            continue;
        };
        let mut rest = text.as_str();
        while !rest.is_empty() {
            if shared.closed.load(Ordering::Acquire) {
                return;
            }
            let end = rest
                .char_indices()
                .nth(TEXT_PIECE)
                .map_or(rest.len(), |(at, _)| at);
            let (piece, tail) = rest.split_at(end);
            if piece.len() == text.len() {
                injector.handle(std::slice::from_ref(event), display);
            } else {
                injector.handle(&[InputEvent::Text { text: piece.into() }], display);
            }
            rest = tail;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[derive(Debug, PartialEq)]
    enum Call {
        Input(Vec<InputEvent>),
        ReleaseAll,
    }

    struct Slow {
        calls: mpsc::Sender<Call>,
        permits: mpsc::Receiver<()>,
    }

    impl Inject for Slow {
        fn handle(&mut self, events: &[InputEvent], _: &DisplayInfo) {
            let _ = self.calls.send(Call::Input(events.to_vec()));
            let _ = self.permits.recv();
        }

        fn release_all(&mut self) {
            let _ = self.calls.send(Call::ReleaseAll);
        }
    }

    struct Probe {
        calls: mpsc::Receiver<Call>,
        permits: mpsc::Sender<()>,
    }

    impl Probe {
        fn next(&self) -> Call {
            self.calls
                .recv_timeout(Duration::from_secs(5))
                .expect("the injector wasn't called")
        }

        fn idle(&self) -> bool {
            matches!(self.calls.try_recv(), Err(mpsc::TryRecvError::Empty))
        }

        fn permit(&self, n: usize) {
            for _ in 0..n {
                self.permits.send(()).unwrap();
            }
        }

        fn ended(&self) -> bool {
            matches!(
                self.calls.recv_timeout(Duration::from_secs(5)),
                Err(mpsc::RecvTimeoutError::Disconnected)
            )
        }
    }

    fn start() -> (InjectorThread, Probe) {
        let (calls_tx, calls) = mpsc::channel();
        let (permits, permits_rx) = mpsc::channel();
        let thread = InjectorThread::spawn(move || Slow {
            calls: calls_tx,
            permits: permits_rx,
        });
        (thread, Probe { calls, permits })
    }

    fn display() -> DisplayInfo {
        DisplayInfo {
            index: 0,
            name: "test".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            primary: true,
        }
    }

    fn text(s: &str) -> InputEvent {
        InputEvent::Text { text: s.into() }
    }

    fn key(code: &str, down: bool) -> InputEvent {
        InputEvent::Key {
            code: code.into(),
            down,
            caps_lock: None,
        }
    }

    #[test]
    fn moves_use_the_display_of_their_stream() {
        let second = DisplayInfo {
            index: 1,
            name: "second".into(),
            x: 1920,
            ..display()
        };
        let displays = [display(), second];
        let mv = |stream| InputEvent::MouseMove {
            x: 0.5,
            y: 0.5,
            stream,
        };
        assert_eq!(display_for(&mv(1), &displays).name, "second");
        assert_eq!(display_for(&mv(0), &displays).name, "test");
        assert_eq!(display_for(&mv(3), &displays).name, "test");
        assert_eq!(display_for(&key("KeyA", true), &displays).name, "test");
    }

    #[test]
    fn handing_input_over_does_not_wait_for_the_injector() {
        let (mut thread, probe) = start();
        let d = display();
        thread.handle(vec![text("slow")], std::slice::from_ref(&d));
        assert_eq!(probe.next(), Call::Input(vec![text("slow")]));
        thread.handle(vec![key("KeyA", true)], std::slice::from_ref(&d));
        thread.release_all();
        thread.handle(vec![key("KeyA", false)], std::slice::from_ref(&d));
        assert!(probe.idle());
        probe.permit(3);
        assert_eq!(probe.next(), Call::Input(vec![key("KeyA", true)]));
        assert_eq!(probe.next(), Call::ReleaseAll);
        assert_eq!(probe.next(), Call::Input(vec![key("KeyA", false)]));
    }

    #[test]
    fn ending_the_session_drops_queued_input_and_releases_the_keys() {
        let (mut thread, probe) = start();
        let d = display();
        thread.handle(vec![key("KeyA", true)], std::slice::from_ref(&d));
        assert_eq!(probe.next(), Call::Input(vec![key("KeyA", true)]));
        thread.handle(vec![text("never typed")], std::slice::from_ref(&d));
        thread.handle(vec![text("neither is this")], std::slice::from_ref(&d));
        drop(thread);
        probe.permit(1);
        assert_eq!(probe.next(), Call::ReleaseAll);
        assert!(probe.ended());
    }

    #[test]
    fn a_backlog_that_is_too_long_is_cut_off_and_the_keys_are_released() {
        let (mut thread, probe) = start();
        let d = display();
        thread.handle(vec![key("ShiftLeft", true)], std::slice::from_ref(&d));
        assert_eq!(probe.next(), Call::Input(vec![key("ShiftLeft", true)]));
        thread.handle(
            vec![text(&"x".repeat(MAX_QUEUED))],
            std::slice::from_ref(&d),
        );
        thread.handle(vec![key("KeyB", true)], std::slice::from_ref(&d));
        probe.permit(1);
        assert_eq!(probe.next(), Call::ReleaseAll);
        assert!(probe.idle());
        thread.handle(vec![key("KeyC", true)], std::slice::from_ref(&d));
        assert_eq!(probe.next(), Call::Input(vec![key("KeyC", true)]));
    }

    #[test]
    fn frontend_text_chunks_remain_cancellable_inside_a_batch() {
        let (mut thread, probe) = start();
        let piece = text(&"界".repeat(TEXT_PIECE));
        thread.handle(vec![piece.clone(); 64], &[display()]);
        assert_eq!(probe.next(), Call::Input(vec![piece]));
        drop(thread);
        probe.permit(1);
        assert_eq!(probe.next(), Call::ReleaseAll);
        assert!(probe.ended());
    }

    #[test]
    fn long_text_is_typed_in_pieces_and_stops_when_the_session_ends() {
        let long = "界".repeat(TEXT_PIECE * 2 + 7);
        let batch = vec![
            key("ShiftLeft", true),
            text(&long),
            text("short"),
            key("ShiftLeft", false),
        ];
        let (mut thread, probe) = start();
        probe.permit(6);
        thread.handle(batch.clone(), &[display()]);
        assert_eq!(probe.next(), Call::Input(vec![key("ShiftLeft", true)]));
        let mut typed = String::new();
        for chars in [TEXT_PIECE, TEXT_PIECE, 7] {
            let Call::Input(events) = probe.next() else {
                panic!("expected a piece of the text");
            };
            let [InputEvent::Text { text }] = &events[..] else {
                panic!("expected a piece of the text, got {events:?}");
            };
            assert_eq!(text.chars().count(), chars);
            typed += text;
        }
        assert_eq!(typed, long);
        assert_eq!(probe.next(), Call::Input(vec![text("short")]));
        assert_eq!(probe.next(), Call::Input(vec![key("ShiftLeft", false)]));
        drop(thread);
        assert_eq!(probe.next(), Call::ReleaseAll);
        assert!(probe.ended());

        let (mut thread, probe) = start();
        thread.handle(batch, &[display()]);
        probe.permit(1);
        assert_eq!(probe.next(), Call::Input(vec![key("ShiftLeft", true)]));
        assert!(matches!(probe.next(), Call::Input(_)));
        drop(thread);
        probe.permit(1);
        assert_eq!(probe.next(), Call::ReleaseAll);
        assert!(probe.ended());
    }
}
