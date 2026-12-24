// Quinn's Windows sender derives ipi6_ifindex from a SocketAddr with scope
// zero. On a physical IPv6 socket specify the actual interface as well as the
// address. Keep the same ECN and segmentation metadata as Quinn.
use super::{Path, Transmit};
use std::{io, mem::size_of, net::Ipv6Addr, os::windows::io::AsRawSocket, ptr};
use windows_sys::Win32::Networking::WinSock::*;

#[repr(C)]
struct Message<T> {
    header: CMSGHDR,
    value: T,
}

impl<T> Message<T> {
    fn new(level: i32, kind: i32, value: T) -> Self {
        Self {
            header: CMSGHDR {
                // CMSG_LEN excludes the trailing word alignment.
                cmsg_len: size_of::<CMSGHDR>() + size_of::<T>(),
                cmsg_level: level,
                cmsg_type: kind,
            },
            value,
        }
    }
}

#[repr(C)]
struct Control {
    info: Message<IN6_PKTINFO>,
    ecn: Message<i32>,
    segment: Message<u32>,
}

pub(super) fn send(path: &Path, ip: Ipv6Addr, tx: &Transmit<'_>) -> io::Result<()> {
    let mut control = Control {
        info: Message::new(
            IPPROTO_IPV6,
            IPV6_PKTINFO,
            IN6_PKTINFO {
                ipi6_addr: IN6_ADDR {
                    u: IN6_ADDR_0 { Byte: ip.octets() },
                },
                ipi6_ifindex: path.index,
            },
        ),
        ecn: Message::new(IPPROTO_IPV6, IPV6_ECN, tx.ecn.map_or(0, |v| v as i32)),
        segment: Message::new(
            IPPROTO_UDP,
            UDP_SEND_MSG_SIZE,
            tx.segment_size.unwrap_or(0) as u32,
        ),
    };
    let control_len = if tx.segment_size.is_some() {
        size_of::<Control>()
    } else {
        std::mem::offset_of!(Control, segment)
    };
    let dest = socket2::SockAddr::from(tx.destination);
    let mut data = WSABUF {
        len: tx
            .contents
            .len()
            .try_into()
            .map_err(|_| io::ErrorKind::InvalidInput)?,
        buf: tx.contents.as_ptr().cast_mut(),
    };
    let msg = WSAMSG {
        name: dest.as_ptr().cast_mut().cast(),
        namelen: dest.len(),
        lpBuffers: &mut data,
        dwBufferCount: 1,
        Control: WSABUF {
            len: control_len as u32,
            buf: ptr::addr_of_mut!(control).cast(),
        },
        dwFlags: 0,
    };
    let mut sent = 0;
    // Synchronous non-overlapped send. All pointers remain live for the
    // call, Winsock reads the datagram and control buffers without mutation.
    let rc = unsafe {
        WSASendMsg(
            path.io.as_raw_socket() as SOCKET,
            &msg,
            0,
            &mut sent,
            ptr::null_mut(),
            None,
        )
    };
    if rc == SOCKET_ERROR {
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }
    Ok(())
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<Message<IN6_PKTINFO>>() == 40);
    assert!(std::mem::offset_of!(Control, segment) == 64);
    assert!(size_of::<Control>() == 88);
};
