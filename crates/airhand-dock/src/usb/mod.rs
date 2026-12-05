mod descriptor;
mod device;
mod setup;

pub(crate) use descriptor::endpoint_slot;
pub use descriptor::{DeviceInfo, EndpointInfo, EndpointKind, Speed};
pub use device::{AnyDevice, ControlOutcome, LinkEvent, Pluggable, UsbDevice, VirtualDevice};
pub use setup::{Recipient, RequestKind, SetupPacket, descriptor_type, request};
