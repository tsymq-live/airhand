use std::ffi::c_void;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use airhand_link::hw_abi::amf::*;
use airhand_proto::session::{Codec, EncoderInfo};
use anyhow::{Result, anyhow, bail};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW, LoadLibraryW,
};
use windows::core::{Interface, s, w};

use super::d3d11::{
    CpuNv12Uploader, D3d11Nv12Converter, adapter_vendor_and_luid, open_adapter_device,
};
use super::{
    EncodedFrame, VideoEncoder, annexb_nal_types, ensure_av1_temporal_delimiter,
    extract_parameter_sets, is_sync_keyframe_with_headers,
};
use crate::host::capture::GpuFrame;
use crate::host::gpu::{ResolvedWindowsGpu, WindowsGpuTarget, resolved_windows_target};

const AMD_VENDOR_ID: u32 = 0x1002;

struct AmfLibrary {
    _module: HMODULE,
    version: u64,
    factory: *mut AmfFactory,
}

unsafe impl Send for AmfLibrary {}
unsafe impl Sync for AmfLibrary {}

fn load_library() -> Result<&'static AmfLibrary, String> {
    static LIB: OnceLock<Result<AmfLibrary, String>> = OnceLock::new();
    LIB.get_or_init(|| unsafe {
        let module = LoadLibraryExW(w!("amfrt64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
            .or_else(|_| LoadLibraryW(w!("amfrt64.dll")))
            .map_err(|e| format!("amfrt64.dll unavailable: {e}"))?;

        let Some(query_sym) = GetProcAddress(module, s!("AMFQueryVersion")) else {
            return Err("missing AMFQueryVersion in amfrt64.dll".into());
        };
        let query_ver: AmfQueryVersionFn = std::mem::transmute(query_sym);
        let mut ver = 0u64;
        let res = query_ver(&mut ver);
        if res != AMF_OK {
            return Err(format!("AMFQueryVersion failed (result {res})"));
        }

        let Some(init_sym) = GetProcAddress(module, s!("AMFInit")) else {
            return Err("missing AMFInit in amfrt64.dll".into());
        };
        let init_fn: AmfInitFn = std::mem::transmute(init_sym);
        let mut factory: *mut AmfFactory = std::ptr::null_mut();
        let res = init_fn(ver, &mut factory);
        if res != AMF_OK || factory.is_null() {
            let mut fallback = std::ptr::null_mut();
            let res2 = init_fn(AMF_FULL_VERSION, &mut fallback);
            if res2 != AMF_OK || fallback.is_null() {
                return Err(format!("AMFInit failed (result {res} / {res2})"));
            }
            factory = fallback;
        }
        Ok(AmfLibrary {
            _module: module,
            version: ver,
            factory,
        })
    })
    .as_ref()
    .map_err(Clone::clone)
}

pub fn dll_available() -> bool {
    load_library().is_ok()
}

struct AmfContextGuard(*mut AmfContext);

impl Drop for AmfContextGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let vtbl = &*(*self.0).p_vtbl;
                let _ = (vtbl.terminate)(self.0);
                let _ = (vtbl.release)(self.0);
            }
        }
    }
}

struct AmfComponentGuard(*mut AmfComponent);

impl Drop for AmfComponentGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let vtbl = &*(*self.0).p_vtbl;
                let _ = (vtbl.terminate)(self.0);
                let _ = (vtbl.release)(self.0);
            }
        }
    }
}

struct AmfSurfaceGuard(*mut AmfSurface);

impl Drop for AmfSurfaceGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let vtbl = &*(*self.0).p_vtbl;
                let _ = (vtbl.release)(self.0);
            }
        }
    }
}

struct AmfDataGuard(*mut AmfData);

impl Drop for AmfDataGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let vtbl = &*(*self.0).p_vtbl;
                let _ = (vtbl.release)(self.0);
            }
        }
    }
}

struct AmfBufferGuard(*mut AmfBuffer);

impl Drop for AmfBufferGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let vtbl = &*(*self.0).p_vtbl;
                let _ = (vtbl.release)(self.0);
            }
        }
    }
}

#[inline]
unsafe fn comp_set(comp: *mut AmfComponent, key: &str, val: AmfVariantStruct) -> i32 {
    let wkey = wide_str(key);
    unsafe { ((*(*comp).p_vtbl).set_property)(comp, wkey.as_ptr(), val) }
}

#[inline]
unsafe fn comp_set_checked(comp: *mut AmfComponent, key: &str, val: AmfVariantStruct) -> Result<()> {
    let res = unsafe { comp_set(comp, key, val) };
    if res != AMF_OK {
        bail!("AMF SetProperty({key}) failed with status {res}");
    }
    Ok(())
}

#[inline]
unsafe fn surf_set(surf: *mut AmfSurface, key: &str, val: AmfVariantStruct) -> i32 {
    let wkey = wide_str(key);
    unsafe { ((*(*surf).p_vtbl).set_property)(surf, wkey.as_ptr(), val) }
}

#[inline]
unsafe fn data_get_i64(data: *mut AmfData, key: &str) -> Option<i64> {
    let wkey = wide_str(key);
    let mut val = AmfVariantStruct::default();
    let res = unsafe { ((*(*data).p_vtbl).get_property)(data, wkey.as_ptr(), &mut val) };
    if res == AMF_OK {
        val.as_int64()
    } else {
        None
    }
}

fn component_id(codec: Codec) -> Result<&'static str> {
    match codec {
        Codec::H265 => Ok(AMF_VIDEO_ENCODER_HEVC),
        Codec::H264 => Ok(AMF_VIDEO_ENCODER_VCE_AVC),
        Codec::AV1 => Ok(AMF_VIDEO_ENCODER_AV1),
        Codec::AV1High | Codec::Riv | Codec::Unknown(_) => bail!("AMF does not support {codec:?}"),
    }
}

enum AmfInputMode {
    Gpu(D3d11Nv12Converter),
    Cpu(CpuNv12Uploader),
}

pub struct AmfEncoder {
    // Drop order matters: destroy component & AMF context before releasing D3D11 textures/device.
    comp: AmfComponentGuard,
    context: AmfContextGuard,
    input: AmfInputMode,
    _ctx: ID3D11DeviceContext,
    _device: ID3D11Device,
    info: EncoderInfo,
    seq_header: Vec<u8>,
    kbps: u32,
    fps: u8,
    frame_idx: u64,
}

unsafe impl Send for AmfEncoder {}

impl AmfEncoder {
    pub fn new(
        codec: Codec,
        w: u32,
        h: u32,
        fps: u8,
        kbps: u32,
        gpu: Option<&GpuFrame>,
    ) -> Result<Self> {
        let lib = load_library().map_err(|e| anyhow!(e))?;
        let target: Option<WindowsGpuTarget> = match resolved_windows_target() {
            ResolvedWindowsGpu::Software => bail!("hardware encoding disabled by GPU preference"),
            ResolvedWindowsGpu::Auto => None,
            ResolvedWindowsGpu::Target(t) => {
                if t.vendor_id != AMD_VENDOR_ID {
                    bail!("selected GPU ({}) is not AMD", t.raw_name);
                }
                Some(t)
            }
        };

        if let Some(frame) = gpu
            && let Some((vendor, luid)) = adapter_vendor_and_luid(frame.d3d().device())
            && vendor == AMD_VENDOR_ID
            && target.as_ref().is_none_or(|t| t.luid == luid)
        {
            let converter = D3d11Nv12Converter::new(frame, w, h, fps);
            match converter.and_then(|conv| {
                Self::open_on_device(
                    lib,
                    codec,
                    w,
                    h,
                    fps,
                    kbps,
                    frame.d3d().device().clone(),
                    frame.d3d().context().clone(),
                    AmfInputMode::Gpu(conv),
                    "AMF",
                )
            }) {
                Ok(enc) => return Ok(enc),
                Err(e) => {
                    tracing::warn!(?codec, "AMF zero-copy init failed, trying memory upload: {e:#}");
                }
            }
        }

        let (device, ctx, _vendor, _luid, adapter_name) =
            open_adapter_device(target.as_ref(), Some(AMD_VENDOR_ID))?;
        let uploader = CpuNv12Uploader::new(&device, ctx.clone(), w, h)?;
        Self::open_on_device(
            lib,
            codec,
            w,
            h,
            fps,
            kbps,
            device,
            ctx,
            AmfInputMode::Cpu(uploader),
            &format!("AMF ({adapter_name})"),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn open_on_device(
        lib: &AmfLibrary,
        codec: Codec,
        w: u32,
        h: u32,
        fps: u8,
        kbps: u32,
        device: ID3D11Device,
        ctx: ID3D11DeviceContext,
        input: AmfInputMode,
        label: &str,
    ) -> Result<Self> {
        let comp_id = component_id(codec)?;
        let factory_vtbl = unsafe { &*(*lib.factory).p_vtbl };

        let mut amf_ctx_ptr: *mut AmfContext = std::ptr::null_mut();
        let res = unsafe { (factory_vtbl.create_context)(lib.factory, &mut amf_ctx_ptr) };
        if res != AMF_OK || amf_ctx_ptr.is_null() {
            bail!("AMFFactory::CreateContext failed (result {res})");
        }
        let context = AmfContextGuard(amf_ctx_ptr);

        let res = unsafe {
            ((*(*context.0).p_vtbl).init_dx11)(context.0, device.as_raw(), AMF_DX11_0)
        };
        if res != AMF_OK {
            bail!("AMFContext::InitDX11 failed (result {res})");
        }

        let w_comp = wide_str(comp_id);
        let mut comp_ptr: *mut AmfComponent = std::ptr::null_mut();
        let res = unsafe {
            (factory_vtbl.create_component)(lib.factory, context.0, w_comp.as_ptr(), &mut comp_ptr)
        };
        if res != AMF_OK || comp_ptr.is_null() {
            bail!("AMFFactory::CreateComponent({comp_id}) failed (result {res})");
        }
        let comp = AmfComponentGuard(comp_ptr);

        let fps_u32 = u32::from(fps.max(1));
        let bps = i64::from(kbps.saturating_mul(1000).max(100_000));
        let vbv = (bps / i64::from(fps_u32)).max(64_000);
        let iw = i32::try_from(w).map_err(|_| anyhow!("width too large"))?;
        let ih = i32::try_from(h).map_err(|_| anyhow!("height too large"))?;

        unsafe {
            match codec {
                Codec::H265 => {
                    // Always set Usage first because AMF applies defaults when Usage changes.
                    comp_set_checked(
                        comp.0,
                        "HevcUsage",
                        AmfVariantStruct::from_int64(AMF_VIDEO_ENCODER_HEVC_USAGE_ULTRA_LOW_LATENCY),
                    )?;
                    let _ = comp_set(
                        comp.0,
                        "HevcProfile",
                        AmfVariantStruct::from_int64(AMF_VIDEO_ENCODER_HEVC_PROFILE_MAIN),
                    );
                    let _ = comp_set(
                        comp.0,
                        "HevcTier",
                        AmfVariantStruct::from_int64(AMF_VIDEO_ENCODER_HEVC_TIER_MAIN),
                    );
                    let _ = comp_set(
                        comp.0,
                        "HevcQualityPreset",
                        AmfVariantStruct::from_int64(AMF_VIDEO_ENCODER_HEVC_QUALITY_PRESET_SPEED),
                    );
                    comp_set_checked(comp.0, "HevcFrameSize", AmfVariantStruct::from_size(iw, ih))?;
                    comp_set_checked(
                        comp.0,
                        "HevcFrameRate",
                        AmfVariantStruct::from_rate(fps_u32, 1),
                    )?;
                    if comp_set(
                        comp.0,
                        "HevcRateControlMethod",
                        AmfVariantStruct::from_int64(AMF_VIDEO_ENCODER_HEVC_RC_CBR),
                    ) != AMF_OK
                    {
                        let _ = comp_set(
                            comp.0,
                            "HevcRateControlMethod",
                            AmfVariantStruct::from_int64(
                                AMF_VIDEO_ENCODER_HEVC_RC_LATENCY_CONSTRAINED_VBR,
                            ),
                        );
                    }
                    let _ = comp_set(comp.0, "HevcTargetBitrate", AmfVariantStruct::from_int64(bps));
                    let _ = comp_set(comp.0, "HevcPeakBitrate", AmfVariantStruct::from_int64(bps));
                    let _ = comp_set(comp.0, "HevcVBVBufferSize", AmfVariantStruct::from_int64(vbv));
                    let _ = comp_set(
                        comp.0,
                        "HevcHeaderInsertionMode",
                        AmfVariantStruct::from_int64(
                            AMF_VIDEO_ENCODER_HEVC_HEADER_INSERTION_IDR_ALIGNED,
                        ),
                    );
                    let _ = comp_set(
                        comp.0,
                        "HevcGOPSize",
                        AmfVariantStruct::from_int64(i64::from(fps_u32) * 600),
                    );
                    let _ = comp_set(comp.0, "HevcGOPSPerIDR", AmfVariantStruct::from_int64(1));
                    let _ = comp_set(comp.0, "HevcMaxNumRefFrames", AmfVariantStruct::from_int64(2));
                    let _ = comp_set(comp.0, "LowLatencyInternal", AmfVariantStruct::from_bool(true));
                    let _ = comp_set(
                        comp.0,
                        "HevcInputFullRangeColor",
                        AmfVariantStruct::from_bool(false),
                    );
                    let _ = comp_set(comp.0, "HevcNominalRange", AmfVariantStruct::from_int64(0));
                    let _ = comp_set(
                        comp.0,
                        "HevcInColorProfile",
                        AmfVariantStruct::from_int64(AMF_VIDEO_CONVERTER_COLOR_PROFILE_709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "HevcOutColorProfile",
                        AmfVariantStruct::from_int64(AMF_VIDEO_CONVERTER_COLOR_PROFILE_709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "HevcInColorPrimaries",
                        AmfVariantStruct::from_int64(AMF_COLOR_PRIMARIES_BT709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "HevcOutColorPrimaries",
                        AmfVariantStruct::from_int64(AMF_COLOR_PRIMARIES_BT709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "HevcInColorTransferChar",
                        AmfVariantStruct::from_int64(AMF_COLOR_TRANSFER_CHARACTERISTIC_BT709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "HevcOutColorTransferChar",
                        AmfVariantStruct::from_int64(AMF_COLOR_TRANSFER_CHARACTERISTIC_BT709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "HevcInMatrixCoeff",
                        AmfVariantStruct::from_int64(AMF_COLOR_MATRIX_COEFF_BT_709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "HevcOutMatrixCoeff",
                        AmfVariantStruct::from_int64(AMF_COLOR_MATRIX_COEFF_BT_709),
                    );
                    let _ = comp_set(comp.0, "HevcQueryTimeout", AmfVariantStruct::from_int64(100));
                }
                Codec::H264 => {
                    comp_set_checked(
                        comp.0,
                        "Usage",
                        AmfVariantStruct::from_int64(AMF_VIDEO_ENCODER_USAGE_ULTRA_LOW_LATENCY),
                    )?;
                    let _ = comp_set(
                        comp.0,
                        "Profile",
                        AmfVariantStruct::from_int64(AMF_VIDEO_ENCODER_PROFILE_HIGH),
                    );
                    let _ = comp_set(
                        comp.0,
                        "QualityPreset",
                        AmfVariantStruct::from_int64(AMF_VIDEO_ENCODER_QUALITY_PRESET_SPEED),
                    );
                    comp_set_checked(comp.0, "FrameSize", AmfVariantStruct::from_size(iw, ih))?;
                    comp_set_checked(
                        comp.0,
                        "FrameRate",
                        AmfVariantStruct::from_rate(fps_u32, 1),
                    )?;
                    if comp_set(
                        comp.0,
                        "RateControlMethod",
                        AmfVariantStruct::from_int64(AMF_VIDEO_ENCODER_RC_CBR),
                    ) != AMF_OK
                    {
                        let _ = comp_set(
                            comp.0,
                            "RateControlMethod",
                            AmfVariantStruct::from_int64(
                                AMF_VIDEO_ENCODER_RC_LATENCY_CONSTRAINED_VBR,
                            ),
                        );
                    }
                    let _ = comp_set(comp.0, "TargetBitrate", AmfVariantStruct::from_int64(bps));
                    let _ = comp_set(comp.0, "PeakBitrate", AmfVariantStruct::from_int64(bps));
                    let _ = comp_set(comp.0, "VBVBufferSize", AmfVariantStruct::from_int64(vbv));
                    let _ = comp_set(comp.0, "BPicturesPattern", AmfVariantStruct::from_int64(0));
                    let _ = comp_set(
                        comp.0,
                        "IDRPeriod",
                        AmfVariantStruct::from_int64(i64::from(fps_u32) * 600),
                    );
                    let _ = comp_set(comp.0, "MaxNumRefFrames", AmfVariantStruct::from_int64(2));
                    let _ = comp_set(comp.0, "CABACEnable", AmfVariantStruct::from_int64(1));
                    let _ = comp_set(comp.0, "LowLatencyInternal", AmfVariantStruct::from_bool(true));
                    let _ = comp_set(comp.0, "InputFullRangeColor", AmfVariantStruct::from_bool(false));
                    let _ = comp_set(comp.0, "FullRangeColor", AmfVariantStruct::from_bool(false));
                    let _ = comp_set(
                        comp.0,
                        "InColorProfile",
                        AmfVariantStruct::from_int64(AMF_VIDEO_CONVERTER_COLOR_PROFILE_709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "OutColorProfile",
                        AmfVariantStruct::from_int64(AMF_VIDEO_CONVERTER_COLOR_PROFILE_709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "InColorPrimaries",
                        AmfVariantStruct::from_int64(AMF_COLOR_PRIMARIES_BT709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "OutColorPrimaries",
                        AmfVariantStruct::from_int64(AMF_COLOR_PRIMARIES_BT709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "InColorTransferChar",
                        AmfVariantStruct::from_int64(AMF_COLOR_TRANSFER_CHARACTERISTIC_BT709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "OutColorTransferChar",
                        AmfVariantStruct::from_int64(AMF_COLOR_TRANSFER_CHARACTERISTIC_BT709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "InMatrixCoeff",
                        AmfVariantStruct::from_int64(AMF_COLOR_MATRIX_COEFF_BT_709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "OutMatrixCoeff",
                        AmfVariantStruct::from_int64(AMF_COLOR_MATRIX_COEFF_BT_709),
                    );
                    let _ = comp_set(comp.0, "QueryTimeout", AmfVariantStruct::from_int64(100));
                }
                Codec::AV1 => {
                    comp_set_checked(
                        comp.0,
                        "Av1Usage",
                        AmfVariantStruct::from_int64(AMF_VIDEO_ENCODER_AV1_USAGE_ULTRA_LOW_LATENCY),
                    )?;
                    let _ = comp_set(
                        comp.0,
                        "Av1Profile",
                        AmfVariantStruct::from_int64(AMF_VIDEO_ENCODER_AV1_PROFILE_MAIN),
                    );
                    let _ = comp_set(
                        comp.0,
                        "Av1QualityPreset",
                        AmfVariantStruct::from_int64(AMF_VIDEO_ENCODER_AV1_QUALITY_PRESET_SPEED),
                    );
                    comp_set_checked(comp.0, "Av1FrameSize", AmfVariantStruct::from_size(iw, ih))?;
                    comp_set_checked(
                        comp.0,
                        "Av1FrameRate",
                        AmfVariantStruct::from_rate(fps_u32, 1),
                    )?;
                    if comp_set(
                        comp.0,
                        "Av1RateControlMethod",
                        AmfVariantStruct::from_int64(AMF_VIDEO_ENCODER_AV1_RC_CBR),
                    ) != AMF_OK
                    {
                        let _ = comp_set(
                            comp.0,
                            "Av1RateControlMethod",
                            AmfVariantStruct::from_int64(
                                AMF_VIDEO_ENCODER_AV1_RC_LATENCY_CONSTRAINED_VBR,
                            ),
                        );
                    }
                    let _ = comp_set(comp.0, "Av1TargetBitrate", AmfVariantStruct::from_int64(bps));
                    let _ = comp_set(comp.0, "Av1PeakBitrate", AmfVariantStruct::from_int64(bps));
                    let _ = comp_set(comp.0, "Av1VBVBufferSize", AmfVariantStruct::from_int64(vbv));
                    let _ = comp_set(
                        comp.0,
                        "Av1AlignmentMode",
                        AmfVariantStruct::from_int64(
                            AMF_VIDEO_ENCODER_AV1_ALIGNMENT_MODE_NO_RESTRICTIONS,
                        ),
                    );
                    let _ = comp_set(comp.0, "Av1GOPSize", AmfVariantStruct::from_int64(0));
                    let _ = comp_set(
                        comp.0,
                        "Av1HeaderInsertionMode",
                        AmfVariantStruct::from_int64(
                            AMF_VIDEO_ENCODER_AV1_HEADER_INSERTION_KEY_FRAME_ALIGNED,
                        ),
                    );
                    let _ = comp_set(
                        comp.0,
                        "Av1EncodingLatencyMode",
                        AmfVariantStruct::from_int64(3),
                    );
                    let _ = comp_set(comp.0, "Av1BPicturesPattern", AmfVariantStruct::from_int64(0));
                    let _ = comp_set(
                        comp.0,
                        "Av1InputFullRangeColor",
                        AmfVariantStruct::from_bool(false),
                    );
                    let _ = comp_set(comp.0, "Av1NominalRange", AmfVariantStruct::from_bool(false));
                    let _ = comp_set(
                        comp.0,
                        "Av1InputColorProfile",
                        AmfVariantStruct::from_int64(AMF_VIDEO_CONVERTER_COLOR_PROFILE_709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "Av1OutputColorProfile",
                        AmfVariantStruct::from_int64(AMF_VIDEO_CONVERTER_COLOR_PROFILE_709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "Av1InputColorPrimaries",
                        AmfVariantStruct::from_int64(AMF_COLOR_PRIMARIES_BT709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "Av1OutputColorPrimaries",
                        AmfVariantStruct::from_int64(AMF_COLOR_PRIMARIES_BT709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "Av1InputColorTransferChar",
                        AmfVariantStruct::from_int64(AMF_COLOR_TRANSFER_CHARACTERISTIC_BT709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "Av1OutputColorTransferChar",
                        AmfVariantStruct::from_int64(AMF_COLOR_TRANSFER_CHARACTERISTIC_BT709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "Av1InMatrixCoeff",
                        AmfVariantStruct::from_int64(AMF_COLOR_MATRIX_COEFF_BT_709),
                    );
                    let _ = comp_set(
                        comp.0,
                        "Av1OutMatrixCoeff",
                        AmfVariantStruct::from_int64(AMF_COLOR_MATRIX_COEFF_BT_709),
                    );
                    let _ = comp_set(comp.0, "Av1QueryTimeout", AmfVariantStruct::from_int64(100));
                }
                Codec::AV1High | Codec::Riv | Codec::Unknown(_) => unreachable!(),
            }
        }

        let res = unsafe { ((*(*comp.0).p_vtbl).init)(comp.0, AMF_SURFACE_NV12, iw, ih) };
        if res != AMF_OK {
            bail!("AMFComponent::Init({codec:?}, {iw}x{ih}) failed (result {res})");
        }

        tracing::info!(version = format_args!("0x{:x}", lib.version), encoder = %label, ?codec, "AMD AMF hardware encoder initialized");

        Ok(Self {
            comp,
            context,
            input,
            _ctx: ctx,
            _device: device,
            info: EncoderInfo {
                codec,
                name: label.to_string(),
                hardware: true,
                width: w,
                height: h,
                stream: 0,
            },
            seq_header: Vec::new(),
            kbps,
            fps,
            frame_idx: 0,
        })
    }

    fn encode_texture(&mut self, tex: &ID3D11Texture2D, force_key: bool) -> Result<Option<EncodedFrame>> {
        let ctx_vtbl = unsafe { &*(*self.context.0).p_vtbl };
        let mut surf_ptr: *mut AmfSurface = std::ptr::null_mut();
        let res = unsafe {
            (ctx_vtbl.create_surface_from_dx11_native)(
                self.context.0,
                tex.as_raw(),
                &mut surf_ptr,
                std::ptr::null_mut(),
            )
        };
        if res != AMF_OK || surf_ptr.is_null() {
            bail!("AMF CreateSurfaceFromDX11Native failed (result {res})");
        }
        let surf = AmfSurfaceGuard(surf_ptr);

        let is_key_req = force_key || self.frame_idx == 0;
        self.frame_idx = self.frame_idx.wrapping_add(1);

        if is_key_req {
            unsafe {
                match self.info.codec {
                    Codec::H265 => {
                        let _ = surf_set(
                            surf.0,
                            "HevcForcePictureType",
                            AmfVariantStruct::from_int64(AMF_VIDEO_ENCODER_HEVC_PICTURE_TYPE_IDR),
                        );
                        let _ = surf_set(
                            surf.0,
                            "HevcInsertHeader",
                            AmfVariantStruct::from_bool(true),
                        );
                    }
                    Codec::H264 => {
                        let _ = surf_set(
                            surf.0,
                            "ForcePictureType",
                            AmfVariantStruct::from_int64(AMF_VIDEO_ENCODER_PICTURE_TYPE_IDR),
                        );
                        let _ = surf_set(surf.0, "InsertSPS", AmfVariantStruct::from_bool(true));
                        let _ = surf_set(surf.0, "InsertPPS", AmfVariantStruct::from_bool(true));
                    }
                    Codec::AV1 => {
                        let _ = surf_set(
                            surf.0,
                            "Av1ForceFrameType",
                            AmfVariantStruct::from_int64(AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE_KEY),
                        );
                        let _ = surf_set(
                            surf.0,
                            "Av1ForceInsertSequenceHeader",
                            AmfVariantStruct::from_bool(true),
                        );
                    }
                    Codec::AV1High | Codec::Riv | Codec::Unknown(_) => {}
                }
            }
        }

        let comp_vtbl = unsafe { &*(*self.comp.0).p_vtbl };
        let submit_res = unsafe { (comp_vtbl.submit_input)(self.comp.0, surf.0 as *mut AmfData) };
        let mut need_more = submit_res == AMF_NEED_MORE_INPUT;
        if submit_res == AMF_INPUT_FULL {
            let _ = self.poll_output(Duration::from_millis(50));
            let retry_res =
                unsafe { (comp_vtbl.submit_input)(self.comp.0, surf.0 as *mut AmfData) };
            need_more = retry_res == AMF_NEED_MORE_INPUT;
            if retry_res != AMF_OK && !need_more {
                bail!("AMF SubmitInput failed after retry (result {retry_res})");
            }
        } else if submit_res != AMF_OK && !need_more {
            bail!("AMF SubmitInput failed (result {submit_res})");
        }
        drop(surf);

        if need_more {
            return Ok(None);
        }

        self.poll_output(Duration::from_millis(1_500))
    }

    fn poll_output(&mut self, timeout: Duration) -> Result<Option<EncodedFrame>> {
        let comp_vtbl = unsafe { &*(*self.comp.0).p_vtbl };
        let deadline = Instant::now() + timeout;
        loop {
            let mut data_ptr: *mut AmfData = std::ptr::null_mut();
            let res = unsafe { (comp_vtbl.query_output)(self.comp.0, &mut data_ptr) };
            if res == AMF_REPEAT {
                if Instant::now() > deadline {
                    bail!("AMF QueryOutput timed out");
                }
                std::thread::sleep(Duration::from_micros(250));
                continue;
            }
            if res == AMF_EOF {
                return Ok(None);
            }
            if res != AMF_OK {
                bail!("AMF QueryOutput failed (result {res})");
            }
            if data_ptr.is_null() {
                return Ok(None);
            }
            let data = AmfDataGuard(data_ptr);
            let mut buf_void: *mut c_void = std::ptr::null_mut();
            let qi_res = unsafe {
                ((*(*data.0).p_vtbl).query_interface)(data.0, &IID_AMF_BUFFER, &mut buf_void)
            };
            if qi_res != AMF_OK || buf_void.is_null() {
                bail!("AMFData::QueryInterface(AMFBuffer) failed (result {qi_res})");
            }
            let buf = AmfBufferGuard(buf_void as *mut AmfBuffer);
            let buf_vtbl = unsafe { &*(*buf.0).p_vtbl };
            let sz = unsafe { (buf_vtbl.get_size)(buf.0) };
            let native = unsafe { (buf_vtbl.get_native)(buf.0) };
            let mut payload = if sz > 0 && !native.is_null() {
                unsafe { std::slice::from_raw_parts(native as *const u8, sz) }.to_vec()
            } else {
                Vec::new()
            };

            let codec = self.info.codec;
            let prop_key = match codec {
                Codec::H265 => "HevcOutputDataType",
                Codec::H264 => "OutputDataType",
                Codec::AV1 => "Av1OutputFrameType",
                Codec::AV1High | Codec::Riv | Codec::Unknown(_) => "",
            };
            let prop_is_idr = if !prop_key.is_empty() {
                unsafe { data_get_i64(data.0, prop_key) == Some(0) }
            } else {
                false
            };

            if codec == Codec::AV1 {
                payload = ensure_av1_temporal_delimiter(payload);
            }
            if matches!(codec, Codec::H264 | Codec::H265)
                && self.seq_header.is_empty()
                && let Some(ps) = extract_parameter_sets(codec, &payload)
            {
                self.seq_header = ps;
            }

            let nal_is_key = match codec {
                Codec::H264 => annexb_nal_types(&payload, false).any(|t| t == 5),
                Codec::H265 => annexb_nal_types(&payload, true).any(|t| (16..=21).contains(&t)),
                Codec::AV1 => is_sync_keyframe_with_headers(Codec::AV1, &payload),
                Codec::AV1High | Codec::Riv | Codec::Unknown(_) => false,
            };
            let key = prop_is_idr || nal_is_key;

            if key
                && !self.seq_header.is_empty()
                && matches!(codec, Codec::H264 | Codec::H265)
                && !is_sync_keyframe_with_headers(codec, &payload)
            {
                let mut combined = Vec::with_capacity(self.seq_header.len() + payload.len());
                combined.extend_from_slice(&self.seq_header);
                combined.extend_from_slice(&payload);
                payload = combined;
            }

            return Ok(Some(EncodedFrame {
                data: payload,
                key,
                ltr: None,
            }));
        }
    }
}

impl VideoEncoder for AmfEncoder {
    fn info(&self) -> &EncoderInfo {
        &self.info
    }

    fn set_bitrate(&mut self, kbps: u32) {
        if kbps == self.kbps {
            return;
        }
        self.kbps = kbps;
        let fps_u32 = i64::from(self.fps.max(1));
        let bps = i64::from(kbps.saturating_mul(1000).max(100_000));
        let vbv = (bps / fps_u32).max(64_000);
        let comp = self.comp.0;
        unsafe {
            match self.info.codec {
                Codec::H265 => {
                    let _ = comp_set(comp, "HevcTargetBitrate", AmfVariantStruct::from_int64(bps));
                    let _ = comp_set(comp, "HevcPeakBitrate", AmfVariantStruct::from_int64(bps));
                    let _ = comp_set(comp, "HevcVBVBufferSize", AmfVariantStruct::from_int64(vbv));
                }
                Codec::H264 => {
                    let _ = comp_set(comp, "TargetBitrate", AmfVariantStruct::from_int64(bps));
                    let _ = comp_set(comp, "PeakBitrate", AmfVariantStruct::from_int64(bps));
                    let _ = comp_set(comp, "VBVBufferSize", AmfVariantStruct::from_int64(vbv));
                }
                Codec::AV1 => {
                    let _ = comp_set(comp, "Av1TargetBitrate", AmfVariantStruct::from_int64(bps));
                    let _ = comp_set(comp, "Av1PeakBitrate", AmfVariantStruct::from_int64(bps));
                    let _ = comp_set(comp, "Av1VBVBufferSize", AmfVariantStruct::from_int64(vbv));
                }
                Codec::AV1High | Codec::Riv | Codec::Unknown(_) => {}
            }
        }
    }

    fn encode(&mut self, bgra: &[u8], force_key: bool) -> Result<Option<EncodedFrame>> {
        let tex = match &self.input {
            AmfInputMode::Cpu(uploader) => uploader.upload(bgra)?.clone(),
            AmfInputMode::Gpu(_) => bail!("this AMF encoder takes textures on the GPU"),
        };
        self.encode_texture(&tex, force_key)
    }

    fn takes_gpu(&self) -> bool {
        matches!(self.input, AmfInputMode::Gpu(_))
    }

    fn encode_gpu(&mut self, frame: &GpuFrame, force_key: bool) -> Result<Option<EncodedFrame>> {
        let tex = match &mut self.input {
            AmfInputMode::Gpu(converter) => converter.convert(frame)?.1,
            AmfInputMode::Cpu(_) => bail!("this AMF encoder takes frames in memory"),
        };
        self.encode_texture(&tex, force_key)
    }
}

pub(crate) fn probe_in_process(
    codec: Codec,
    target_luid: Option<u64>,
    target_vendor: Option<u32>,
) -> Result<String> {
    if let Some(v) = target_vendor
        && v != AMD_VENDOR_ID
    {
        bail!("selected GPU vendor 0x{v:04x} is not AMD");
    }
    let lib = load_library().map_err(|e| anyhow!(e))?;
    let _ = component_id(codec)?;
    let target = target_luid.map(|luid| WindowsGpuTarget {
        id: String::new(),
        luid,
        vendor_id: AMD_VENDOR_ID,
        raw_name: String::new(),
    });
    let (device, ctx, _vendor, _luid, adapter_name) =
        open_adapter_device(target.as_ref(), Some(AMD_VENDOR_ID))?;
    let (w, h) = (640u32, 360u32);
    let uploader = CpuNv12Uploader::new(&device, ctx.clone(), w, h)?;
    let mut enc = AmfEncoder::open_on_device(
        lib,
        codec,
        w,
        h,
        30,
        2000,
        device,
        ctx,
        AmfInputMode::Cpu(uploader),
        &format!("AMF ({adapter_name})"),
    )?;
    let bgra = vec![0x40u8; (w * h * 4) as usize];
    let frame = enc
        .encode(&bgra, true)?
        .ok_or_else(|| anyhow!("AMF probe returned no frame"))?;
    if !is_sync_keyframe_with_headers(codec, &frame.data) {
        bail!("AMF probe did not produce a valid {codec:?} keyframe with sequence headers");
    }
    Ok(format!("AMF ({adapter_name})"))
}
