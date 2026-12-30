//! 剪贴板图片只在内存里处理。线上是静态、无损的 RGBA8 PNG，不信任对方声称的文件大小或图片尺寸。
use std::borrow::Cow;
use std::io::{Cursor, Write};
use std::sync::Weak;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use airhand_link::controller::Clip;
use airhand_link::files::{RemoteFile, RemoteOffer};
use airhand_proto::files::MAX_CLIPBOARD_PNG;
use arboard::ImageData;
use tokio::sync::watch;

use super::{POLL, hash, retry_write, sequence, with_clipboard};

#[cfg(any(windows, test))]
mod dibv5;

pub(super) fn read() -> Result<ImageData<'static>, arboard::Error> {
    match with_clipboard(|c| c.get_image()) {
        #[cfg(windows)]
        Err(arboard::Error::ConversionFailure) => dibv5::read(),
        result => result,
    }
}

const MAX_SIDE: usize = 16_384;
const MAX_RGBA: usize = 64 << 20;
const READ_CHUNK_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TOTAL_TIMEOUT: Duration = Duration::from_secs(120);
const READ_BUF: usize = 64 * 1024;

pub(super) enum EncodedImage {
    Clip(Clip),
    EchoOnly(u64),
}

struct LimitedWriter {
    buf: Vec<u8>,
    max: usize,
}

impl Write for LimitedWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.buf.len().saturating_add(data.len()) > self.max {
            return Err(std::io::Error::other(
                "encoded clipboard PNG exceeds limit",
            ));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn rgba_len(width: usize, height: usize) -> Option<usize> {
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return None;
    }
    let n = width.checked_mul(height)?.checked_mul(4)?;
    (n <= MAX_RGBA).then_some(n)
}

// 比较尺寸和像素而不是 PNG 字节：系统剪贴板不保留编码方式。
fn pixel_hash(image: &ImageData<'_>) -> u64 {
    hash(("rgba", image.width, image.height, image.bytes.as_ref()))
}

pub(super) fn encode_with(
    image: &ImageData<'_>,
    skip_encode: impl FnOnce(u64) -> bool,
) -> Option<EncodedImage> {
    let (w, h) = (image.width, image.height);
    if rgba_len(w, h)? != image.bytes.len() {
        return None;
    }
    let fingerprint = pixel_hash(image);
    if skip_encode(fingerprint) {
        return Some(EncodedImage::EchoOnly(fingerprint));
    }
    let mut out = LimitedWriter {
        buf: Vec::new(),
        max: MAX_CLIPBOARD_PNG,
    };
    {
        let mut encoder = png::Encoder::new(&mut out, w as u32, h as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&image.bytes).ok()?;
        writer.finish().ok()?;
    }
    Some(EncodedImage::Clip(Clip::Image {
        png: out.buf.into(),
        pixel_hash: fingerprint,
    }))
}

#[cfg(test)]
fn encode(image: &ImageData<'_>) -> Option<Clip> {
    match encode_with(image, |_| false)? {
        EncodedImage::Clip(clip) => Some(clip),
        EncodedImage::EchoOnly(_) => unreachable!(),
    }
}

pub(crate) fn decode(data: &[u8]) -> Option<ImageData<'static>> {
    if data.len() > MAX_CLIPBOARD_PNG {
        return None;
    }
    let mut decoder =
        png::Decoder::new_with_limits(Cursor::new(data), png::Limits { bytes: 16 << 20 });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let info = decoder.read_header_info().ok()?;
    let (width, height) = (info.width as usize, info.height as usize);
    let n = rgba_len(width, height)?;
    if (info.color_type, info.bit_depth) != (png::ColorType::Rgba, png::BitDepth::Eight) {
        return None;
    }
    let mut reader = decoder.read_info().ok()?;
    if reader.info().animation_control.is_some() || reader.output_buffer_size()? != n {
        return None;
    }
    let mut rgba = vec![0; n];
    reader.next_frame(&mut rgba).ok()?;
    reader.finish().ok()?;
    Some(ImageData {
        width,
        height,
        bytes: rgba.into(),
    })
}

/// 队列里、正在取、解码或写入的一张图片。无论成功、放不了还是中途被新内容取代，都解除对方的粘贴键等待。
pub(super) struct Incoming {
    pub offer: RemoteOffer,
    pub file: RemoteFile,
}

impl Drop for Incoming {
    fn drop(&mut self) {
        self.offer.ready();
    }
}

impl Incoming {
    /// 在唯一的阻塞写任务上取图、解码、写入。新写入可立即打断网络等待；本机在传输时又复制了东西也不覆盖它。
    pub fn write(
        &mut self,
        changed: &mut watch::Receiver<()>,
        synced: &Weak<AtomicU64>,
    ) -> Option<u64> {
        let Self { offer, file } = self;
        // 在前一项写完之后记下序号，否则会把我们自己的前一次写入当作更新的本机复制。
        let seq = sequence();
        let mut clip_events = super::changes_tx().subscribe();
        let current = || synced.strong_count() != 0 && offer.is_current() && sequence() == seq;
        let data = offer.runtime().block_on(while_current(
            read_png(file),
            changed,
            offer.wait_stale(),
            &mut clip_events,
            current,
        ))?;
        if changed.has_changed().unwrap_or(true) || !current() {
            return None;
        }
        let image = decode(&data)?;
        drop(data);
        let fingerprint = pixel_hash(&image);
        let cancel = || changed.has_changed().unwrap_or(true) || !current();
        retry_write(&cancel, || place(&image)).then_some(fingerprint)
    }
}

fn place(image: &ImageData<'_>) -> bool {
    with_clipboard(|c| {
        c.set_image(ImageData {
            width: image.width,
            height: image.height,
            bytes: Cow::Borrowed(&image.bytes),
        })
    })
    .is_ok()
}

async fn while_current<T>(
    read: impl Future<Output = Option<T>>,
    changed: &mut watch::Receiver<()>,
    stale: impl Future<Output = ()>,
    clip_events: &mut watch::Receiver<u64>,
    current: impl Fn() -> bool,
) -> Option<T> {
    let local_watch = async {
        while current() {
            if let Ok(Err(_)) = tokio::time::timeout(POLL, clip_events.changed()).await {
                tokio::time::sleep(POLL).await;
            }
        }
    };
    tokio::select! {
        biased;
        _ = changed.changed() => None,
        _ = stale => None,
        _ = local_watch => None,
        data = read => data,
    }
}

/// `RemoteOffer::image` 已经按编码大小筛过。复用文件流的额度、加密和中转限额，不占用控制 / 大块通道。
async fn read_png(file: &mut RemoteFile) -> Option<Vec<u8>> {
    let len = usize::try_from(file.size()).ok()?;
    if !(1..=MAX_CLIPBOARD_PNG).contains(&len) {
        return None;
    }
    let mut data = Vec::with_capacity(len.min(256 * 1024));
    let mut buf = vec![0u8; len.min(READ_BUF)];
    let deadline = tokio::time::Instant::now() + READ_TOTAL_TIMEOUT;
    while data.len() < len {
        let rem = deadline.checked_duration_since(tokio::time::Instant::now())?;
        let want = (len - data.len()).min(buf.len());
        let n = tokio::time::timeout(READ_CHUNK_TIMEOUT.min(rem), file.read(&mut buf[..want]))
            .await
            .ok()?
            .ok()?;
        if n == 0 {
            return None;
        }
        data.extend_from_slice(&buf[..n]);
    }
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_pixels_dimensions_alpha_and_echo_hash() {
        let pixels = ImageData {
            width: 2,
            height: 1,
            bytes: Cow::Borrowed(&[1, 2, 3, 255, 9, 8, 7, 64]),
        };
        let Some(Clip::Image {
            png,
            pixel_hash: sent,
        }) = encode(&pixels)
        else {
            panic!()
        };
        let received = decode(&png).unwrap();
        assert_eq!((received.width, received.height), (2, 1));
        assert_eq!(received.bytes, pixels.bytes);
        assert_eq!(pixel_hash(&received), sent);
        let vertical = ImageData {
            width: 1,
            height: 2,
            bytes: pixels.bytes.clone(),
        };
        assert_ne!(pixel_hash(&vertical), sent);
        assert!(decode(&png[..png.len() / 2]).is_none());
    }

    #[test]
    fn echo_skip_avoids_png_encoding_while_preserving_pixel_hash() {
        let pixels = ImageData {
            width: 2,
            height: 1,
            bytes: Cow::Borrowed(&[10, 20, 30, 255, 40, 50, 60, 255]),
        };
        let expected = pixel_hash(&pixels);
        match encode_with(&pixels, |h| h == expected).unwrap() {
            EncodedImage::EchoOnly(got) => assert_eq!(got, expected),
            EncodedImage::Clip(_) => panic!("expected echo skip"),
        }
        match encode_with(&pixels, |_| false).unwrap() {
            EncodedImage::Clip(Clip::Image { png, pixel_hash }) => {
                assert_eq!(pixel_hash, expected);
                assert!(!png.is_empty());
            }
            _ => panic!("expected encoded PNG"),
        }
    }

    #[test]
    fn limited_writer_stops_at_max_size() {
        let mut w = LimitedWriter {
            buf: Vec::new(),
            max: 5,
        };
        assert_eq!(w.write(b"abc").unwrap(), 3);
        assert!(w.write(b"def").is_err());
        assert_eq!(w.buf, b"abc");
        assert_eq!(w.write(b"de").unwrap(), 2);
        assert_eq!(w.buf, b"abcde");
    }

    #[tokio::test]
    async fn new_local_or_remote_copy_or_stale_offer_cancels_a_stalled_image() {
        use std::cell::Cell;
        for kind in ["local", "remote", "stale", "event"] {
            let (tx, mut changed) = watch::channel(());
            let (stale_tx, mut stale_rx) = watch::channel(false);
            let (ev_tx, mut clip_events) = watch::channel(0u64);
            let current = Cell::new(true);
            let (start, started) = tokio::sync::oneshot::channel();
            let read = async {
                start.send(()).unwrap();
                std::future::pending::<Option<Vec<u8>>>().await
            };
            let cancel = async {
                started.await.unwrap();
                match kind {
                    "local" => current.set(false),
                    "remote" => {
                        tx.send_replace(());
                    }
                    "stale" => {
                        stale_tx.send_replace(true);
                    }
                    "event" => {
                        current.set(false);
                        ev_tx.send_replace(1);
                    }
                    _ => unreachable!(),
                }
            };
            let stale = async {
                let _ = stale_rx.wait_for(|v| *v).await;
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(
                    while_current(read, &mut changed, stale, &mut clip_events, || {
                        current.get()
                    }),
                    cancel
                )
            })
            .await
            .unwrap();
            assert!(result.is_none(), "kind={kind}");
        }
    }

    #[test]
    #[ignore = "replaces the system clipboard; use an isolated desktop"]
    fn system_clipboard_roundtrips_a_bitmap() {
        let image = ImageData {
            width: 2,
            height: 1,
            bytes: Cow::Borrowed(&[25, 55, 70, 255, 0, 0, 0, 0]),
        };
        assert!(retry_write(&|| false, || place(&image)));
        let Some(super::super::CachedClip::Clip(Clip::Image {
            png,
            pixel_hash: got,
        })) = super::super::read_clip().unwrap()
        else {
            panic!("expected a clipboard bitmap")
        };
        assert_eq!(got, pixel_hash(&image));
        assert_eq!(decode(&png).unwrap().bytes, image.bytes);
    }

    #[test]
    fn rejects_bad_dimensions_and_non_png() {
        assert!(rgba_len(0, 4).is_none());
        assert!(rgba_len(usize::MAX, 2).is_none());
        assert!(rgba_len(MAX_SIDE, MAX_SIDE).is_none());
        assert!(decode(b"not a PNG").is_none());
        assert!(
            encode(&ImageData {
                width: 2,
                height: 1,
                bytes: Cow::Borrowed(&[0; 4])
            })
            .is_none()
        );
    }
}
