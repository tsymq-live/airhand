use airhand_proto::session::{GamepadSupport, InputEvent};
use tokio::sync::watch;

pub type Status = (GamepadSupport, Option<String>);

pub type Controller = [u8; 32];

pub const KEEP: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
const RETRY: std::time::Duration = std::time::Duration::from_secs(5);

static STATUS: std::sync::LazyLock<watch::Sender<Status>> =
    std::sync::LazyLock::new(|| watch::Sender::new((GamepadSupport::Unsupported, None)));

pub fn status_changes() -> watch::Receiver<Status> {
    STATUS.subscribe()
}

pub fn status() -> Status {
    STATUS.borrow().clone()
}

#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn set_status(s: Status) {
    STATUS.send_if_modified(|now| {
        let changed = *now != s;
        *now = s;
        changed
    });
}

pub fn probe() -> Status {
    let s = imp::probe();
    set_status(s.clone());
    s
}

pub fn missing(s: &Status) -> bool {
    matches!(s.0, GamepadSupport::NoDriver | GamepadSupport::NoPermission)
}

pub struct Gamepads {
    #[cfg(any(windows, target_os = "linux"))]
    inner: imp::Session,
}

impl Gamepads {
    #[allow(unused_variables)]
    pub fn new(controller: Controller, session_id: u64, out: airhand_link::host::Outbox) -> Self {
        Self {
            #[cfg(any(windows, target_os = "linux"))]
            inner: imp::Session::new(controller, session_id, out),
        }
    }

    pub fn confirmed(&mut self) {
        #[cfg(any(windows, target_os = "linux"))]
        self.inner.join();
    }

    #[allow(unused_variables)]
    pub fn handle(&mut self, events: &[InputEvent]) {
        #[cfg(any(windows, target_os = "linux"))]
        self.inner.handle(events);
    }
}

#[allow(unused_variables)]
pub fn ended(session_id: u64, normal: bool) {
    #[cfg(any(windows, target_os = "linux"))]
    if normal {
        imp::ended(session_id);
    }
}

pub fn involves_gamepads(events: &[InputEvent]) -> bool {
    events.iter().any(|e| {
        matches!(
            e,
            InputEvent::Gamepad { .. } | InputEvent::GamepadRemoved { .. } | InputEvent::ReleaseAll
        )
    })
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    use super::Status;
    use airhand_proto::session::GamepadSupport;

    pub fn probe() -> Status {
        (GamepadSupport::Unsupported, None)
    }
}

#[cfg(any(windows, target_os = "linux"))]
mod imp {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{LazyLock, Mutex, MutexGuard, mpsc};
    use std::time::Instant;

    use airhand_dock::{BackendKind, Buttons, Dock, ErrorKind, GamepadState, Plugged, Xbox360};
    use airhand_link::host::Outbox;
    use airhand_proto::session::{GamepadSupport, HostMsg, InputEvent, MAX_GAMEPADS};
    use tracing::{info, warn};

    use super::{Controller, KEEP, RETRY, Status, set_status};

    pub fn probe() -> Status {
        let s = Dock::status(BackendKind::Auto);
        if s.available {
            (GamepadSupport::Ready, None)
        } else {
            (support(s.reason), s.problem)
        }
    }

    fn support(reason: Option<ErrorKind>) -> GamepadSupport {
        match reason {
            Some(ErrorKind::BackendUnavailable) => GamepadSupport::NoDriver,
            Some(ErrorKind::PermissionDenied) => GamepadSupport::NoPermission,
            Some(ErrorKind::Unsupported) => GamepadSupport::Unsupported,
            _ => GamepadSupport::Failed,
        }
    }

    struct Pad {
        device: Xbox360,
        plugged: Option<Plugged>,
        plugging: bool,
        retry_at: Option<Instant>,
        generation: u64,
    }

    struct Owner {
        sessions: Vec<(u64, Outbox)>,
        pads: [Option<Pad>; MAX_GAMEPADS as usize],
        last_session: u64,
    }

    impl Owner {
        fn take_pads(&mut self) -> Vec<Pad> {
            self.pads.iter_mut().filter_map(Option::take).collect()
        }
    }

    static OWNERS: LazyLock<Mutex<HashMap<Controller, Owner>>> = LazyLock::new(Mutex::default);
    static GENERATION: AtomicU64 = AtomicU64::new(1);

    fn owners() -> MutexGuard<'static, HashMap<Controller, Owner>> {
        OWNERS.lock().unwrap_or_else(|e| e.into_inner())
    }

    enum Job {
        Plug {
            controller: Controller,
            index: u8,
            generation: u64,
            device: Xbox360,
        },
        Discard(Vec<Pad>),
    }

    static WORKER: Mutex<Option<mpsc::Sender<Job>>> = Mutex::new(None);

    fn submit(job: Job) {
        let mut w = WORKER.lock().unwrap_or_else(|e| e.into_inner());
        let job = match w.as_ref() {
            Some(tx) => match tx.send(job) {
                Ok(()) => return,
                Err(mpsc::SendError(job)) => job,
            },
            None => job,
        };
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new()
            .name("airhand-gamepads".into())
            .spawn(move || worker(rx))
        {
            Ok(_) => {
                let _ = tx.send(job);
                *w = Some(tx);
            }
            Err(e) => warn!("can't start the gamepad thread: {e}"),
        }
    }

    fn discard(pads: Vec<Pad>) {
        if pads.iter().any(|p| p.plugged.is_some()) {
            submit(Job::Discard(pads));
        }
    }

    fn worker(rx: mpsc::Receiver<Job>) {
        for job in rx {
            match job {
                Job::Plug {
                    controller,
                    index,
                    generation,
                    device,
                } => {
                    let result = crate::host::dock::get().and_then(|d| d.plug(&device));
                    let mut owners = owners();
                    let pad = owners
                        .get_mut(&controller)
                        .and_then(|o| o.pads[index as usize].as_mut())
                        .filter(|p| p.generation == generation);
                    match (result, pad) {
                        (Ok(plugged), Some(pad)) => {
                            info!(pad = index, ?plugged, "plugged a virtual gamepad");
                            pad.plugged = Some(plugged);
                            pad.plugging = false;
                            drop(owners);
                            set_status((GamepadSupport::Ready, None));
                            crate::host::dock::clear_error();
                        }
                        (Ok(plugged), None) => {
                            drop(owners);
                            drop(plugged);
                            crate::host::drivers::schedule_refresh();
                        }
                        (Err(e), pad) => {
                            if let Some(pad) = pad {
                                pad.plugging = false;
                                pad.retry_at = Some(Instant::now() + RETRY);
                            }
                            drop(owners);
                            warn!(pad = index, "can't plug a virtual gamepad: {e}");
                            let msg = e.to_string();
                            set_status((support(Some(e.kind())), Some(msg.clone())));
                            crate::host::dock::record_error(msg);
                        }
                    }
                }
                Job::Discard(pads) => {
                    drop(pads);
                    crate::host::drivers::schedule_refresh();
                }
            }
        }
    }

    fn rumble(controller: &Controller, index: u8, generation: u64, large: u8, small: u8) {
        let out = {
            let owners = owners();
            let Some(owner) = owners.get(controller) else {
                return;
            };
            if owner.pads[index as usize]
                .as_ref()
                .is_none_or(|p| p.generation != generation)
            {
                return;
            }
            owner.sessions.last().map(|(_, out)| out.clone())
        };
        if let Some(out) = out {
            let _ = out.send(&HostMsg::Rumble {
                pad: index,
                large,
                small,
            });
        }
    }

    pub struct Session {
        controller: Controller,
        session_id: u64,
        out: Option<Outbox>,
    }

    impl Session {
        pub fn new(controller: Controller, session_id: u64, out: Outbox) -> Self {
            Self {
                controller,
                session_id,
                out: Some(out),
            }
        }

        pub fn join(&mut self) {
            let Some(out) = self.out.take() else { return };
            let mut owners = owners();
            let owner = owners.entry(self.controller).or_insert_with(|| Owner {
                sessions: Vec::new(),
                pads: Default::default(),
                last_session: 0,
            });
            if owner.sessions.is_empty() && owner.pads.iter().any(Option::is_some) {
                info!(
                    session_id = self.session_id,
                    "the controller is back, it keeps its virtual gamepads"
                );
            }
            owner.sessions.push((self.session_id, out));
        }

        pub fn handle(&mut self, events: &[InputEvent]) {
            for e in events {
                match *e {
                    InputEvent::Gamepad {
                        pad,
                        buttons,
                        left_trigger,
                        right_trigger,
                        left_x,
                        left_y,
                        right_x,
                        right_y,
                    } => self.set(
                        pad,
                        GamepadState {
                            buttons: Buttons(buttons),
                            left_trigger,
                            right_trigger,
                            left_x,
                            left_y,
                            right_x,
                            right_y,
                        },
                    ),
                    InputEvent::GamepadRemoved { pad } => self.remove(pad),
                    InputEvent::ReleaseAll => self.neutral(),
                    _ => {}
                }
            }
        }

        fn set(&mut self, index: u8, state: GamepadState) {
            if index >= MAX_GAMEPADS {
                return;
            }
            self.join();
            let mut job = None;
            let device = {
                let mut owners = owners();
                let Some(owner) = owners.get_mut(&self.controller) else {
                    return;
                };
                let pad = owner.pads[index as usize].get_or_insert_with(|| {
                    let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
                    let device = Xbox360::new();
                    let controller = self.controller;
                    device.on_output(move |o| {
                        rumble(&controller, index, generation, o.large_motor, o.small_motor)
                    });
                    Pad {
                        device,
                        plugged: None,
                        plugging: false,
                        retry_at: None,
                        generation,
                    }
                });
                let now = Instant::now();
                if pad.plugged.is_none() && !pad.plugging && pad.retry_at.is_none_or(|t| now >= t) {
                    pad.plugging = true;
                    pad.retry_at = None;
                    job = Some(Job::Plug {
                        controller: self.controller,
                        index,
                        generation: pad.generation,
                        device: pad.device.clone(),
                    });
                }
                pad.device.clone()
            };
            device.set_state(&state);
            if let Some(job) = job {
                submit(job);
            }
        }

        fn remove(&mut self, index: u8) {
            if index >= MAX_GAMEPADS {
                return;
            }
            let pad = owners()
                .get_mut(&self.controller)
                .and_then(|o| o.pads[index as usize].take());
            if let Some(pad) = pad {
                info!(pad = index, "the controller unplugged a gamepad");
                discard(vec![pad]);
            }
        }

        fn neutral(&mut self) {
            let devices: Vec<Xbox360> = owners()
                .get(&self.controller)
                .map(|o| o.pads.iter().flatten().map(|p| p.device.clone()).collect())
                .unwrap_or_default();
            for d in devices {
                d.set_state(&GamepadState::default());
            }
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            if self.out.is_some() {
                return;
            }
            let mut owners = owners();
            let Some(owner) = owners.get_mut(&self.controller) else {
                return;
            };
            owner.sessions.retain(|(id, _)| *id != self.session_id);
            if !owner.sessions.is_empty() {
                return;
            }
            owner.last_session = self.session_id;
            if owner.pads.iter().all(Option::is_none) {
                owners.remove(&self.controller);
                return;
            }
            let devices: Vec<Xbox360> = owner
                .pads
                .iter()
                .flatten()
                .map(|p| p.device.clone())
                .collect();
            drop(owners);
            for d in devices {
                d.set_state(&GamepadState::default());
            }
            let (controller, session_id) = (self.controller, self.session_id);
            let spawned = std::thread::Builder::new()
                .name("airhand-gamepads-keep".into())
                .spawn(move || {
                    std::thread::sleep(KEEP);
                    expire(&controller, session_id);
                });
            if spawned.is_err() {
                expire(&controller, self.session_id);
            }
        }
    }

    fn expire(controller: &Controller, session_id: u64) {
        let pads = {
            let mut owners = owners();
            match owners.get(controller) {
                Some(o) if o.sessions.is_empty() && o.last_session == session_id => {
                    owners.remove(controller).map(|mut o| o.take_pads())
                }
                _ => None,
            }
        };
        if let Some(pads) = pads {
            info!(
                count = pads.len(),
                "the controller didn't come back, unplugging its virtual gamepads"
            );
            discard(pads);
        }
    }

    pub fn ended(session_id: u64) {
        let pads: Vec<Pad> = {
            let mut owners = owners();
            let gone: Vec<Controller> = owners
                .iter()
                .filter(|(_, o)| o.sessions.is_empty() && o.last_session == session_id)
                .map(|(k, _)| *k)
                .collect();
            gone.iter()
                .filter_map(|k| owners.remove(k))
                .flat_map(|mut o| o.take_pads())
                .collect()
        };
        if !pads.is_empty() {
            info!(
                count = pads.len(),
                "the controller disconnected, unplugging its virtual gamepads"
            );
            discard(pads);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn reasons_become_what_the_controller_is_told() {
            assert_eq!(
                support(Some(ErrorKind::BackendUnavailable)),
                GamepadSupport::NoDriver
            );
            assert_eq!(
                support(Some(ErrorKind::PermissionDenied)),
                GamepadSupport::NoPermission
            );
            assert_eq!(
                support(Some(ErrorKind::Unsupported)),
                GamepadSupport::Unsupported
            );
            assert_eq!(support(Some(ErrorKind::Timeout)), GamepadSupport::Failed);
            assert_eq!(support(None), GamepadSupport::Failed);
        }

        #[test]
        fn pads_belong_to_the_controller() {
            let controller = [7u8; 32];
            let (out, _control, _bulk) = airhand_link::host::queue::channel();
            let mut first = Session::new(controller, 101, out.clone());
            first.join();
            {
                let mut owners = owners();
                let owner = owners.get_mut(&controller).unwrap();
                owner.pads[0] = Some(Pad {
                    device: Xbox360::new(),
                    plugged: None,
                    plugging: false,
                    retry_at: None,
                    generation: 1,
                });
            }
            drop(first);
            assert!(owners().get(&controller).is_some(), "kept for a reconnect");
            let mut second = Session::new(controller, 102, out.clone());
            second.join();
            assert!(owners()[&controller].pads[0].is_some(), "the same pad");
            drop(second);
            ended(102);
            assert!(
                owners().get(&controller).is_none(),
                "gone after a normal end"
            );
        }

        #[test]
        fn rumble_goes_to_the_latest_session() {
            let controller = [8u8; 32];
            let (old, mut old_rx, _b1) = airhand_link::host::queue::channel();
            let (new, mut new_rx, _b2) = airhand_link::host::queue::channel();
            let mut a = Session::new(controller, 301, old);
            a.join();
            let mut b = Session::new(controller, 302, new);
            b.join();
            owners().get_mut(&controller).unwrap().pads[1] = Some(Pad {
                device: Xbox360::new(),
                plugged: None,
                plugging: false,
                retry_at: None,
                generation: 77,
            });
            rumble(&controller, 1, 77, 200, 10);
            rumble(&controller, 1, 76, 1, 1);
            let got: Vec<HostMsg> = std::iter::from_fn(|| new_rx.try_recv())
                .map(|f| {
                    airhand_proto::framing::decode_known(&f[airhand_proto::framing::PREFIX..])
                        .unwrap()
                })
                .collect();
            assert!(
                matches!(
                    got[..],
                    [HostMsg::Rumble {
                        pad: 1,
                        large: 200,
                        small: 10
                    }]
                ),
                "{got:?}"
            );
            assert!(old_rx.try_recv().is_none());
            drop(b);
            drop(a);
            ended(301);
            assert!(owners().get(&controller).is_none());
        }

        #[test]
        #[ignore = "needs usbip-win2 (Windows) or vhci-hcd / uinput access (Linux)"]
        fn plugs_a_virtual_gamepad() {
            use std::time::Duration;
            let status = super::super::probe();
            assert_eq!(status.0, GamepadSupport::Ready, "{status:?}");
            let controller = [9u8; 32];
            let (out, _control, _bulk) = airhand_link::host::queue::channel();
            let mut s = Session::new(controller, 201, out);
            s.join();
            let pad = |buttons, left_x| InputEvent::Gamepad {
                pad: 0,
                buttons,
                left_trigger: 0,
                right_trigger: 0,
                left_x,
                left_y: 0,
                right_x: 0,
                right_y: 0,
            };
            s.handle(&[pad(0x1000, 1000)]);
            let wait = |what: &str, done: &dyn Fn() -> bool| {
                let deadline = Instant::now() + Duration::from_secs(15);
                while !done() {
                    assert!(
                        Instant::now() < deadline,
                        "{what}: {:?}",
                        super::super::status()
                    );
                    std::thread::sleep(Duration::from_millis(20));
                }
            };
            let device = || {
                owners()
                    .get(&controller)
                    .and_then(|o| o.pads[0].as_ref())
                    .filter(|p| p.plugged.is_some())
                    .map(|p| p.device.clone())
            };
            wait("plugged", &|| device().is_some());
            let d = device().unwrap();
            wait("connected", &|| d.is_connected());
            println!("plugged: {d:?}");
            assert_eq!(d.state().left_x, 1000);
            s.handle(&[pad(0, -2000)]);
            assert_eq!(d.state().left_x, -2000);
            s.handle(&[InputEvent::ReleaseAll]);
            assert_eq!(d.state(), GamepadState::default());
            std::thread::sleep(Duration::from_secs(2));
            s.handle(&[InputEvent::GamepadRemoved { pad: 0 }]);
            wait("unplugged", &|| !d.is_connected());
            drop(s);
            ended(201);
        }
    }
}
