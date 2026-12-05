use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::usb::AnyDevice;
use crate::usbip::DeviceId;
use crate::usbip::link::{self, StartFrame, StartFrameSource};
use crate::usbip::proto::{self, BUSID_LEN, DEVICE_RECORD_LEN, INTERFACE_RECORD_LEN, OP_COMMON_LEN};
use crate::usbip::stream::Stream;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_HANDSHAKES: usize = 16;
const THREAD_STACK: usize = 256 * 1024;

pub(crate) enum Admission {
    Any,
    #[cfg_attr(not(windows), allow(dead_code))]
    Only(Box<dyn Fn(&TcpStream) -> bool + Send + Sync>),
}

impl Admission {
    fn admits(&self, stream: &TcpStream) -> bool {
        match self {
            Self::Any => true,
            Self::Only(check) => check(stream),
        }
    }
}

pub(crate) type UnknownImport = Box<dyn Fn(&str, SocketAddr) + Send + Sync>;

struct Shared {
    exports: Mutex<HashMap<DeviceId, AnyDevice>>,
    admission: Admission,
    on_unknown: Option<UnknownImport>,
    handshakes: AtomicUsize,
    stopping: AtomicBool,
    start_frames: StartFrameSource,
}

pub(crate) struct Server {
    shared: Arc<Shared>,
    addr: SocketAddr,
    accept: Option<JoinHandle<()>>,
}

impl Server {
    pub(crate) fn bind(
        addrs: &[SocketAddr],
        admission: Admission,
        on_unknown: Option<UnknownImport>,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind(addrs)?;
        let addr = listener.local_addr()?;
        let shared = Arc::new(Shared {
            exports: Mutex::new(HashMap::new()),
            admission,
            on_unknown,
            handshakes: AtomicUsize::new(0),
            stopping: AtomicBool::new(false),
            start_frames: StartFrameSource::default(),
        });
        let accept = {
            let shared = shared.clone();
            thread::Builder::new()
                .name("ahd-usbip-accept".into())
                .stack_size(THREAD_STACK)
                .spawn(move || accept_loop(&shared, &listener))?
        };
        log::debug!("USB/IP server listening on {addr}");
        Ok(Self { shared, addr, accept: Some(accept) })
    }

    pub(crate) fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn set_start_frame(&self, start_frame: StartFrame) {
        self.shared.start_frames.set(start_frame);
    }

    pub(crate) fn export(&self, id: DeviceId, device: AnyDevice) {
        lock(&self.shared.exports).insert(id, device);
    }

    pub(crate) fn unexport(&self, id: DeviceId, device: &AnyDevice) {
        let mut exports = lock(&self.shared.exports);
        if exports.get(&id).is_some_and(|d| Arc::ptr_eq(&d.0, &device.0)) {
            exports.remove(&id);
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect_timeout(&wake_addr(self.addr), Duration::from_millis(500));
        if let Some(t) = self.accept.take() {
            let _ = t.join();
        }
        for (_, device) in lock(&self.shared.exports).drain() {
            device.0.link.kick();
        }
    }
}

fn wake_addr(addr: SocketAddr) -> SocketAddr {
    let mut a = addr;
    if a.ip().is_unspecified() {
        a.set_ip(match a {
            SocketAddr::V4(_) => [127, 0, 0, 1].into(),
            SocketAddr::V6(_) => std::net::Ipv6Addr::LOCALHOST.into(),
        });
    }
    a
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn accept_loop(shared: &Arc<Shared>, listener: &TcpListener) {
    loop {
        let stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) => {
                if shared.stopping.load(Ordering::SeqCst) {
                    return;
                }
                log::warn!("USB/IP accept failed: {e}");
                thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        if shared.stopping.load(Ordering::SeqCst) {
            return;
        }
        if shared.handshakes.fetch_add(1, Ordering::SeqCst) >= MAX_HANDSHAKES && !shared.admission.admits(&stream) {
            shared.handshakes.fetch_sub(1, Ordering::SeqCst);
            continue;
        }
        let worker = shared.clone();
        let spawned = thread::Builder::new().name("ahd-usbip-conn".into()).stack_size(THREAD_STACK).spawn(move || {
            if let Err(e) = connection(&worker, stream) {
                log::debug!("USB/IP connection ended: {e}");
            }
        });
        if let Err(e) = spawned {
            shared.handshakes.fetch_sub(1, Ordering::SeqCst);
            log::warn!("cannot start a USB/IP connection thread: {e}");
        }
    }
}

struct Handshake<'a>(&'a Shared, bool);

impl Handshake<'_> {
    fn done(&mut self) {
        if std::mem::take(&mut self.1) {
            self.0.handshakes.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl Drop for Handshake<'_> {
    fn drop(&mut self) {
        self.done();
    }
}

fn connection(shared: &Shared, mut stream: TcpStream) -> io::Result<()> {
    let mut handshake = Handshake(shared, true);
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;

    let mut op = [0u8; OP_COMMON_LEN];
    stream.read_exact(&mut op)?;
    let (version, code, _) = proto::parse_op_common(&op);
    if version != proto::VERSION {
        log::debug!("USB/IP client speaks version {version:#06x}, closing");
        return Ok(());
    }
    let admitted = shared.admission.admits(&stream);
    match code {
        proto::OP_REQ_DEVLIST => {
            let exports: Vec<(DeviceId, AnyDevice)> = if admitted {
                lock(&shared.exports).iter().map(|(id, d)| (*id, d.clone())).collect()
            } else {
                Vec::new()
            };
            stream.write_all(&devlist_reply(&exports))
        }
        proto::OP_REQ_IMPORT => {
            let mut busid = [0u8; BUSID_LEN];
            stream.read_exact(&mut busid)?;
            let busid = proto::read_cstr(&busid);
            let mut reply = [0u8; OP_COMMON_LEN + DEVICE_RECORD_LEN];
            if !admitted {
                log::warn!("refused a USB/IP import from {:?}", stream.peer_addr().ok());
                proto::write_op_common(&mut reply, proto::OP_REP_IMPORT, proto::ST_NA);
                return stream.write_all(&reply[..OP_COMMON_LEN]);
            }
            let found = DeviceId::parse(busid).and_then(|id| Some((id, lock(&shared.exports).get(&id)?.clone())));
            let Some((id, device)) = found else {
                proto::write_op_common(&mut reply, proto::OP_REP_IMPORT, proto::ST_NODEV);
                stream.write_all(&reply[..OP_COMMON_LEN])?;
                handshake.done();
                forget_unknown(shared, &mut stream, busid);
                return Ok(());
            };
            let wrapped = Stream::Tcp(stream);
            let Some(generation) = device.0.link.claim(&wrapped)? else {
                proto::write_op_common(&mut reply, proto::OP_REP_IMPORT, proto::ST_DEV_BUSY);
                return (&wrapped).write_all(&reply[..OP_COMMON_LEN]);
            };
            proto::write_op_common(&mut reply, proto::OP_REP_IMPORT, proto::ST_OK);
            write_record(&mut reply[OP_COMMON_LEN..], id, &device);
            if let Err(e) = (&wrapped).write_all(&reply) {
                device.0.link.release(generation);
                return Err(e);
            }
            handshake.done();
            log::debug!(
                "{id} imported by {:?}",
                match &wrapped {
                    Stream::Tcp(s) => s.peer_addr().ok(),
                    #[cfg(unix)]
                    Stream::Unix(_) => None,
                }
            );
            link::serve(&*device.0, wrapped, generation, Some(&shared.start_frames))
        }
        _ => {
            log::debug!("unexpected USB/IP request {code:#06x}, closing");
            Ok(())
        }
    }
}

fn forget_unknown(shared: &Shared, stream: &mut TcpStream, busid: &[u8]) {
    let Some(on_unknown) = &shared.on_unknown else { return };
    let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
    let _ = stream.read(&mut [0u8; 1]);
    if let (Ok(busid), Ok(local)) = (std::str::from_utf8(busid), stream.local_addr()) {
        on_unknown(busid, local);
    }
}

fn write_record(b: &mut [u8], id: DeviceId, device: &AnyDevice) {
    let info = device.info();
    let busid = id.to_string();
    let path = format!("/sys/devices/platform/airhand-dock/{busid}");
    proto::write_device_record(
        b,
        &proto::DeviceRecord {
            path: &path,
            busid: &busid,
            busnum: u32::from(id.bus),
            devnum: u32::from(id.dev),
            speed: info.speed() as u32,
            vendor: info.vendor_id(),
            product: info.product_id(),
            bcd_device: info.bcd_device(),
            class: info.class(),
            config_value: info.config_value(),
            num_configurations: 1,
            num_interfaces: info.num_interfaces(),
        },
    );
}

fn devlist_reply(exports: &[(DeviceId, AnyDevice)]) -> Vec<u8> {
    let mut out = vec![0u8; OP_COMMON_LEN + 4];
    proto::write_op_common(&mut out, proto::OP_REP_DEVLIST, proto::ST_OK);
    out[OP_COMMON_LEN..].copy_from_slice(&(exports.len() as u32).to_be_bytes());
    for (id, device) in exports {
        let at = out.len();
        out.resize(at + DEVICE_RECORD_LEN, 0);
        write_record(&mut out[at..], *id, device);
        for (class, subclass, protocol) in device.info().interface_classes() {
            out.extend_from_slice(&[class, subclass, protocol, 0][..INTERFACE_RECORD_LEN]);
        }
    }
    out
}
