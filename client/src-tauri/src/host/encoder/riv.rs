//! 每一路一个 RIV Hybrid 会话。Airhand 负责传输、确认、丢帧恢复和限速；
//! RIV 负责桌面、视频窗口、全屏视频之间的切换及各自的参考图。

use std::io;

use airhand_proto::session::{Codec, EncoderInfo};
use anyhow::Result;
use riv_hybrid::{AccessUnit, Budget, FramePacket, Region, Sender, Session, Size, Video, VideoSet};

use super::{EncodedFrame, GpuFrame, VideoEncoder, annexb_nal_types, software::OpenH264Encoder};

#[cfg(all(windows, target_arch = "x86_64"))]
mod gpu;

pub(super) fn open(
    size: (u32, u32),
    fps: u8,
    kbps: u32,
    gpu: Option<&GpuFrame>,
    decoders: VideoSet,
    allow_hw: bool,
) -> Result<Box<dyn VideoEncoder>> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    if let Some(frame) = gpu {
        match gpu::GpuEncoder::new(frame, size, fps, kbps, decoders) {
            Ok(enc) => return Ok(Box::new(enc)),
            Err(e) => tracing::info!("RIV GPU unavailable, using CPU: {e:#}"),
        }
    }
    #[cfg(not(any(all(windows, target_arch = "x86_64"), target_os = "macos")))]
    let _ = gpu;
    // Keep the native video encoder even without the D3D11/NVENC backend.
    // Don't open a hardware session until Hybrid actually selects motion.
    if allow_hw && !decoders.is_empty() {
        let available = super::available_codecs();
        if let Some(v) = decoders.iter().find(|&v| match v {
            Video::H264 => super::has_hardware(Codec::H264),
            _ => available.contains(&codec(v)),
        }) {
            let enc = RivEncoder::portable(size, fps, kbps, Some(v), true)?;
            #[cfg(target_os = "macos")]
            let enc = {
                let mut enc = enc;
                enc.native = gpu.is_some_and(|frame| frame.size() == size);
                enc
            };
            return Ok(Box::new(enc));
        }
    }
    Ok(Box::new(RivEncoder::new(size, fps, kbps, decoders)?))
}

fn codec(v: Video) -> Codec {
    match v {
        Video::Av1 => Codec::AV1,
        Video::Hevc => Codec::H265,
        Video::H264 => Codec::H264,
    }
}

const SOFTWARE_VIDEO: VideoSet = VideoSet::H264;

// 更换后端时从新会话的独立记录开始。
fn session_id() -> u64 {
    rand::random::<u64>().max(1)
}

#[derive(Default)]
struct Output {
    started: bool,
}

impl Output {
    fn budget(&self, kbps: u32, session: Session) -> Budget {
        // 管线在编码前已等过发送窗口，没有额外排队的记录。
        let mut budget = Budget::from_link(kbps, session.fps(), 200, 0);
        if !self.started {
            // 仅首帧放宽无损试编。单独改 refresh，避免低帧率下连带提高增量上限。
            budget.refresh = Budget::from_link(kbps, session.fps(), 500, 0).refresh;
        }
        budget
    }

    fn finish(&mut self, packet: Option<FramePacket>) -> Option<EncodedFrame> {
        let frame = packet?;
        self.started = true;
        Some(EncodedFrame {
            data: frame.data,
            key: frame.key,
            ltr: None,
        })
    }
}

struct RivEncoder {
    info: EncoderInfo,
    session: Session,
    sender: Sender,
    output: Output,
    rgb: Vec<u8>,
    crop: Vec<u8>,
    kbps: u32,
    video: Option<Box<dyn VideoEncoder>>,
    #[cfg(target_os = "macos")]
    native: bool,
    #[cfg(target_os = "macos")]
    uv: Vec<u8>,
}

impl RivEncoder {
    fn new(size: (u32, u32), fps: u8, kbps: u32, decoders: VideoSet) -> Result<Self> {
        Self::portable(
            size,
            fps,
            kbps,
            Video::negotiate(SOFTWARE_VIDEO, decoders),
            false,
        )
    }

    fn portable(
        (width, height): (u32, u32),
        fps: u8,
        kbps: u32,
        video: Option<Video>,
        hardware: bool,
    ) -> Result<Self> {
        let session = Session::new(
            session_id(),
            Size::new(width as usize, height as usize)?,
            fps.into(),
            video,
        )?;
        Ok(Self {
            info: EncoderInfo {
                codec: Codec::Riv,
                name: match video {
                    Some(v) if hardware => format!(
                        "RIV Hybrid / {} {v}",
                        if cfg!(target_os = "macos") {
                            "VideoToolbox"
                        } else if cfg!(windows) {
                            "Windows HW"
                        } else {
                            "GStreamer"
                        }
                    ),
                    Some(_) => "RIV Hybrid / OpenH264".into(),
                    None => "RIV / Lossless".into(),
                },
                hardware,
                width,
                height,
                stream: 0,
            },
            session,
            sender: Sender::new(session),
            output: Output::default(),
            rgb: vec![0; session.size().bytes()],
            crop: Vec::new(),
            kbps,
            video: None,
            #[cfg(target_os = "macos")]
            native: false,
            #[cfg(target_os = "macos")]
            uv: Vec::new(),
        })
    }

    fn submit(
        &mut self,
        bgra: &[u8],
        gpu: Option<&GpuFrame>,
        force_key: bool,
    ) -> Result<Option<EncodedFrame>> {
        let packet = self.sender.submit_framed(
            &self.rgb,
            self.output.budget(self.kbps, self.session),
            force_key,
            &mut VideoBackend {
                bgra,
                gpu,
                hardware: self.info.hardware,
                crop: &mut self.crop,
                session: self.session,
                kbps: self.kbps,
                encoder: &mut self.video,
            },
        )?;
        Ok(self.output.finish(packet))
    }
}

impl VideoEncoder for RivEncoder {
    fn info(&self) -> &EncoderInfo {
        &self.info
    }

    fn set_bitrate(&mut self, kbps: u32) {
        self.kbps = kbps;
    }

    fn request_refinement(&mut self) -> bool {
        self.sender.request_refinement()
    }

    fn encode(&mut self, bgra: &[u8], force_key: bool) -> Result<Option<EncodedFrame>> {
        let (w, h) = (self.info.width, self.info.height);
        yuvutils_rs::bgra_to_rgb(bgra, w * 4, &mut self.rgb, w * 3, w, h)?;
        self.submit(bgra, None, force_key)
    }

    #[cfg(target_os = "macos")]
    fn takes_gpu(&self) -> bool {
        self.native
    }

    #[cfg(target_os = "macos")]
    fn encode_gpu(&mut self, frame: &GpuFrame, force_key: bool) -> Result<Option<EncodedFrame>> {
        frame.read_rgb(&mut self.rgb, &mut self.uv)?;
        self.submit(&[], Some(frame), force_key)
    }
}

// submit 的 RGB24 和这里的 BGRA 来自同一张已缩放的采集图。仅在 RIV 选中视频时
// 才建编码器、转 YUV；更换裁剪尺寸时从 IDR 开始，不允许跳帧或延迟输出。
struct VideoBackend<'a> {
    bgra: &'a [u8],
    gpu: Option<&'a GpuFrame>,
    hardware: bool,
    crop: &'a mut Vec<u8>,
    session: Session,
    kbps: u32,
    encoder: &'a mut Option<Box<dyn VideoEncoder>>,
}

impl riv_hybrid::VideoEncoder for VideoBackend<'_> {
    fn supports_regions(&self) -> bool {
        true
    }

    fn encode(&mut self, rgb: &[u8], key: bool) -> io::Result<AccessUnit> {
        self.encode_region(rgb, Region::full(self.session.size()), key)
    }

    fn encode_region(&mut self, rgb: &[u8], rect: Region, key: bool) -> io::Result<AccessUnit> {
        let (w, h) = (
            (rect.right - rect.left) as u32,
            (rect.bottom - rect.top) as u32,
        );
        let size = self.session.size();
        let share = (100 * rect.pixels() / (size.width() * size.height()) + 25).clamp(35, 100);
        let kbps = (self.kbps * share as u32 / 100).max(64);
        let full = rect == Region::full(size);
        let gpu = self.gpu.filter(|_| full);
        let layer = self.session.video().ok_or(io::ErrorKind::Unsupported)?;
        let enc = match &mut *self.encoder {
            Some(enc) if (enc.info().width, enc.info().height) == (w, h) => enc,
            slot => {
                let fps = self.session.fps() as u8;
                slot.insert(if self.hardware {
                    super::hardware_encoder(codec(layer), (w, h), fps, kbps, gpu)
                        .map_err(io::Error::other)?
                } else {
                    Box::new(OpenH264Encoder::new(w, h, fps, kbps).map_err(io::Error::other)?)
                })
            }
        };
        enc.set_bitrate(kbps);
        let frame = if let Some(frame) = gpu {
            // Pass ScreenCaptureKit's original NV12 buffer straight to VT.
            enc.encode_gpu(frame, key)
        } else if full {
            enc.encode(self.bgra, key)
        } else {
            self.crop.resize(rect.pixels() * 4, 0);
            for (y, dst) in (rect.top..rect.bottom).zip(self.crop.chunks_exact_mut(w as usize * 4))
            {
                let start = y * size.width() + rect.left;
                if self.bgra.is_empty() {
                    yuvutils_rs::rgb_to_bgra(
                        &rgb[start * 3..][..w as usize * 3],
                        w * 3,
                        dst,
                        w * 4,
                        w,
                        1,
                    )
                    .map_err(io::Error::other)?;
                } else {
                    dst.copy_from_slice(&self.bgra[start * 4..][..w as usize * 4]);
                }
            }
            enc.encode(self.crop, key)
        }
        .map_err(io::Error::other)?
        .ok_or_else(|| io::Error::other("missing RIV video picture"))?;
        let independent = frame.key
            && match layer {
                Video::H264 => annexb_nal_types(&frame.data, false).any(|n| n == 5),
                Video::Hevc => annexb_nal_types(&frame.data, true).any(|n| (16..=21).contains(&n)),
                // The platform AV1 encoder already validates the sequence header and frame.
                Video::Av1 => true,
            };
        Ok(AccessUnit {
            bytes: frame.data,
            key: independent,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openh264::formats::YUVSource;
    use riv_hybrid::{HEADER, Mode, Partition, SurfaceReceiver};

    #[test]
    #[ignore = "requires a platform hardware encoder; synthetic input only"]
    fn platform_video_backend_starts_on_motion_and_recovers() -> Result<()> {
        use rand::{RngCore, SeedableRng, rngs::StdRng};
        let mut rng = StdRng::seed_from_u64(470);
        let mut pixels = vec![0; 640 * 360 * 4];
        let mut tested = 0;
        for v in VideoSet::ALL.iter() {
            let mut enc = open((640, 360), 30, 4000, None, VideoSet::only(v), true)?;
            if !enc.info().hardware {
                continue;
            }
            tested += 1;
            pixels.fill(0);
            let key = enc.encode(&pixels, true)?.unwrap();
            let s = Session::parse(&key.data[..HEADER])?;
            assert_eq!(s.video(), Some(v));
            assert_eq!(s.inspect(&key.data[HEADER..])?.mode, Mode::Screen);
            for force in [false, false, true] {
                rng.fill_bytes(&mut pixels);
                let frame = enc.encode(&pixels, force)?.unwrap();
                assert_eq!(frame.key, force);
                let r = s.inspect(&frame.data[if force { HEADER } else { 0 }..])?;
                assert_eq!(r.mode, Mode::Video(v));
                if force {
                    assert_eq!(r.base, 0);
                }
            }
        }
        assert!(tested > 0, "no hardware encoder found");
        Ok(())
    }

    #[test]
    fn no_common_software_video_stays_exact_even_over_budget() -> Result<()> {
        for decoders in [VideoSet::NONE, VideoSet::HEVC | VideoSet::AV1] {
            let mut enc = RivEncoder::new((320, 256), 30, 100, decoders)?;
            assert_eq!(enc.session.video(), None);
            assert_eq!(enc.info().name, "RIV / Lossless");
            let mut rx = SurfaceReceiver::<()>::new(enc.session);
            let mut bgra = vec![0; 320 * 256 * 4];
            for i in 0..3 {
                for (n, b) in bgra.iter_mut().enumerate() {
                    *b = n.wrapping_mul(97).wrapping_add(i) as u8;
                }
                let frame = enc.encode(&bgra, i == 2)?.unwrap();
                assert_eq!(frame.key, i != 1);
                let data = if frame.key {
                    assert_eq!(Session::parse(&frame.data[..HEADER])?.video(), None);
                    &frame.data[HEADER..]
                } else {
                    &frame.data[..]
                };
                assert_eq!(enc.session.inspect(data)?.mode, Mode::Screen);
                rx.apply_with(data, |_, _| unreachable!())?;
                assert!(rx.screen_update(None).unwrap().rgb == enc.rgb);
                assert!(enc.encode(&bgra, false)?.is_none());
                assert!(!enc.request_refinement() && enc.video.is_none());
            }
        }
        Ok(())
    }

    #[test]
    fn first_refresh_keeps_the_low_fps_delta_cap() -> Result<()> {
        let session = Session::new(1, Size::new(320, 256)?, 1, Some(Video::H264))?;
        let mut output = Output::default();
        assert!(output.finish(None).is_none());
        let budget = output.budget(4000, session);
        assert_eq!((budget.refresh, budget.delta), (250_000, 100_000));
        Ok(())
    }

    #[test]
    fn only_the_first_packet_gets_a_larger_lossless_budget() -> Result<()> {
        use rand::{RngCore, SeedableRng, rngs::StdRng};

        // 一条有细节的横幅，其余是纯色桌面。无损记录能放进 500 ms，放不进 200 ms。
        let mut bgra = vec![0; 320 * 256 * 4];
        StdRng::seed_from_u64(42).fill_bytes(&mut bgra[..320 * 40 * 4]);
        let mut enc = RivEncoder::new((320, 256), 30, 1000, VideoSet::H264)?;
        let first = enc.encode(&bgra, true)?.unwrap();
        assert!(first.key);
        let record = &first.data[HEADER..];
        assert_eq!(enc.session.inspect(record)?.mode, Mode::Screen);
        assert!((25_001..=62_500).contains(&record.len()));
        let mut rx = SurfaceReceiver::<()>::new(enc.session);
        rx.apply_with(record, |_, _| unreachable!())?;
        assert_eq!(rx.screen_update(None).unwrap().rgb, enc.rgb);

        // 同一桌面丢帧恢复时不再放宽，静止后的无损回填也仍受原预算限制。
        let recovery = enc.encode(&bgra, true)?.unwrap();
        assert!(recovery.key);
        assert_eq!(
            enc.session.inspect(&recovery.data[HEADER..])?.mode,
            Mode::Video(Video::H264)
        );
        assert!(enc.request_refinement());
        assert!(enc.encode(&bgra, false)?.is_none());
        Ok(())
    }

    #[test]
    fn screen_hold_delta_and_idle_recovery() -> Result<()> {
        let mut enc = RivEncoder::new((320, 256), 30, 4000, VideoSet::H264)?;
        let mut bgra = vec![0; 320 * 256 * 4];
        let key = enc.encode(&bgra, true)?.unwrap();
        assert!(key.key && enc.video.is_none());
        let session = Session::parse(&key.data[..HEADER])?;
        assert_eq!(session.video(), Some(Video::H264));
        let mut rx = SurfaceReceiver::<()>::new(session);
        rx.apply_with(&key.data[HEADER..], |_, _| unreachable!())?;
        assert!(!enc.request_refinement());
        bgra[3] = 255; // alpha is not part of the desktop
        assert!(enc.encode(&bgra, false)?.is_none());
        bgra[..3].copy_from_slice(&[10, 20, 30]);
        let delta = enc.encode(&bgra, false)?.unwrap();
        let r = session.inspect(&delta.data)?;
        assert_eq!(
            (delta.key, r.tick, r.base, r.mode),
            (false, 3, 1, Mode::Screen)
        );
        rx.apply_with(&delta.data, |_, _| unreachable!())?;
        assert_eq!(&rx.screen_update(None).unwrap().rgb[..3], &[30, 20, 10]);
        let mut late = SurfaceReceiver::<()>::new(session);
        assert!(late.apply_with(&delta.data, |_, _| unreachable!()).is_err());
        let refresh = enc.encode(&bgra, true)?.unwrap();
        assert!(refresh.key);
        assert_eq!(Session::parse(&refresh.data[..HEADER])?, session);
        late.apply_with(&refresh.data[HEADER..], |_, _| unreachable!())?;
        assert_eq!(
            late.screen_update(None).unwrap().rgb,
            rx.screen_update(None).unwrap().rgb
        );
        Ok(())
    }

    #[test]
    fn cropped_video_keeps_the_desktop_and_reveals_exact_pixels() -> Result<()> {
        let mut enc = RivEncoder::new((320, 256), 30, 4000, VideoSet::H264)?;
        enc.session = Session::new(7, enc.session.size(), 30, Some(Video::H264))?;
        enc.sender = Sender::new(enc.session);
        let mut bgra = vec![0; 320 * 256 * 4];
        let key = enc.encode(&bgra, true)?.unwrap();
        let rect = Region {
            left: 192,
            top: 128,
            right: 320,
            bottom: 256,
        };
        enc.sender.set_partition(Partition::Fixed(rect))?;
        for y in rect.top..rect.bottom {
            bgra[(y * 320 + rect.left) * 4..(y + 1) * 320 * 4].fill(255);
        }
        let window = enc.encode(&bgra, false)?.unwrap();
        assert!(!window.key);
        let record = enc.session.inspect(&window.data)?;
        assert_eq!(record.mode, Mode::Spatial(rect));
        let unit = record.overlay.unwrap();
        assert_eq!(unit.base, 0);
        let mut decoder = openh264::decoder::Decoder::new()?;
        let decoded = decoder.decode(unit.data)?.unwrap();
        assert_eq!(decoded.dimensions(), (128, 128));
        assert!(decoded.y()[0] > 200);
        bgra[..3].copy_from_slice(&[10, 20, 30]);
        let edit = enc.encode(&bgra, false)?.unwrap();
        assert!(
            enc.session
                .inspect(&edit.data)?
                .overlay
                .unwrap()
                .data
                .is_empty()
        );
        enc.sender.set_partition(Partition::Whole)?;
        bgra[4..].fill(0); // reveal the original black background
        let reveal = enc.encode(&bgra, false)?.unwrap();
        assert_eq!(enc.session.inspect(&reveal.data)?.mode, Mode::Screen);
        let mut rx = SurfaceReceiver::new(enc.session);
        rx.apply_with(&key.data[HEADER..], |_, _| unreachable!())?;
        for frame in [&window, &edit, &reveal] {
            rx.apply_with(&frame.data, |_, reset| {
                assert!(reset);
                Ok((Size::new(128, 128)?, ()))
            })?;
        }
        assert_eq!(rx.screen_update(None).unwrap().rgb, enc.rgb);
        Ok(())
    }

    #[test]
    fn full_video_idr_is_not_a_transport_refresh() -> Result<()> {
        let mut enc = RivEncoder::new((320, 256), 30, 4000, VideoSet::H264)?;
        let mut bgra = vec![0; 320 * 256 * 4];
        enc.encode(&bgra, true)?.unwrap();
        for (i, b) in bgra.iter_mut().enumerate() {
            *b = i.wrapping_mul(97) as u8;
        }
        let video = enc.encode(&bgra, false)?.unwrap();
        assert!(!video.key);
        let r = enc.session.inspect(&video.data)?;
        assert_eq!((r.mode, r.base), (Mode::Video(Video::H264), 0));
        assert!(enc.request_refinement());
        let refresh = enc.encode(&bgra, true)?.unwrap();
        assert!(refresh.key);
        let mut decoder = openh264::decoder::Decoder::new()?;
        let r = enc.session.inspect(&refresh.data[HEADER..])?;
        let image = decoder.decode(r.payload)?.unwrap();
        assert_eq!(image.dimensions(), (320, 256));
        Ok(())
    }
}
