use std::ffi::{c_char, c_void};
use std::ptr::NonNull;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use airhand_proto::session::{Codec, EncoderInfo};
use anyhow::{Result, anyhow, bail};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMFormatDescription, CMSampleBuffer, CMTime, CMVideoCodecType,
    CMVideoFormatDescriptionGetH264ParameterSetAtIndex,
    CMVideoFormatDescriptionGetHEVCParameterSetAtIndex, kCMTimeInvalid, kCMVideoCodecType_AV1,
    kCMVideoCodecType_H264, kCMVideoCodecType_HEVC,
};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeightOfPlane, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferPool, CVPixelBufferUnlockBaseAddress, kCVImageBufferColorPrimaries_ITU_R_709_2,
    kCVImageBufferTransferFunction_ITU_R_709_2, kCVImageBufferYCbCrMatrix_ITU_R_709_2,
    kCVPixelBufferHeightKey, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_video_toolbox::{
    VTCompressionSession, VTCopySupportedPropertyDictionaryForEncoder, VTEncodeInfoFlags,
    VTPixelTransferSession, VTSessionSetProperty, kVTCompressionPropertyKey_AllowFrameReordering,
    kVTCompressionPropertyKey_AverageBitRate, kVTCompressionPropertyKey_ColorPrimaries,
    kVTCompressionPropertyKey_DataRateLimits, kVTCompressionPropertyKey_ExpectedFrameRate,
    kVTCompressionPropertyKey_H264EntropyMode, kVTCompressionPropertyKey_MaxFrameDelayCount,
    kVTCompressionPropertyKey_MaxKeyFrameInterval,
    kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality,
    kVTCompressionPropertyKey_ProfileLevel, kVTCompressionPropertyKey_RealTime,
    kVTCompressionPropertyKey_TransferFunction, kVTCompressionPropertyKey_YCbCrMatrix,
    kVTEncodeFrameOptionKey_ForceKeyFrame, kVTH264EntropyMode_CABAC,
    kVTPixelTransferPropertyKey_DestinationColorPrimaries,
    kVTPixelTransferPropertyKey_DestinationTransferFunction,
    kVTPixelTransferPropertyKey_DestinationYCbCrMatrix, kVTPixelTransferPropertyKey_RealTime,
    kVTPixelTransferPropertyKey_ScalingMode, kVTProfileLevel_H264_High_AutoLevel,
    kVTProfileLevel_HEVC_Main_AutoLevel, kVTScalingMode_Normal,
    kVTVideoEncoderSpecification_EnableLowLatencyRateControl,
    kVTPropertyNotSupportedErr,
    kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder,
    kVTVideoEncoderSpecification_RequiredEncoderGPURegistryID,
};
use yuvutils_rs::{YuvBiPlanarImageMut, YuvConversionMode, YuvRange, YuvStandardMatrix};

use super::{EncodedFrame, VideoEncoder};
use crate::host::capture::GpuFrame;
use crate::host::gpu::{ResolvedMacosGpu, resolved_macos_target};

fn nv12_source_attrs(w: u32, h: u32) -> CFRetained<CFDictionary> {
    let nv12 = CFNumber::new_i32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange as i32);
    let (width, height) = (CFNumber::new_i32(w as i32), CFNumber::new_i32(h as i32));
    let iosurface = CFDictionary::<CFString, CFType>::from_slices(&[], &[]);
    opaque(CFDictionary::<CFString, CFType>::from_slices(
        &[
            unsafe { kCVPixelBufferPixelFormatTypeKey },
            unsafe { kCVPixelBufferWidthKey },
            unsafe { kCVPixelBufferHeightKey },
            unsafe { kCVPixelBufferIOSurfacePropertiesKey },
        ],
        &[&nv12, &width, &height, &iosurface],
    ))
}

fn codec_type(c: Codec) -> CMVideoCodecType {
    match c {
        Codec::H264 | Codec::Riv | Codec::Unknown(_) => kCMVideoCodecType_H264,
        Codec::H265 => kCMVideoCodecType_HEVC,
        Codec::AV1 | Codec::AV1High => kCMVideoCodecType_AV1,
    }
}

fn hardware_spec(low_latency: bool, gpu_registry_id: Option<u64>) -> CFRetained<CFDictionary> {
    let yes: &CFType = CFBoolean::new(true);
    let reg_num = gpu_registry_id.map(|id| CFNumber::new_i64(id as i64));
    let mut keys: Vec<&CFString> =
        vec![unsafe { kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder }];
    let mut values: Vec<&CFType> = vec![yes];
    if low_latency {
        keys.push(unsafe { kVTVideoEncoderSpecification_EnableLowLatencyRateControl });
        values.push(yes);
    }
    if let Some(ref num) = reg_num {
        keys.push(unsafe { kVTVideoEncoderSpecification_RequiredEncoderGPURegistryID });
        values.push(num);
    }
    opaque(CFDictionary::<CFString, CFType>::from_slices(
        &keys, &values,
    ))
}

fn opaque(d: CFRetained<CFDictionary<CFString, CFType>>) -> CFRetained<CFDictionary> {
    unsafe { CFRetained::cast_unchecked(d) }
}

const ENCODE_WAIT: Duration = Duration::from_millis(150);

fn check_property_status(codec: Codec, key: &CFString, status: i32) -> Result<()> {
    // 部分半虚拟化硬件编码器不支持指定 ProfileLevel，但用默认值就能编码。
    if status == kVTPropertyNotSupportedErr
        && key == unsafe { kVTCompressionPropertyKey_ProfileLevel }
    {
        tracing::debug!(
            ?codec,
            status,
            "VideoToolbox ProfileLevel unsupported, using encoder default"
        );
    } else if status != 0 {
        bail!("VTSessionSetProperty({key}): OSStatus {status}");
    }
    Ok(())
}

/// 本机是否有这种格式的硬件编码器（Apple 芯片：H.264 / HEVC）。
pub fn has_hardware(codec: Codec) -> bool {
    if codec == Codec::AV1 {
        return false;
    }
    let reg_id = match resolved_macos_target() {
        ResolvedMacosGpu::Software => return false,
        ResolvedMacosGpu::Auto => None,
        ResolvedMacosGpu::RegistryId(id) => Some(id),
    };
    let spec = hardware_spec(false, reg_id);
    let mut id: *const CFString = std::ptr::null();
    let mut props: *const CFDictionary = std::ptr::null();
    let status = unsafe {
        VTCopySupportedPropertyDictionaryForEncoder(
            1920,
            1080,
            codec_type(codec),
            Some(&spec),
            &mut id,
            &mut props,
        )
    };
    unsafe {
        let _ = NonNull::new(id.cast_mut()).map(|p| CFRetained::from_raw(p));
        let _ = NonNull::new(props.cast_mut()).map(|p| CFRetained::from_raw(p));
    }
    if status != 0 {
        return false;
    }
    let mut ptr: *mut VTCompressionSession = std::ptr::null_mut();
    let status = unsafe {
        VTCompressionSession::create(
            None,
            1280,
            720,
            codec_type(codec),
            Some(&spec),
            None,
            None,
            None,
            std::ptr::null_mut(),
            NonNull::from(&mut ptr),
        )
    };
    let Some(session) = (status == 0)
        .then(|| NonNull::new(ptr).map(|p| unsafe { CFRetained::from_raw(p) }))
        .flatten()
    else {
        return false;
    };
    let prep = unsafe { session.prepare_to_encode_frames() };
    unsafe { session.invalidate() };
    prep == 0
}

struct OutputSlot {
    expected_token: usize,
    ready: Option<(usize, Result<Option<EncodedFrame>, String>)>,
}

struct CallbackState {
    codec: Codec,
    slot: Mutex<OutputSlot>,
    cv: Condvar,
}

unsafe extern "C-unwind" fn on_output(
    refcon: *mut c_void,
    frame_refcon: *mut c_void,
    status: i32,
    flags: VTEncodeInfoFlags,
    sample: *mut CMSampleBuffer,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if refcon.is_null() {
            return;
        }
        let state = unsafe { &*(refcon as *const CallbackState) };
        let token = frame_refcon as usize;
        let r = if status != 0 {
            Err(format!("encoding failed: OSStatus {status}"))
        } else if flags.contains(VTEncodeInfoFlags::FrameDropped) {
            Ok(None)
        } else {
            match unsafe { sample.as_ref() } {
                None => Ok(None),
                Some(sb) => to_annexb(sb, state.codec).map(Some),
            }
        };
        let mut slot = state.slot.lock().unwrap_or_else(|e| e.into_inner());
        if slot.expected_token == 0 || token == 0 || token >= slot.expected_token {
            slot.ready = Some((token, r));
            state.cv.notify_all();
        }
    }));
}

struct GpuScaler {
    session: CFRetained<VTPixelTransferSession>,
    pool: CFRetained<CVPixelBufferPool>,
}

impl GpuScaler {
    fn new(w: u32, h: u32) -> Result<Self> {
        let mut ptr: *mut VTPixelTransferSession = std::ptr::null_mut();
        let status = unsafe { VTPixelTransferSession::create(None, NonNull::from(&mut ptr)) };
        let session = match (status, NonNull::new(ptr)) {
            (0, Some(p)) => unsafe { CFRetained::from_raw(p) },
            _ => bail!("VTPixelTransferSessionCreate({w}x{h}) failed (OSStatus {status})"),
        };
        let set_opt = |key: &CFString, val: &CFType| {
            let st = unsafe { VTSessionSetProperty(&session, key, Some(val)) };
            if st != 0 {
                tracing::debug!(w, h, "VTPixelTransfer property ignored: OSStatus {st}");
            }
        };
        unsafe {
            set_opt(kVTPixelTransferPropertyKey_ScalingMode, kVTScalingMode_Normal);
            set_opt(kVTPixelTransferPropertyKey_RealTime, CFBoolean::new(true));
            set_opt(
                kVTPixelTransferPropertyKey_DestinationColorPrimaries,
                kCVImageBufferColorPrimaries_ITU_R_709_2,
            );
            set_opt(
                kVTPixelTransferPropertyKey_DestinationTransferFunction,
                kCVImageBufferTransferFunction_ITU_R_709_2,
            );
            set_opt(
                kVTPixelTransferPropertyKey_DestinationYCbCrMatrix,
                kCVImageBufferYCbCrMatrix_ITU_R_709_2,
            );
        }
        let attrs = nv12_source_attrs(w, h);
        let mut pool_ptr: *mut CVPixelBufferPool = std::ptr::null_mut();
        let ret = unsafe {
            CVPixelBufferPool::create(None, None, Some(&attrs), NonNull::from(&mut pool_ptr))
        };
        let pool = match (ret, NonNull::new(pool_ptr)) {
            (0, Some(p)) => unsafe { CFRetained::from_raw(p) },
            _ => {
                unsafe { session.invalidate() };
                bail!("CVPixelBufferPoolCreate({w}x{h}) failed (CVReturn {ret})");
            }
        };
        Ok(Self { session, pool })
    }

    fn scale(&self, src: &CVPixelBuffer) -> Result<CFRetained<CVPixelBuffer>> {
        let mut dst_ptr: *mut CVPixelBuffer = std::ptr::null_mut();
        let ret = unsafe {
            CVPixelBufferPool::create_pixel_buffer(None, &self.pool, NonNull::from(&mut dst_ptr))
        };
        let dst = match (ret, NonNull::new(dst_ptr)) {
            (0, Some(p)) => unsafe { CFRetained::from_raw(p) },
            _ => bail!("CVPixelBufferPoolCreatePixelBuffer failed (CVReturn {ret})"),
        };
        let status = unsafe { self.session.transfer_image(src, &dst) };
        if status != 0 {
            bail!("VTPixelTransferSessionTransferImage: OSStatus {status}");
        }
        Ok(dst)
    }
}

impl Drop for GpuScaler {
    fn drop(&mut self) {
        unsafe { self.session.invalidate() };
    }
}

pub struct VtEncoder {
    session: CFRetained<VTCompressionSession>,
    out: Box<CallbackState>,
    scaler: Option<GpuScaler>,
    info: EncoderInfo,
    kbps: u32,
    fps: u8,
    epoch: Instant,
    last_pts: i64,
    next_token: usize,
    use_async_wait: bool,
    uv_scratch: Vec<u8>,
    gpu: bool,
}

impl VtEncoder {
    #[cfg(test)]
    pub(super) fn synthetic(&mut self, bgra: &[u8]) -> Result<GpuFrame> {
        Ok(GpuFrame::synthetic(self.pixel_buffer(bgra)?))
    }

    /// `gpu`：采集给的是系统缩放好的画面（[`GpuFrame`]），尺寸和编码尺寸一样时直接编码它们
    pub fn new(
        codec: Codec,
        w: u32,
        h: u32,
        fps: u8,
        kbps: u32,
        gpu: Option<&GpuFrame>,
    ) -> Result<Self> {
        Self::open(codec, (w, h), fps, kbps, gpu, true)
    }

    /// RIV 的每条视频记录必须有完整画面。视频会议的低延迟码控会主动丢帧，
    /// 导致重建会话、重发 IDR，在大分辨率下反而更慢。仍用实时模式、禁用 B 帧。
    pub(super) fn for_riv(
        codec: Codec,
        size: (u32, u32),
        fps: u8,
        kbps: u32,
        frame: &GpuFrame,
    ) -> Result<Self> {
        Self::open(codec, size, fps, kbps, Some(frame), false)
    }

    fn open(
        codec: Codec,
        (w, h): (u32, u32),
        fps: u8,
        kbps: u32,
        gpu: Option<&GpuFrame>,
        mut low_latency: bool,
    ) -> Result<Self> {
        if matches!(codec, Codec::AV1 | Codec::AV1High) {
            bail!("VideoToolbox can't encode AV1");
        }
        let reg_id = match resolved_macos_target() {
            ResolvedMacosGpu::Software => {
                bail!("hardware encoding disabled by GPU preference")
            }
            ResolvedMacosGpu::Auto => None,
            ResolvedMacosGpu::RegistryId(id) => Some(id),
        };
        let out = Box::new(CallbackState {
            codec,
            slot: Mutex::new(OutputSlot {
                expected_token: 0,
                ready: None,
            }),
            cv: Condvar::new(),
        });
        let mut scaler = None;
        let use_gpu = match gpu {
            Some(g) if g.size() == (w, h) => true,
            Some(g) => match GpuScaler::new(w, h) {
                Ok(s) => {
                    let (sw, sh) = g.size();
                    tracing::debug!(src_w = sw, src_h = sh, w, h, "VideoToolbox GPU scaler active");
                    scaler = Some(s);
                    true
                }
                Err(e) => {
                    tracing::warn!("can't create VideoToolbox GPU scaler, using CPU path: {e:#}");
                    false
                }
            },
            None => false,
        };
        let source_attrs = (!use_gpu).then(|| nv12_source_attrs(w, h));
        let mut session = None;

        for attempt in [low_latency, false] {
            let spec = hardware_spec(attempt, reg_id);
            let mut ptr: *mut VTCompressionSession = std::ptr::null_mut();
            let status = unsafe {
                VTCompressionSession::create(
                    None,
                    w as i32,
                    h as i32,
                    codec_type(codec),
                    Some(&spec),
                    source_attrs.as_deref(),
                    None,
                    Some(on_output),
                    (&raw const *out).cast_mut().cast(),
                    NonNull::from(&mut ptr),
                )
            };
            if let (0, Some(p)) = (status, NonNull::new(ptr)) {
                session = Some(unsafe { CFRetained::from_raw(p) });
                low_latency = attempt;
                break;
            }
            tracing::debug!(
                ?codec,
                low_latency = attempt,
                status,
                "VTCompressionSessionCreate failed"
            );
            if !attempt {
                bail!("can't create the VideoToolbox {codec:?} encoder (OSStatus {status})");
            }
        }
        let session = session.ok_or_else(|| anyhow!("no VideoToolbox session"))?;

        let mut me = Self {
            session,
            out,
            scaler,
            info: EncoderInfo {
                codec,
                name: format!(
                    "VideoToolbox {}",
                    match codec {
                        Codec::H264 | Codec::Riv | Codec::Unknown(_) => "H.264",
                        Codec::H265 => "HEVC",
                        Codec::AV1 | Codec::AV1High => "AV1",
                    }
                ),
                hardware: true,
                width: w,
                height: h,
                stream: 0,
            },
            kbps: 0,
            fps: fps.max(1),
            epoch: Instant::now(),
            last_pts: -1,
            next_token: 0,
            use_async_wait: false,
            uv_scratch: Vec::new(),
            gpu: use_gpu,
        };
        let yes: &CFType = CFBoolean::new(true);
        let no: &CFType = CFBoolean::new(false);
        let profile: &CFType = match codec {
            Codec::H265 => unsafe { kVTProfileLevel_HEVC_Main_AutoLevel },
            _ => unsafe { kVTProfileLevel_H264_High_AutoLevel },
        };
        let fps_num = CFNumber::new_i32(fps.max(1) as i32);
        let gop = CFNumber::new_i32(i32::MAX);
        let max_frame_delay_zero;
        {
            let set_opt = |key: &CFString, value: &CFType| {
                if let Err(e) = me.set(key, value) {
                    tracing::debug!(?codec, "optional VideoToolbox property ignored: {e}");
                }
            };
            unsafe {
                me.set(kVTCompressionPropertyKey_RealTime, yes)?;
                me.set(kVTCompressionPropertyKey_AllowFrameReordering, no)?;
                max_frame_delay_zero = match me.set(
                    kVTCompressionPropertyKey_MaxFrameDelayCount,
                    &CFNumber::new_i32(0),
                ) {
                    Ok(()) => true,
                    Err(e) => {
                        tracing::debug!(?codec, "optional VideoToolbox property ignored: {e}");
                        false
                    }
                };
                set_opt(
                    kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality,
                    yes,
                );
                set_opt(kVTCompressionPropertyKey_ProfileLevel, profile);
                if codec != Codec::H265 {
                    set_opt(kVTCompressionPropertyKey_H264EntropyMode, kVTH264EntropyMode_CABAC);
                }
                set_opt(kVTCompressionPropertyKey_ExpectedFrameRate, &fps_num);
                if me
                    .set(kVTCompressionPropertyKey_MaxKeyFrameInterval, &gop)
                    .is_err()
                {
                    set_opt(
                        kVTCompressionPropertyKey_MaxKeyFrameInterval,
                        &CFNumber::new_i32(100_000),
                    );
                }
                set_opt(
                    kVTCompressionPropertyKey_ColorPrimaries,
                    kCVImageBufferColorPrimaries_ITU_R_709_2,
                );
                set_opt(
                    kVTCompressionPropertyKey_TransferFunction,
                    kCVImageBufferTransferFunction_ITU_R_709_2,
                );
                set_opt(
                    kVTCompressionPropertyKey_YCbCrMatrix,
                    kCVImageBufferYCbCrMatrix_ITU_R_709_2,
                );
            }
        }
        me.use_async_wait = low_latency || max_frame_delay_zero;
        me.set_bitrate(kbps);
        let status = unsafe { me.session.prepare_to_encode_frames() };
        if status != 0 {
            bail!("VideoToolbox can't prepare the encoder (OSStatus {status})");
        }
        tracing::debug!(
            ?codec,
            low_latency,
            use_async_wait = me.use_async_wait,
            "VideoToolbox session created"
        );
        Ok(me)
    }

    fn set(&self, key: &CFString, value: &CFType) -> Result<()> {
        let status = unsafe { VTSessionSetProperty(&self.session, key, Some(value)) };
        check_property_status(self.info.codec, key, status)
    }

    fn fill_buffer(
        &mut self,
        fill: impl FnOnce(&mut [u8], usize, &mut [u8], usize, &mut Vec<u8>) -> Result<()>,
    ) -> Result<CFRetained<CVPixelBuffer>> {
        let (w, h) = (self.info.width, self.info.height);
        let pool = unsafe { self.session.pixel_buffer_pool() }
            .ok_or_else(|| anyhow!("the encoder has no pixel buffer pool"))?;
        let mut ptr: *mut CVPixelBuffer = std::ptr::null_mut();
        let ret =
            unsafe { CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut ptr)) };
        let pb = match (ret, NonNull::new(ptr)) {
            (0, Some(p)) => unsafe { CFRetained::from_raw(p) },
            _ => bail!("can't get a pixel buffer (CVReturn {ret})"),
        };
        let flags = CVPixelBufferLockFlags::empty();
        if unsafe { CVPixelBufferLockBaseAddress(&pb, flags) } != 0 {
            bail!("can't lock the pixel buffer");
        }
        let scratch = &mut self.uv_scratch;
        let r = (|| {
            let y_stride = CVPixelBufferGetBytesPerRowOfPlane(&pb, 0);
            let uv_stride = CVPixelBufferGetBytesPerRowOfPlane(&pb, 1);
            let y_rows = CVPixelBufferGetHeightOfPlane(&pb, 0);
            let uv_rows = CVPixelBufferGetHeightOfPlane(&pb, 1);
            let y_ptr = CVPixelBufferGetBaseAddressOfPlane(&pb, 0) as *mut u8;
            let uv_ptr = CVPixelBufferGetBaseAddressOfPlane(&pb, 1) as *mut u8;
            if y_ptr.is_null() || uv_ptr.is_null() || y_rows < h as usize || y_stride < w as usize {
                bail!("unexpected pixel buffer layout");
            }
            // UV 平面每行的有效字节数和行数（4:2:0，U、V 交错）
            let (uv_row, uv_h) = ((w as usize).div_ceil(2) * 2, (h as usize).div_ceil(2));
            if uv_stride < uv_row || uv_rows < uv_h {
                bail!("unexpected pixel buffer layout");
            }
            let (y, uv) = unsafe {
                (
                    std::slice::from_raw_parts_mut(y_ptr, y_stride * y_rows),
                    std::slice::from_raw_parts_mut(uv_ptr, uv_stride * uv_rows),
                )
            };
            fill(y, y_stride, uv, uv_stride, scratch)
        })();
        unsafe { CVPixelBufferUnlockBaseAddress(&pb, flags) };
        r.map(|()| pb)
    }

    /// 宽度没有对齐时（例如 1662、1590）CoreVideo 会在每行末尾补字节，而 yuvutils 0.8 的 NV12 只接受紧密排列的
    /// UV 平面（Y 平面没有这个限制）：UV 先转换进紧密排列的缓冲区，再逐行复制进去。
    fn pixel_buffer(&mut self, bgra: &[u8]) -> Result<CFRetained<CVPixelBuffer>> {
        let (w, h) = (self.info.width, self.info.height);
        if bgra.len() < w as usize * h as usize * 4 { bail!("input BGRA buffer too small"); }
        self.fill_buffer(|y, y_stride, uv, uv_stride, scratch| {
            let (uv_row, uv_h) = ((w as usize).div_ceil(2) * 2, (h as usize).div_ceil(2));
            let packed = uv_stride == uv_row && uv.len() == uv_row * uv_h;
            if !packed {
                scratch.resize(uv_row * uv_h, 0);
            }
            let mut img = YuvBiPlanarImageMut {
                y_plane: yuvutils_rs::BufferStoreMut::Borrowed(y),
                y_stride: y_stride as u32,
                uv_plane: yuvutils_rs::BufferStoreMut::Borrowed(if packed {
                    &mut *uv
                } else {
                    scratch.as_mut_slice()
                }),
                uv_stride: if packed { uv_stride } else { uv_row } as u32,
                width: w,
                height: h,
            };
            yuvutils_rs::bgra_to_yuv_nv12(
                &mut img,
                bgra,
                w * 4,
                YuvRange::Limited,
                YuvStandardMatrix::Bt709,
                YuvConversionMode::Balanced,
            )
            .map_err(|e| anyhow!("color conversion failed: {e:?}"))?;
            if !packed {
                for (dst, src) in uv.chunks_mut(uv_stride).zip(scratch.chunks(uv_row)) {
                    dst[..uv_row].copy_from_slice(src);
                }
            }
            Ok(())
        })
    }

    /// RIV 窗口与色度网格对齐。只复制窗口内的 NV12，不做 NV12 → RGB → BGRA → NV12。
    pub(super) fn encode_region(
        &mut self,
        frame: &GpuFrame,
        p: Option<crate::host::capture::Nv12<'_>>,
        r: riv_hybrid::Region,
        key: bool,
    ) -> Result<Option<EncodedFrame>> {
        let (w, h) = (self.info.width as usize, self.info.height as usize);
        let (fw, fh) = frame.size();
        if r.right > fw as usize
            || r.bottom > fh as usize
            || r.right.checked_sub(r.left) != Some(w)
            || r.bottom.checked_sub(r.top) != Some(h)
            || (r.left | r.top | w | h) & 1 != 0
        {
            bail!("invalid NV12 crop");
        }
        if (fw as usize, fh as usize) == (w, h) {
            return self.encode_gpu(frame, key);
        }
        let p = p.ok_or_else(|| anyhow!("missing RIV crop source"))?;
        let pb = self.fill_buffer(|y, ys, uv, us, _| {
            for ((src, stride), dst, pitch, scale) in [(p.y, y, ys, 1), (p.uv, uv, us, 2)] {
                let start = r.top / scale * stride + r.left;
                for (from, to) in src[start..]
                    .chunks(stride)
                    .zip(dst.chunks_mut(pitch))
                    .take(h / scale)
                {
                    to[..w].copy_from_slice(&from[..w]);
                }
            }
            Ok(())
        })?;
        self.submit(&pb, key)
    }
}

impl VideoEncoder for VtEncoder {
    fn info(&self) -> &EncoderInfo {
        &self.info
    }

    fn set_bitrate(&mut self, kbps: u32) {
        if kbps == self.kbps {
            return;
        }
        self.kbps = kbps;
        let bps = kbps.saturating_mul(1000).min(i32::MAX as u32) as i32;
        let bytes = CFNumber::new_i64(bps as i64 * 3 / 2 / 8);
        let secs = CFNumber::new_f64(1.0);
        let limits =
            objc2_core_foundation::CFArray::<CFNumber>::from_retained_objects(&[bytes, secs]);
        unsafe {
            if let Err(e) = self.set(
                kVTCompressionPropertyKey_AverageBitRate,
                &CFNumber::new_i32(bps),
            ) {
                tracing::warn!("{e:#}");
            }
            if let Err(e) = self.set(kVTCompressionPropertyKey_DataRateLimits, &limits) {
                tracing::debug!("{e:#}");
            }
        }
    }

    fn set_fps(&mut self, fps: u8) -> bool {
        let fps = fps.max(1);
        if fps == self.fps {
            return true;
        }
        match unsafe {
            self.set(
                kVTCompressionPropertyKey_ExpectedFrameRate,
                &CFNumber::new_i32(fps as i32),
            )
        } {
            Ok(()) => {
                self.fps = fps;
                true
            }
            Err(e) => {
                tracing::debug!(fps, "can't update VideoToolbox ExpectedFrameRate: {e:#}");
                false
            }
        }
    }

    fn encode(&mut self, bgra: &[u8], force_key: bool) -> Result<Option<EncodedFrame>> {
        let pb = self.pixel_buffer(bgra)?;
        self.submit(&pb, force_key)
    }

    fn takes_gpu(&self) -> bool {
        self.gpu
    }

    fn encode_gpu(&mut self, frame: &GpuFrame, force_key: bool) -> Result<Option<EncodedFrame>> {
        let (w, h) = (self.info.width, self.info.height);
        if frame.size() == (w, h) {
            return self.submit(frame.pixel_buffer(), force_key);
        }
        if self.scaler.is_none() {
            self.scaler = Some(GpuScaler::new(w, h)?);
        }
        let scaled = self
            .scaler
            .as_ref()
            .unwrap()
            .scale(frame.pixel_buffer())?;
        self.submit(&scaled, force_key)
    }
}

impl VtEncoder {
    fn submit(&mut self, pb: &CVPixelBuffer, force_key: bool) -> Result<Option<EncodedFrame>> {
        let pts = (self.epoch.elapsed().as_micros() as i64).max(self.last_pts + 1);
        self.last_pts = pts;
        let cm_pts = unsafe { CMTime::new(pts, 1_000_000) };
        let duration = unsafe { CMTime::new(1, self.fps.max(1) as i32) };
        let props = force_key.then(|| {
            let yes: &CFType = CFBoolean::new(true);
            opaque(CFDictionary::<CFString, CFType>::from_slices(
                &[unsafe { kVTEncodeFrameOptionKey_ForceKeyFrame }],
                &[yes],
            ))
        });
        self.next_token = self.next_token.wrapping_add(1).max(1);
        let token = self.next_token;
        {
            let mut slot = self.out.slot.lock().unwrap_or_else(|e| e.into_inner());
            slot.expected_token = token;
            slot.ready = None;
        }
        let mut info_flags = VTEncodeInfoFlags::empty();
        let status = unsafe {
            self.session.encode_frame(
                pb,
                cm_pts,
                duration,
                props.as_deref(),
                token as *mut c_void,
                &mut info_flags,
            )
        };
        if status != 0 {
            let mut slot = self.out.slot.lock().unwrap_or_else(|e| e.into_inner());
            slot.expected_token = 0;
            slot.ready = None;
            bail!("VTCompressionSessionEncodeFrame: OSStatus {status}");
        }
        if info_flags.contains(VTEncodeInfoFlags::FrameDropped) {
            let mut slot = self.out.slot.lock().unwrap_or_else(|e| e.into_inner());
            slot.expected_token = 0;
            slot.ready = None;
            return Ok(None);
        }
        let mut result = {
            let mut slot = self.out.slot.lock().unwrap_or_else(|e| e.into_inner());
            if slot.ready.is_none() && self.use_async_wait {
                (slot, _) = self
                    .out
                    .cv
                    .wait_timeout_while(slot, ENCODE_WAIT, |s| s.ready.is_none())
                    .unwrap_or_else(|e| e.into_inner());
            }
            let taken = slot.ready.take();
            if taken.is_some() {
                slot.expected_token = 0;
            }
            taken
        };
        if result.is_none() {
            let status = unsafe { self.session.complete_frames(cm_pts) };
            let mut slot = self.out.slot.lock().unwrap_or_else(|e| e.into_inner());
            slot.expected_token = 0;
            if status != 0 {
                slot.ready = None;
                bail!("VTCompressionSessionCompleteFrames: OSStatus {status}");
            }
            result = slot.ready.take();
        }
        match result {
            Some((_, Ok(f))) => Ok(f),
            Some((_, Err(e))) => Err(anyhow!(e)),
            None => Ok(None),
        }
    }
}

impl Drop for VtEncoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.session.complete_frames(kCMTimeInvalid);
            self.session.invalidate();
        }
    }
}

fn to_annexb(sb: &CMSampleBuffer, codec: Codec) -> Result<EncodedFrame, String> {
    let desc = unsafe { sb.format_description() };
    let (param_count, nal_len) = match desc.as_deref() {
        Some(d) => param_set_header(d, codec),
        None => (0, 4),
    };
    let block = unsafe { sb.data_buffer() }.ok_or("the encoded frame has no data")?;
    let len = unsafe { block.data_length() };
    let mut owned = Vec::new();
    let raw: &[u8] = if len == 0 {
        &[]
    } else {
        let mut len_at_offset = 0usize;
        let mut total_len = 0usize;
        let mut ptr: *mut c_char = std::ptr::null_mut();
        let status = unsafe {
            block.data_pointer(0, &mut len_at_offset, &mut total_len, &mut ptr)
        };
        if status == 0 && !ptr.is_null() && len_at_offset >= len && total_len >= len {
            unsafe { std::slice::from_raw_parts(ptr.cast::<u8>().cast_const(), len) }
        } else {
            owned.resize(len, 0);
            let status = unsafe {
                block.copy_data_bytes(0, len, NonNull::new_unchecked(owned.as_mut_ptr().cast()))
            };
            if status != 0 {
                return Err(format!("CMBlockBufferCopyDataBytes: OSStatus {status}"));
            }
            &owned
        }
    };
    let scan = super::scan_length_prefixed_nals(raw, nal_len, codec == Codec::H265)?;
    let params = if scan.key && !scan.has_param_sets && param_count > 0 {
        match desc.as_deref() {
            Some(d) => collect_parameter_sets(d, codec, param_count),
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };
    let data = super::write_length_prefixed_as_annexb(raw, nal_len, scan.annexb_len, &params)?;
    Ok(EncodedFrame {
        data,
        key: scan.key,
        ltr: None,
    })
}

fn get_param_set_at(
    desc: &CMFormatDescription,
    codec: Codec,
    i: usize,
    ptr: &mut *const u8,
    size: &mut usize,
    count: &mut usize,
    nal: &mut i32,
) -> i32 {
    unsafe {
        match codec {
            Codec::H265 => CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(
                desc, i, ptr, size, count, nal,
            ),
            _ => {
                CMVideoFormatDescriptionGetH264ParameterSetAtIndex(desc, i, ptr, size, count, nal)
            }
        }
    }
}

fn param_set_header(desc: &CMFormatDescription, codec: Codec) -> (usize, usize) {
    let (mut ptr, mut size, mut count, mut nal) = (std::ptr::null(), 0usize, 0usize, 4i32);
    if get_param_set_at(desc, codec, 0, &mut ptr, &mut size, &mut count, &mut nal) != 0 {
        return (0, 4);
    }
    (count, nal.clamp(1, 4) as usize)
}

fn collect_parameter_sets<'a>(
    desc: &'a CMFormatDescription,
    codec: Codec,
    count: usize,
) -> Vec<&'a [u8]> {
    let mut sets = Vec::with_capacity(count);
    let (mut ptr, mut size) = (std::ptr::null(), 0usize);
    for i in 0..count {
        if get_param_set_at(desc, codec, i, &mut ptr, &mut size, &mut 0, &mut 0) == 0
            && !ptr.is_null()
            && size > 0
        {
            sets.push(unsafe { std::slice::from_raw_parts(ptr, size) });
        }
    }
    sets
}

#[cfg(test)]
mod tests {
    use super::super::{
        annexb_nal_types, scan_length_prefixed_nals, write_length_prefixed_as_annexb,
    };
    use super::*;

    const START_CODE: [u8; 4] = [0, 0, 0, 1];

    #[test]
    fn avcc_to_annexb() {
        let raw = [0, 0, 0, 2, 0x65, 0xaa, 0, 0, 0, 1, 0x41];
        let scan = scan_length_prefixed_nals(&raw, 4, false).unwrap();
        assert_eq!(
            write_length_prefixed_as_annexb(&raw, 4, scan.annexb_len, &[]).unwrap(),
            vec![0, 0, 0, 1, 0x65, 0xaa, 0, 0, 0, 1, 0x41]
        );
        let raw2 = [0, 2, 0x65, 0xaa];
        let scan2 = scan_length_prefixed_nals(&raw2, 2, false).unwrap();
        assert_eq!(
            write_length_prefixed_as_annexb(&raw2, 2, scan2.annexb_len, &[]).unwrap(),
            vec![0, 0, 0, 1, 0x65, 0xaa]
        );
        assert!(scan_length_prefixed_nals(&[0, 0, 0, 9, 0x65], 4, false).is_err());
    }

    #[test]
    fn converts_unaligned_widths() {
        if !has_hardware(Codec::H264) {
            println!("没有硬件编码器，跳过");
            return;
        }
        for (w, h) in [(1590u32, 994u32), (1662, 1080), (1728, 1080), (722, 406)] {
            let mut enc = VtEncoder::new(Codec::H264, w, h, 30, 4000, None).unwrap();
            let red = [0u8, 0, 255, 255].repeat((w * h) as usize);
            let pb = enc.pixel_buffer(&red).unwrap();
            let ro = CVPixelBufferLockFlags::ReadOnly;
            assert_eq!(unsafe { CVPixelBufferLockBaseAddress(&pb, ro) }, 0);
            let plane = |i: usize, rows: usize, row: usize| {
                let stride = CVPixelBufferGetBytesPerRowOfPlane(&pb, i);
                let p = CVPixelBufferGetBaseAddressOfPlane(&pb, i) as *const u8;
                let all = unsafe { std::slice::from_raw_parts(p, stride * rows) };
                (
                    stride,
                    all.chunks(stride)
                        .map(|r| r[..row].to_vec())
                        .collect::<Vec<_>>(),
                )
            };
            let (y_stride, y) = plane(0, h as usize, w as usize);
            let (uv_stride, uv) = plane(1, h as usize / 2, w as usize);
            unsafe { CVPixelBufferUnlockBaseAddress(&pb, ro) };
            println!("{w}x{h}: Y 每行 {y_stride} 字节，UV 每行 {uv_stride} 字节");
            assert!(
                y.iter().flatten().all(|&v| v.abs_diff(63) <= 1),
                "{w}x{h} Y"
            );
            for row in &uv {
                for p in row.as_chunks::<2>().0 {
                    assert!(
                        p[0].abs_diff(102) <= 1 && p[1].abs_diff(240) <= 1,
                        "{w}x{h} UV {p:?}"
                    );
                }
            }
            assert!(
                enc.encode(&red, true).unwrap().is_some(),
                "{w}x{h} 没有编出画面"
            );
        }
    }

    #[test]
    fn hardware_probe() {
        let h264 = has_hardware(Codec::H264);
        println!(
            "H.264 {h264}, HEVC {}, AV1 {}",
            has_hardware(Codec::H265),
            has_hardware(Codec::AV1)
        );
    }

    #[test]
    fn encodes_annexb() {
        for codec in [Codec::H264, Codec::H265] {
            if !has_hardware(codec) {
                println!("{codec:?}: 没有硬件编码器，跳过");
                continue;
            }
            let (w, h) = (1280u32, 720u32);
            let mut enc = VtEncoder::new(codec, w, h, 30, 4000, None).unwrap();
            let mut frame = vec![0u8; (w * h * 4) as usize];
            let hevc = codec == Codec::H265;
            let mut kinds = Vec::new();
            for i in 0..12u32 {
                for (p, px) in frame.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let (x, y) = (p as u32 % w, p as u32 / w);
                    let on = (x / 32 + y / 32 + i) % 2 == 0;
                    *px = if on {
                        [200, 80, 30, 255]
                    } else {
                        [20, 40, 220, 255]
                    };
                }
                let t = Instant::now();
                let f = enc
                    .encode(&frame, i == 0 || i == 8)
                    .unwrap()
                    .expect("编码器丢了帧");
                let types: Vec<u8> = annexb_nal_types(&f.data, hevc).collect();
                assert!(f.data.starts_with(&START_CODE), "不是 Annex-B");
                println!(
                    "{codec:?} #{i}: {} 字节，{:?}，NAL {types:?}",
                    f.data.len(),
                    t.elapsed()
                );
                kinds.push(f.key);
                if f.key {
                    let need: &[u8] = if hevc { &[32, 33, 34] } else { &[7, 8] };
                    for n in need {
                        assert!(types.contains(n), "关键帧缺少参数集 {n}");
                    }
                }
            }
            assert!(kinds[0] && kinds[8], "请求的关键帧没有生效: {kinds:?}");
            assert!(
                !kinds[1..8].iter().any(|&k| k),
                "出现了多余的关键帧: {kinds:?}"
            );
            enc.set_bitrate(1000);
            assert!(enc.encode(&frame, false).unwrap().is_some());
        }
    }
}
