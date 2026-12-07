use airhand_proto::framing::{self, Decoded, FrameError, PREFIX};
use airhand_proto::minicbor::{Decode, Encode};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

#[derive(Debug, thiserror::Error)]
pub enum WireError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Frame(#[from] FrameError),
}

pub async fn write_frame<W: AsyncWrite + Unpin>(
    w: &mut W,
    payload: &[u8],
) -> Result<(), WireError> {
    w.write_all(&framing::frame(payload)).await?;
    Ok(())
}

pub async fn write_msg<W, T>(w: &mut W, msg: &T) -> Result<(), WireError>
where
    W: AsyncWrite + Unpin,
    T: Encode<()>,
{
    w.write_all(&framing::encode(msg)).await?;
    Ok(())
}

async fn read_len<R: AsyncRead + Unpin>(r: &mut R, max: usize) -> Result<Option<usize>, WireError> {
    let mut prefix = [0u8; PREFIX];
    let mut got = 0;
    while got < PREFIX {
        let n = r.read(&mut prefix[got..]).await?;
        if n == 0 {
            if got == 0 {
                return Ok(None);
            }
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
        }
        got += n;
    }
    Ok(Some(framing::payload_len(prefix, max)?))
}

pub async fn read_frame<R: AsyncRead + Unpin>(
    r: &mut R,
    max: usize,
    buf: &mut Vec<u8>,
) -> Result<bool, WireError> {
    let Some(len) = read_len(r, max).await? else {
        return Ok(false);
    };
    buf.clear();
    while buf.len() < len {
        if buf.len() == buf.capacity() {
            reserve_for(buf, len);
        }
        let left = (len - buf.len()) as u64;
        if (&mut *r).take(left).read_buf(buf).await? == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
        }
    }
    Ok(true)
}

pub async fn read_msg<R, T>(
    r: &mut R,
    max: usize,
    buf: &mut Vec<u8>,
) -> Result<Option<T>, WireError>
where
    R: AsyncRead + Unpin,
    T: for<'b> Decode<'b, ()>,
{
    loop {
        if !read_frame(r, max, buf).await? {
            return Ok(None);
        }
        match framing::decode(buf)? {
            Decoded::Msg(m) => return Ok(Some(m)),
            Decoded::Unknown(variant) => {
                tracing::debug!(
                    variant,
                    len = buf.len(),
                    "skipping a message from a newer version"
                );
            }
        }
    }
}

pub async fn read_packet<R>(r: &mut R, max: usize) -> Result<Option<Vec<u8>>, WireError>
where
    R: AsyncRead + Unpin,
{
    Ok(read_packet_timed(r, max, || ()).await?.map(|(p, ())| p))
}

pub async fn read_packet_timed<R, T>(
    r: &mut R,
    max: usize,
    clock: impl FnOnce() -> T,
) -> Result<Option<(Vec<u8>, T)>, WireError>
where
    R: AsyncRead + Unpin,
{
    read_packet_watched(r, max, clock, |_| {}).await
}

const FIRST_ALLOC: usize = 64 * 1024;

fn reserve_for(buf: &mut Vec<u8>, len: usize) {
    let next = (buf.capacity() * 2).max(FIRST_ALLOC).min(len);
    buf.reserve_exact(next.saturating_sub(buf.len()));
}

pub async fn read_packet_watched<R, T>(
    r: &mut R,
    max: usize,
    clock: impl FnOnce() -> T,
    mut progress: impl FnMut(bool),
) -> Result<Option<(Vec<u8>, T)>, WireError>
where
    R: AsyncRead + Unpin,
{
    let Some(len) = read_len(r, max).await? else {
        return Ok(None);
    };
    let at = clock();
    progress(len == 0);
    let mut buf = Vec::new();
    while buf.len() < len {
        if buf.len() == buf.capacity() {
            reserve_for(&mut buf, len);
        }
        let left = (len - buf.len()) as u64;
        if (&mut *r).take(left).read_buf(&mut buf).await? == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
        }
        progress(buf.len() == len);
    }
    debug_assert!(buf.capacity() >= len);
    Ok(Some((buf, at)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_proto::session::{ByeReason, ControllerMsg, HostMsg, InputEvent};

    fn one_byte_at_a_time(data: &[u8]) -> impl AsyncRead + Unpin + '_ {
        struct OneByte<'a>(&'a [u8]);
        impl AsyncRead for OneByte<'_> {
            fn poll_read(
                mut self: std::pin::Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
                buf: &mut tokio::io::ReadBuf<'_>,
            ) -> std::task::Poll<std::io::Result<()>> {
                if let Some((&b, rest)) = self.0.split_first()
                    && buf.remaining() > 0
                {
                    buf.put_slice(&[b]);
                    self.0 = rest;
                }
                std::task::Poll::Ready(Ok(()))
            }
        }
        OneByte(data)
    }

    #[tokio::test]
    async fn messages_roundtrip_over_a_stream() {
        use airhand_proto::minicbor;
        #[derive(minicbor::Encode)]
        enum Future {
            #[n(200)]
            Hologram {
                #[n(0)]
                depth: u32,
            },
        }
        let mut wire = Vec::new();
        write_msg(&mut wire, &HostMsg::Bye(ByeReason::Kicked))
            .await
            .unwrap();
        write_msg(&mut wire, &Future::Hologram { depth: 3 })
            .await
            .unwrap();
        write_msg(&mut wire, &HostMsg::Bye(ByeReason::CodeChanged))
            .await
            .unwrap();
        let mut expected = framing::encode(&HostMsg::Bye(ByeReason::Kicked));
        expected.extend(framing::encode(&Future::Hologram { depth: 3 }));
        expected.extend(framing::encode(&HostMsg::Bye(ByeReason::CodeChanged)));
        assert_eq!(wire, expected);

        let mut buf = Vec::new();
        for mut r in [
            Box::new(&wire[..]) as Box<dyn AsyncRead + Unpin>,
            Box::new(one_byte_at_a_time(&wire)),
        ] {
            let m: HostMsg = read_msg(&mut r, 1 << 20, &mut buf).await.unwrap().unwrap();
            assert!(matches!(m, HostMsg::Bye(ByeReason::Kicked)));
            let m: HostMsg = read_msg(&mut r, 1 << 20, &mut buf).await.unwrap().unwrap();
            assert!(matches!(m, HostMsg::Bye(ByeReason::CodeChanged)));
            let end: Option<HostMsg> = read_msg(&mut r, 1 << 20, &mut buf).await.unwrap();
            assert!(end.is_none());
        }
    }

    #[tokio::test]
    async fn a_stream_cut_inside_a_frame_is_an_error() {
        let mut wire = Vec::new();
        write_frame(&mut wire, b"abcdef").await.unwrap();
        assert_eq!(wire, framing::frame(b"abcdef"));
        let mut buf = Vec::new();
        assert!(read_frame(&mut &wire[..], 16, &mut buf).await.unwrap());
        assert_eq!(buf, b"abcdef");
        assert!(!read_frame(&mut &wire[..0], 16, &mut buf).await.unwrap());
        for cut in 1..wire.len() {
            let r = read_frame(&mut &wire[..cut], 16, &mut buf).await;
            assert!(matches!(r, Err(WireError::Io(_))), "{cut}: {r:?}");
        }
    }

    #[tokio::test]
    async fn too_large() {
        let wire = framing::encode(&ControllerMsg::Input {
            t: 0,
            events: vec![InputEvent::Text {
                text: "x".repeat(100),
            }],
        });
        let mut buf = Vec::new();
        let res: Result<Option<ControllerMsg>, _> = read_msg(&mut &wire[..], 10, &mut buf).await;
        assert!(matches!(
            res,
            Err(WireError::Frame(FrameError::TooLarge(_)))
        ));
        assert!(buf.is_empty());
        let res = read_packet(&mut &[0xffu8, 0xff, 0xff, 0xff][..], 1 << 20).await;
        assert!(matches!(
            res,
            Err(WireError::Frame(FrameError::TooLarge(0xffff_ffff)))
        ));
    }

    #[tokio::test]
    async fn packets_are_read_raw() {
        use airhand_proto::media::{AudioHeader, HEADER_LEN, frame};
        let h = AudioHeader {
            seq: 1,
            start: false,
            capture_us: 5,
        };
        let mut wire = frame(&h.encode(), &[&[1, 2]]);
        wire.extend_from_slice(&frame(&h.encode(), &[]));
        let mut r = &wire[..];
        let a = read_packet(&mut r, 1024).await.unwrap().unwrap();
        assert_eq!(a.len(), HEADER_LEN + 2);
        assert_eq!(AudioHeader::decode(&a), Some(h));
        assert_eq!(
            read_packet(&mut r, 1024).await.unwrap().unwrap().len(),
            HEADER_LEN
        );
        assert!(read_packet(&mut r, 1024).await.unwrap().is_none());
        let mut r = &wire[..6];
        assert!(read_packet(&mut r, 1024).await.is_err());
        assert!(matches!(
            read_packet(&mut &wire[..], 10).await,
            Err(WireError::Frame(FrameError::TooLarge(26)))
        ));
        let mut slow = one_byte_at_a_time(&wire);
        let a = read_packet(&mut slow, 1024).await.unwrap().unwrap();
        assert_eq!(a.len(), HEADER_LEN + 2);
        assert_eq!(a.capacity(), a.len());
        let b = read_packet(&mut slow, 1024).await.unwrap().unwrap();
        assert_eq!(b.len(), HEADER_LEN);
        assert!(read_packet(&mut slow, 1024).await.unwrap().is_none());
    }

    #[test]
    fn allocation_follows_the_data_not_the_length_prefix() {
        let mut buf = Vec::new();
        reserve_for(&mut buf, 32 << 20);
        assert_eq!(buf.capacity(), FIRST_ALLOC);
        let len = (1 << 20) + 3;
        let mut buf = Vec::new();
        let mut caps = Vec::new();
        while buf.capacity() < len {
            reserve_for(&mut buf, len);
            caps.push(buf.capacity());
            buf.resize(buf.capacity(), 0);
        }
        let k = 1024;
        assert_eq!(caps, [64 * k, 128 * k, 256 * k, 512 * k, 1024 * k, len]);
        let mut small = Vec::new();
        reserve_for(&mut small, 100);
        assert_eq!(small.capacity(), 100);
    }

    #[tokio::test]
    async fn large_packets_grow_as_they_arrive() {
        let body: Vec<u8> = (0..FIRST_ALLOC * 3 + 7).map(|i| (i % 251) as u8).collect();
        let mut wire = framing::frame(&body);
        wire.extend_from_slice(&framing::frame(b"next"));
        let mut r = &wire[..];
        let a = read_packet(&mut r, 1 << 20).await.unwrap().unwrap();
        assert_eq!(a, body);
        assert_eq!(a.capacity(), a.len());
        assert_eq!(
            read_packet(&mut r, 1 << 20).await.unwrap().unwrap(),
            b"next"
        );
    }
}
