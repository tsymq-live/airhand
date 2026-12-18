use std::fmt;
use std::sync::Arc;

use crate::usb::{DeviceInfo, SetupPacket};
use crate::usbip::link::Core;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlOutcome {
    NotHandled,
    Ack,
    Data(usize),
    Stall,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LinkEvent {
    Connected,
    Configured(u8),
    AlternateSetting { interface: u8, alternate: u8 },
    Reset,
    Disconnected,
}

pub trait UsbDevice: Send + Sync + 'static {
    fn info(&self) -> &DeviceInfo;

    fn control(&self, setup: &SetupPacket, data: &[u8], reply: &mut [u8]) -> ControlOutcome {
        let _ = (setup, data, reply);
        ControlOutcome::NotHandled
    }

    fn poll_in(&self, endpoint: u8, buf: &mut [u8]) -> Option<usize> {
        let _ = (endpoint, buf);
        None
    }

    fn on_out(&self, endpoint: u8, data: &[u8]) -> bool {
        let _ = (endpoint, data);
        true
    }

    fn iso_in(&self, endpoint: u8, frame: u64, buf: &mut [u8]) -> usize {
        let _ = (endpoint, frame, buf);
        0
    }

    fn iso_out(&self, endpoint: u8, frame: u64, data: &[u8]) {
        let _ = (endpoint, frame, data);
    }

    fn on_link(&self, event: LinkEvent) {
        let _ = event;
    }
}

pub struct VirtualDevice<D: UsbDevice> {
    core: Arc<Core<D>>,
}

impl<D: UsbDevice> VirtualDevice<D> {
    pub fn new(device: D) -> Self {
        Self { core: Arc::new(Core::new(device)) }
    }

    pub fn device(&self) -> &D {
        &self.core.dev
    }

    pub fn notify_in(&self, endpoint: u8) {
        self.core.link.notify_in(&self.core.dev, endpoint);
    }

    pub fn is_connected(&self) -> bool {
        self.core.link.is_connected()
    }

    /// Snapshot of whether the host has a pending bulk or interrupt IN request on any endpoint.
    /// Useful to detect demand even when a producer has not submitted its first frame yet.
    pub fn has_pending_in(&self) -> bool {
        self.core.link.has_pending_in()
    }

    pub fn configuration(&self) -> u8 {
        self.core.link.configuration()
    }
}

impl<D: UsbDevice> Clone for VirtualDevice<D> {
    fn clone(&self) -> Self {
        Self { core: Arc::clone(&self.core) }
    }
}

impl<D: UsbDevice + fmt::Debug> fmt::Debug for VirtualDevice<D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VirtualDevice")
            .field("device", &self.core.dev)
            .field("connected", &self.is_connected())
            .finish()
    }
}

#[derive(Clone)]
pub struct AnyDevice(pub(crate) Arc<Core<dyn UsbDevice>>);

impl AnyDevice {
    pub fn info(&self) -> &DeviceInfo {
        self.0.dev.info()
    }

    pub fn is_connected(&self) -> bool {
        self.0.link.is_connected()
    }
}

impl fmt::Debug for AnyDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let info = self.info();
        write!(f, "AnyDevice({:04x}:{:04x})", info.vendor_id(), info.product_id())
    }
}

pub trait Pluggable {
    fn as_any_device(&self) -> AnyDevice;
}

impl<D: UsbDevice> Pluggable for VirtualDevice<D> {
    fn as_any_device(&self) -> AnyDevice {
        AnyDevice(self.core.clone())
    }
}

impl Pluggable for AnyDevice {
    fn as_any_device(&self) -> AnyDevice {
        self.clone()
    }
}

impl<T: Pluggable + ?Sized> Pluggable for &T {
    fn as_any_device(&self) -> AnyDevice {
        (**self).as_any_device()
    }
}
