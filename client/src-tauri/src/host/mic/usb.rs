use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use airhand_dock::{BackendKind, Dock, ErrorKind, Microphone, MicrophoneConfig, Plugged};
use airhand_proto::media::AUDIO_SAMPLE_RATE;
use airhand_proto::session::MicState;
use anyhow::{Result, bail};
use tracing::{info, warn};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_LOCATE_DEVNODE_PHANTOM, CM_Locate_DevNodeW, CR_SUCCESS,
};
use windows::core::HSTRING;

use super::wasapi::{self, Endpoint};
use super::{Format, Output, Sample, Status};

pub(super) const NAME: &str = if cfg!(test) {
    "Airhand Plus Test Microphone"
} else {
    "Airhand Plus Microphone"
};
const VENDOR_ID: u16 = 0x1D6B;
const PRODUCT_ID: u16 = 0x0101;

fn serial() -> String {
    #[cfg(test)]
    if let Ok(s) = std::env::var("AIRHAND_TEST_MIC_SERIAL") {
        return s;
    }
    if cfg!(test) {
        "AIRHANDPLUSTEST1"
    } else {
        "AIRHANDPLUSMIC1"
    }
    .into()
}

const FIRST_SETTLE: Duration = Duration::from_secs(4);
const SETTLED: Duration = Duration::from_millis(500);
const RETRY: Duration = Duration::from_secs(5);
const ENDPOINT_WAIT: Duration = Duration::from_secs(20);
const KEEP: Duration = crate::host::gamepad::KEEP;

const FORMAT: Format = Format {
    sample: Sample::I16,
    channels: 1,
    rate: AUDIO_SAMPLE_RATE,
    block_align: 2,
};

struct Device {
    mic: Microphone,
    plugged: Plugged,
    at: Instant,
    settle: Duration,
    active_since: Option<Instant>,
}

struct Slot {
    device: Option<Device>,
    failed: Option<(Status, Instant)>,
}

static DEVICE: Mutex<Slot> = Mutex::new(Slot {
    device: None,
    failed: None,
});

fn slot() -> MutexGuard<'static, Slot> {
    DEVICE.lock().unwrap_or_else(|e| e.into_inner())
}

struct Holders {
    sessions: BTreeSet<u64>,
    epoch: u64,
    last: Option<(u64, u64)>,
}

impl Holders {
    const fn new() -> Self {
        Self {
            sessions: BTreeSet::new(),
            epoch: 0,
            last: None,
        }
    }

    fn hold(&mut self, session_id: u64) {
        self.epoch += 1;
        self.sessions.insert(session_id);
    }

    fn release(&mut self, session_id: u64) -> Option<u64> {
        if !(self.sessions.remove(&session_id) && self.sessions.is_empty()) {
            return None;
        }
        self.last = Some((session_id, self.epoch));
        Some(self.epoch)
    }

    fn ended(&self, session_id: u64) -> Option<u64> {
        self.last
            .filter(|&(s, epoch)| s == session_id && self.unused_since(epoch))
            .map(|(_, epoch)| epoch)
    }

    fn unused_since(&self, epoch: u64) -> bool {
        self.sessions.is_empty() && self.epoch == epoch
    }
}

static HOLDERS: Mutex<Holders> = Mutex::new(Holders::new());

fn holders() -> MutexGuard<'static, Holders> {
    HOLDERS.lock().unwrap_or_else(|e| e.into_inner())
}

fn state(reason: Option<ErrorKind>) -> MicState {
    match reason {
        Some(ErrorKind::BackendUnavailable) => MicState::NoDriver,
        _ => MicState::Failed,
    }
}

pub(super) fn probe() -> Status {
    let s = Dock::status(BackendKind::Auto);
    if s.available {
        (MicState::Ready, None)
    } else {
        (state(s.reason), s.problem)
    }
}

pub(super) fn hold(session_id: u64) {
    holders().hold(session_id);
}

pub(super) fn release(session_id: u64) {
    if let Some(epoch) = holders().release(session_id) {
        unplug_later(epoch, KEEP);
    }
}

pub(super) fn ended(session_id: u64) {
    if let Some(epoch) = holders().ended(session_id) {
        unplug_later(epoch, Duration::ZERO);
    }
}

fn unplug_later(epoch: u64, wait: Duration) {
    let spawned = std::thread::Builder::new()
        .name("airhand-mic-unplug".into())
        .spawn(move || {
            std::thread::sleep(wait);
            unplug_unused(epoch);
        });
    if let Err(e) = spawned {
        warn!("can't start the thread that unplugs the virtual microphone: {e}");
    }
}

fn unplug_unused(epoch: u64) {
    let taken = {
        let mut slot = slot();
        if !holders().unused_since(epoch) {
            return;
        }
        slot.failed = None;
        slot.device.take()
    };
    if let Some(d) = taken {
        info!("no session uses the virtual microphone any more, unplugging it");
        drop(d.plugged);
        crate::host::drivers::schedule_refresh();
    }
}

pub(super) fn open() -> Result<Result<Box<dyn Output>, Status>> {
    let mut slot = slot();
    if slot
        .device
        .as_ref()
        .is_some_and(|d| !d.plugged.is_connected())
    {
        warn!("the virtual microphone was unplugged, plugging it in again");
        slot.device = None;
    }
    if slot.device.is_none() {
        if let Some((status, until)) = &slot.failed
            && Instant::now() < *until
        {
            return Ok(Err(status.clone()));
        }
        if holders().sessions.is_empty() {
            return Ok(Err((MicState::Preparing, None)));
        }
        match plug() {
            Ok(d) => {
                info!(plugged = ?d.plugged, "plugged the virtual microphone");
                slot.failed = None;
                slot.device = Some(d);
                crate::host::dock::clear_error();
            }
            Err(e) => {
                warn!("can't plug the virtual microphone: {e}");
                let msg = e.to_string();
                let status = (state(Some(e.kind())), Some(msg.clone()));
                slot.failed = Some((status.clone(), Instant::now() + RETRY));
                drop(slot);
                crate::host::dock::record_error(msg);
                return Ok(Err(status));
            }
        }
    }
    let Some(d) = &mut slot.device else {
        unreachable!("plugged above")
    };
    let endpoint = wasapi::capture_endpoint(NAME)?;
    if endpoint != Endpoint::Active {
        d.active_since = None;
    }
    let waiting = d.at.elapsed() < ENDPOINT_WAIT;
    match endpoint {
        Endpoint::Active => {
            let since = *d.active_since.get_or_insert_with(Instant::now);
            if since.elapsed() < d.settle {
                return Ok(Err((MicState::Preparing, None)));
            }
            Ok(Ok(Box::new(UsbOutput {
                mic: d.mic.clone(),
                bytes: Vec::new(),
                samples: Vec::new(),
            })))
        }
        Endpoint::Disabled if !d.settle.is_zero() && waiting => {
            d.settle = SETTLED;
            Ok(Err((MicState::Preparing, None)))
        }
        Endpoint::Disabled => bail!("{NAME} is disabled in the Windows sound settings"),
        Endpoint::Missing if waiting => Ok(Err((MicState::Preparing, None))),
        Endpoint::Missing => Ok(Err((
            MicState::Failed,
            Some(format!("Windows hasn't set up {NAME} yet")),
        ))),
    }
}

fn plug() -> airhand_dock::Result<Device> {
    let serial = serial();
    let known = known(&serial);
    let mic = Microphone::with_config(
        MicrophoneConfig::default()
            .ids(VENDOR_ID, PRODUCT_ID)
            .manufacturer("Airhand")
            .product(NAME)
            .serial(serial),
    )?;
    let plugged = crate::host::dock::get()?.plug(&mic)?;
    if !known {
        info!("this computer hasn't seen the virtual microphone before, Windows is setting it up");
    }
    Ok(Device {
        mic,
        plugged,
        at: Instant::now(),
        settle: if known { Duration::ZERO } else { FIRST_SETTLE },
        active_since: None,
    })
}

fn known(serial: &str) -> bool {
    let id = HSTRING::from(format!(
        r"USB\VID_{VENDOR_ID:04X}&PID_{PRODUCT_ID:04X}\{serial}"
    ));
    let mut node = 0u32;
    unsafe { CM_Locate_DevNodeW(&mut node, &id, CM_LOCATE_DEVNODE_PHANTOM) == CR_SUCCESS }
}

struct UsbOutput {
    mic: Microphone,
    bytes: Vec<u8>,
    samples: Vec<i16>,
}

impl Output for UsbOutput {
    fn format(&self) -> Format {
        FORMAT
    }

    fn buffered(&mut self) -> Result<(usize, usize)> {
        if !self.mic.is_connected() {
            bail!("{NAME} was unplugged");
        }
        Ok((self.mic.queued(), self.mic.capacity()))
    }

    fn write(&mut self, frames: usize, fill: &mut dyn FnMut(&mut [u8])) -> Result<()> {
        self.bytes.resize(frames * FORMAT.block_align, 0);
        fill(&mut self.bytes);
        self.samples.clear();
        self.samples.extend(
            self.bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| i16::from_le_bytes(*b)),
        );
        self.mic.write(&self.samples);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unplugged_when_the_last_holder_ends() {
        let mut h = Holders::new();
        h.hold(1);
        h.hold(2);
        h.hold(1);
        assert_eq!(h.release(1), None, "session 2 still holds it");
        assert_eq!(h.ended(1), None, "not the last one");
        assert_eq!(h.release(3), None, "never held it");
        let epoch = h.release(2).unwrap();
        assert!(h.unused_since(epoch));
        assert_eq!(h.ended(2), Some(epoch));
        assert_eq!(h.release(2), None, "already released");
        h.hold(4);
        assert!(!h.unused_since(epoch));
        assert_eq!(h.ended(2), None, "used again since");
        let later = h.release(4).unwrap();
        assert!(!h.unused_since(epoch), "a newer wait decides");
        assert!(h.unused_since(later));
        assert_eq!(h.ended(4), Some(later));
    }

    #[test]
    #[ignore = "plugs a USB microphone through usbip-win2"]
    fn mic_reaches_airhand_microphone() {
        use crate::host::mic::wasapi::tests::Recorder;
        use crate::host::mic::{MicInput, MicSession, open as open_mic, tests::goertzel};
        use airhand_link::host::MicSink;
        use airhand_proto::media::{self, AudioHeader};
        use std::sync::Arc;

        let _ = tracing_subscriber::fmt()
            .with_env_filter("debug")
            .try_init();
        assert_eq!(probe().0, MicState::Ready, "{:?}", probe());
        let session = 7;
        let held = MicSession::new(session);
        let input = Arc::new(MicInput::default());
        let lease = open_mic(session, &input).expect("the microphone is free");
        let deadline = Instant::now() + Duration::from_secs(60);
        while lease.status().0 != MicState::Ready {
            assert!(Instant::now() < deadline, "{:?}", lease.status());
            std::thread::sleep(Duration::from_millis(50));
        }
        let took = slot().device.as_ref().map(|d| d.at.elapsed());
        println!("ready {took:?} after plugging");
        assert!(known(&serial()), "Windows knows it from now on");
        let mut rec = Recorder::open().expect("record from the virtual microphone");
        let mut enc = opus::Encoder::new(
            AUDIO_SAMPLE_RATE,
            opus::Channels::Mono,
            opus::Application::Voip,
        )
        .unwrap();
        let mut phase = 0f64;
        let mut opus_buf = vec![0u8; 1000];
        let mut recorded = Vec::new();
        let start = Instant::now();
        for seq in 1..=100u32 {
            let at = start + Duration::from_millis(20 * (seq as u64 - 1));
            std::thread::sleep(at.saturating_duration_since(Instant::now()));
            let pcm: Vec<f32> = (0..960)
                .map(|_| {
                    let v = phase.sin() as f32 * 0.5;
                    phase += 2.0 * std::f64::consts::PI * 1000.0 / AUDIO_SAMPLE_RATE as f64;
                    v
                })
                .collect();
            let len = enc.encode_float(&pcm, &mut opus_buf).unwrap();
            let h = AudioHeader {
                seq,
                start: seq == 1,
                capture_us: seq as u64 * 20_000,
            };
            input.packet(media::frame(&h.encode(), &[&opus_buf[..len]])[4..].to_vec());
            rec.read(&mut recorded).unwrap();
        }
        std::thread::sleep(Duration::from_millis(200));
        rec.read(&mut recorded).unwrap();
        assert_eq!(lease.status().0, MicState::Ready, "{:?}", lease.status());
        let voice: Vec<f32> = recorded
            .iter()
            .copied()
            .skip_while(|v| v.abs() < 0.05)
            .collect();
        let secs = voice.len() as f64 / AUDIO_SAMPLE_RATE as f64;
        let windows: Vec<f32> = voice
            .chunks(480)
            .take(150)
            .map(|w| (w.iter().map(|v| v * v).sum::<f32>() / w.len() as f32).sqrt())
            .collect();
        let quiet = windows.iter().filter(|r| **r < 0.1).count();
        let at = |f| goertzel(&voice, AUDIO_SAMPLE_RATE as f64, f);
        let (tone, others) = (at(1000.0), [at(500.0), at(918.0), at(1088.0)]);
        println!(
            "recorded {secs:.2} s of voice, {quiet} quiet 10 ms windows: 1 kHz {tone:.3}, \
             500/918/1088 Hz {others:.4?}"
        );
        assert!(secs > 1.0, "too little voice came out of the microphone");
        assert!(quiet <= 3, "the voice broke up");
        assert!(tone > 0.15, "too quiet: {tone}");
        assert!(
            others.iter().all(|o| tone > o * 20.0),
            "the voice came out at the wrong pitch"
        );
        drop(rec);

        drop(lease);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(wasapi::capture_endpoint(NAME).unwrap(), Endpoint::Active);
        drop(held);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(wasapi::capture_endpoint(NAME).unwrap(), Endpoint::Active);
        super::super::ended(session, true);
        let deadline = Instant::now() + Duration::from_secs(10);
        while wasapi::capture_endpoint(NAME).unwrap() != Endpoint::Missing {
            assert!(Instant::now() < deadline, "still plugged");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(slot().device.is_none());
    }
}
