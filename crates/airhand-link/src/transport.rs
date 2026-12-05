use crate::merge::{Frame, Merge};
use crate::paths::Paths;
use airhand_proto::SessionLane;
use airhand_proto::datagram;
use airhand_proto::framing::{self, Decoded};
use airhand_proto::handshake::SEAL_OVERHEAD;
use airhand_proto::minicbor::Decode;
use airhand_proto::session::{ControllerMsg, HostMsg};
use anyhow::{Context, Result};
use bytes::Bytes;
use quinn::SendStream;
use std::future::Future;
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::debug;

use crate::secure::{Opener, Sealer};

pub fn seal(frame: Bytes, sealer: &mut Sealer) -> Result<Bytes> {
    let mut v = Vec::from(frame);
    v.reserve(SEAL_OVERHEAD);
    sealer.seal_frame(&mut v)?;
    Ok(Bytes::from(v))
}

pub trait Frames: Send {
    fn next(&mut self) -> impl Future<Output = Option<Bytes>> + Send;
}

impl Frames for mpsc::Receiver<Bytes> {
    async fn next(&mut self) -> Option<Bytes> {
        self.recv().await
    }
}

pub(crate) const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) async fn write_sealed(send: &mut SendStream, sealed: Bytes) -> Result<()> {
    tokio::time::timeout(WRITE_TIMEOUT, send.write_chunk(sealed))
        .await
        .context("session writer stalled")??;
    Ok(())
}

pub async fn write_lane(
    mut send: SendStream,
    mut rx: impl Frames,
    mut sealer: Sealer,
    mirror: Option<Paths>,
) -> Result<()> {
    while let Some(bytes) = rx.next().await {
        let sealed = seal(bytes, &mut sealer)?;
        if let Some(p) = &mirror {
            p.mirror(&sealed);
        }
        write_sealed(&mut send, sealed).await?;
    }
    send.finish()?;
    Ok(())
}

pub(crate) fn open_datagram<T: for<'b> Decode<'b, ()>>(opener: &mut Opener, d: &[u8]) -> Option<T> {
    if datagram::kind(d) != Some(datagram::CONTROL) {
        return None;
    }
    let body = d.get(datagram::HEADER..)?;
    let mut buf = [0; datagram::MAX - datagram::HEADER];
    let sealed = buf.get_mut(..body.len())?;
    sealed.copy_from_slice(body);
    match framing::decode(opener.open_in_place(sealed).ok()?) {
        Ok(Decoded::Msg(m)) => Some(m),
        _ => None,
    }
}

pub(crate) async fn next_msg<M>(merge: &mut Merge, lane: SessionLane) -> Result<Option<M>>
where
    M: for<'b> Decode<'b, ()> + LaneOf,
{
    loop {
        let Some(Frame { data, .. }) = merge.next().await? else {
            return Ok(None);
        };
        match framing::decode::<M>(&data)? {
            Decoded::Msg(m) => {
                anyhow::ensure!(m.lane() == lane, "a message on the wrong lane");
                return Ok(Some(m));
            }
            Decoded::Unknown(variant) => debug!(variant, "skipping a message from a newer peer"),
        }
    }
}

pub(crate) trait LaneOf {
    fn lane(&self) -> SessionLane;
}

impl LaneOf for HostMsg {
    fn lane(&self) -> SessionLane {
        HostMsg::lane(self)
    }
}

impl LaneOf for ControllerMsg {
    fn lane(&self) -> SessionLane {
        ControllerMsg::lane(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_proto::session::ControllerDatagram;

    #[test]
    fn control_datagrams_are_bounded_authenticated_and_deduplicated() {
        let (mut sealer, mut opener) = crate::secure::test_lane(false);
        let msg = ControllerDatagram::Ack {
            seq: 8,
            arrived: 19,
            stream: 2,
        };
        let packet = sealer.seal_control(5, &msg).unwrap();
        assert_eq!(datagram::session(&packet), Some(5));
        for n in 0..packet.len() {
            assert!(open_datagram::<ControllerDatagram>(&mut opener, &packet[..n]).is_none());
        }
        let mut tampered = packet.clone();
        tampered[datagram::HEADER] ^= 1;
        assert!(open_datagram::<ControllerDatagram>(&mut opener, &tampered).is_none());
        tampered.resize(datagram::MAX + 1, 0);
        assert!(open_datagram::<ControllerDatagram>(&mut opener, &tampered).is_none());
        assert!(matches!(
            open_datagram(&mut opener, &packet),
            Some(ControllerDatagram::Ack {
                seq: 8,
                arrived: 19,
                stream: 2
            })
        ));
        assert!(open_datagram::<ControllerDatagram>(&mut opener, &packet).is_none());
    }
}
