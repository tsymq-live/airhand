use std::ffi::{CStr, c_void};
use std::sync::OnceLock;

use airhand_link::hw_abi::nvenc::*;
use airhand_proto::session::{Codec, EncoderInfo};
use anyhow::{Context, Result, anyhow, bail};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW, LoadLibraryW,
};
use windows::core::{Interface, s, w};

use super::d3d11::{
    CpuNv12Uploader, D3d11Nv12Converter, adapter_vendor_and_luid, open_adapter_device,
};
use super::{EncodedFrame, VideoEncoder, annexb_nal_types, is_sync_keyframe_with_headers};
use crate::host::capture::GpuFrame;
use crate::host::gpu::{ResolvedWindowsGpu, WindowsGpuTarget, resolved_windows_target};

const NVIDIA_VENDOR_ID: u32 = 0x10de;
const MIN_NVENC_MAX_API_VER: u32 = (11 << 4) | 1; // 11.1

type GetMaxSupportedVersionFn = unsafe extern "system" fn(version: *mut u32) -> u32;
type CreateInstanceFn =
    unsafe extern "system" fn(function_list: *mut NvEncodeApiFunctionList) -> u32;

struct NvencLibrary {
    _module: HMODULE,
    fns: NvEncodeApiFunctionList,
}

// Function pointers in NvEncodeApiFunctionList point into the pinned system DLL for process lifetime.
unsafe impl Send for NvencLibrary {}
unsafe impl Sync for NvencLibrary {}

fn load_library() -> Result<&'static NvencLibrary, String> {
    static LIB: OnceLock<Result<NvencLibrary, String>> = OnceLock::new();
    LIB.get_or_init(|| unsafe {
        let module = LoadLibraryExW(w!("nvEncodeAPI64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
            .or_else(|_| LoadLibraryW(w!("nvEncodeAPI64.dll")))
            .map_err(|e| format!("nvEncodeAPI64.dll unavailable: {e}"))?;

        let Some(get_max_sym) = GetProcAddress(module, s!("NvEncodeAPIGetMaxSupportedVersion"))
        else {
            return Err("missing NvEncodeAPIGetMaxSupportedVersion in nvEncodeAPI64.dll".into());
        };
        let get_max: GetMaxSupportedVersionFn = std::mem::transmute(get_max_sym);
        let mut max_ver = 0u32;
        let st = get_max(&mut max_ver);
        if st != NV_ENC_SUCCESS {
            return Err(format!("NvEncodeAPIGetMaxSupportedVersion failed: status {st}"));
        }
        if max_ver < MIN_NVENC_MAX_API_VER {
            return Err(format!(
                "NVIDIA driver NVENC max version 0x{max_ver:x} < 11.1 (0x{MIN_NVENC_MAX_API_VER:x})"
            ));
        }

        let Some(create_sym) = GetProcAddress(module, s!("NvEncodeAPICreateInstance")) else {
            return Err("missing NvEncodeAPICreateInstance in nvEncodeAPI64.dll".into());
        };
        let create_inst: CreateInstanceFn = std::mem::transmute(create_sym);
        let mut fns = NvEncodeApiFunctionList::default();
        let st = create_inst(&mut fns);
        if st != NV_ENC_SUCCESS {
            return Err(format!("NvEncodeAPICreateInstance failed: status {st}"));
        }
        Ok(NvencLibrary {
            _module: module,
            fns,
        })
    })
    .as_ref()
    .map_err(Clone::clone)
}

pub fn dll_available() -> bool {
    load_library().is_ok()
}

fn codec_guid(codec: Codec) -> Result<Guid> {
    match codec {
        Codec::H264 => Ok(NV_ENC_CODEC_H264_GUID),
        Codec::H265 => Ok(NV_ENC_CODEC_HEVC_GUID),
        Codec::AV1 | Codec::AV1High | Codec::Riv | Codec::Unknown(_) => bail!("NVENC 11.1 does not support {codec:?}"),
    }
}

fn nv_err(lib: &NvencLibrary, encoder: *mut c_void, op: &str, status: u32) -> anyhow::Error {
    let detail = if !encoder.is_null()
        && let Some(get_err) = lib.fns.nv_enc_get_last_error_string
    {
        let p = unsafe { get_err(encoder) };
        if !p.is_null() {
            unsafe { CStr::from_ptr(p) }
                .to_string_lossy()
                .trim()
                .to_string()
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    if detail.is_empty() {
        anyhow!("{op} failed (NVENC status {status})")
    } else {
        anyhow!("{op} failed (NVENC status {status}: {detail})")
    }
}

struct RegisteredInput {
    reg_ptr: *mut c_void,
    _tex: ID3D11Texture2D,
}

enum InputMode {
    Uninit,
    Gpu {
        converter: D3d11Nv12Converter,
        slots: Vec<RegisteredInput>,
    },
    Cpu {
        uploader: CpuNv12Uploader,
        slot: RegisteredInput,
    },
}

pub struct NvencEncoder {
    lib: &'static NvencLibrary,
    encoder: *mut c_void,
    _device: ID3D11Device,
    _ctx: ID3D11DeviceContext,
    codec_guid: Guid,
    preset_guid: Guid,
    cfg: NvEncConfig,
    init_params: NvEncInitializeParams,
    bs_buf: *mut c_void,
    input: InputMode,
    info: EncoderInfo,
    kbps: u32,
    fps: u8,
    frame_idx: u32,
}

// NvencEncoder is exclusively driven by one host encode thread and holds thread-safe D3D11 handles.
unsafe impl Send for NvencEncoder {}

impl NvencEncoder {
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
                if t.vendor_id != NVIDIA_VENDOR_ID {
                    bail!("selected GPU ({}) is not NVIDIA", t.raw_name);
                }
                Some(t)
            }
        };

        // Zero-copy on capture device when capture runs on the selected NVIDIA adapter.
        if let Some(frame) = gpu
            && let Some((vendor, luid)) = adapter_vendor_and_luid(frame.d3d().device())
            && vendor == NVIDIA_VENDOR_ID
            && target.as_ref().is_none_or(|t| t.luid == luid)
        {
            match Self::open_zero_copy(lib, codec, w, h, fps, kbps, frame) {
                Ok(enc) => return Ok(enc),
                Err(e) => {
                    tracing::warn!(?codec, "NVENC zero-copy init failed, trying memory upload: {e:#}");
                }
            }
        }

        let (device, ctx, _vendor, _luid, adapter_name) =
            open_adapter_device(target.as_ref(), Some(NVIDIA_VENDOR_ID))?;
        Self::open_cpu_upload(lib, codec, w, h, fps, kbps, device, ctx, &adapter_name)
    }

    fn open_zero_copy(
        lib: &'static NvencLibrary,
        codec: Codec,
        w: u32,
        h: u32,
        fps: u8,
        kbps: u32,
        frame: &GpuFrame,
    ) -> Result<Self> {
        let dev = frame.d3d().device().clone();
        let ctx = frame.d3d().context().clone();
        let mut core = Self::open_core(lib, codec, w, h, fps, kbps, dev.clone(), ctx.clone(), "NVENC")?;
        let converter = D3d11Nv12Converter::new(frame, w, h, fps)?;
        let mut slots = Vec::new();
        for tex in converter.targets() {
            let reg_ptr = register_dx11_texture(lib, core.encoder, tex, w, h)?;
            slots.push(RegisteredInput {
                reg_ptr,
                _tex: tex.clone(),
            });
        }
        core.input = InputMode::Gpu { converter, slots };
        Ok(core)
    }

    #[allow(clippy::too_many_arguments)]
    fn open_cpu_upload(
        lib: &'static NvencLibrary,
        codec: Codec,
        w: u32,
        h: u32,
        fps: u8,
        kbps: u32,
        device: ID3D11Device,
        ctx: ID3D11DeviceContext,
        adapter_name: &str,
    ) -> Result<Self> {
        let mut core = Self::open_core(
            lib,
            codec,
            w,
            h,
            fps,
            kbps,
            device.clone(),
            ctx.clone(),
            &format!("NVENC ({adapter_name})"),
        )?;
        let uploader = CpuNv12Uploader::new(&device, ctx, w, h)?;
        let reg_ptr = register_dx11_texture(lib, core.encoder, uploader.texture(), w, h)?;
        let tex_clone = uploader.texture().clone();
        core.input = InputMode::Cpu {
            uploader,
            slot: RegisteredInput {
                reg_ptr,
                _tex: tex_clone,
            },
        };
        Ok(core)
    }

    #[allow(clippy::too_many_arguments)]
    fn open_core(
        lib: &'static NvencLibrary,
        codec: Codec,
        w: u32,
        h: u32,
        fps: u8,
        kbps: u32,
        device: ID3D11Device,
        ctx: ID3D11DeviceContext,
        label: &str,
    ) -> Result<Self> {
        let encode_guid = codec_guid(codec)?;
        let open_ex = lib
            .fns
            .nv_enc_open_encode_session_ex
            .ok_or_else(|| anyhow!("missing nvEncOpenEncodeSessionEx"))?;
        let mut sess_params = NvEncOpenEncodeSessionExParams {
            version: NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER,
            device_type: NV_ENC_DEVICE_TYPE_DIRECTX,
            device: device.as_raw(),
            api_version: NVENCAPI_VERSION,
            ..Default::default()
        };
        let mut encoder: *mut c_void = std::ptr::null_mut();
        let st = unsafe { open_ex(&mut sess_params, &mut encoder) };
        if st != NV_ENC_SUCCESS || encoder.is_null() {
            bail!("nvEncOpenEncodeSessionEx failed (status {st})");
        }

        // Guard ensures encoder session is destroyed on any initialization error before Self takes ownership.
        struct SessionCleanup {
            lib: &'static NvencLibrary,
            encoder: *mut c_void,
            bs_buf: *mut c_void,
            armed: bool,
        }
        impl Drop for SessionCleanup {
            fn drop(&mut self) {
                if !self.armed {
                    return;
                }
                if !self.bs_buf.is_null()
                    && let Some(f) = self.lib.fns.nv_enc_destroy_bitstream_buffer
                {
                    unsafe {
                        let _ = f(self.encoder, self.bs_buf);
                    }
                }
                if !self.encoder.is_null()
                    && let Some(f) = self.lib.fns.nv_enc_destroy_encoder
                {
                    unsafe {
                        let _ = f(self.encoder);
                    }
                }
            }
        }
        let mut guard = SessionCleanup {
            lib,
            encoder,
            bs_buf: std::ptr::null_mut(),
            armed: true,
        };

        // Verify codec GUID support on this GPU.
        let get_cnt = lib
            .fns
            .nv_enc_get_encode_guid_count
            .ok_or_else(|| anyhow!("missing nvEncGetEncodeGUIDCount"))?;
        let get_guids = lib
            .fns
            .nv_enc_get_encode_guids
            .ok_or_else(|| anyhow!("missing nvEncGetEncodeGUIDs"))?;
        let mut guid_cnt = 0u32;
        let st = unsafe { get_cnt(encoder, &mut guid_cnt) };
        if st != NV_ENC_SUCCESS {
            return Err(nv_err(lib, encoder, "nvEncGetEncodeGUIDCount", st));
        }
        let mut guids = vec![Guid::default(); guid_cnt as usize];
        let mut written_cnt = 0u32;
        let st = unsafe { get_guids(encoder, guids.as_mut_ptr(), guid_cnt, &mut written_cnt) };
        if st != NV_ENC_SUCCESS {
            return Err(nv_err(lib, encoder, "nvEncGetEncodeGUIDs", st));
        }
        if !guids[..written_cnt as usize].contains(&encode_guid) {
            bail!("GPU does not advertise NVENC {codec:?} support");
        }

        // Fetch low-latency preset config (P3 -> P2 -> P1 fallback).
        let get_preset = lib
            .fns
            .nv_enc_get_encode_preset_config_ex
            .ok_or_else(|| anyhow!("missing nvEncGetEncodePresetConfigEx"))?;
        let mut preset_guid = NV_ENC_PRESET_P3_GUID;
        let mut preset_cfg = NvEncPresetConfig {
            version: NV_ENC_PRESET_CONFIG_VER,
            preset_cfg: NvEncConfig {
                version: NV_ENC_CONFIG_VER,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut last_preset_st = NV_ENC_ERR_INVALID_PARAM;
        for candidate in [
            NV_ENC_PRESET_P3_GUID,
            NV_ENC_PRESET_P2_GUID,
            NV_ENC_PRESET_P1_GUID,
        ] {
            preset_cfg = NvEncPresetConfig {
                version: NV_ENC_PRESET_CONFIG_VER,
                preset_cfg: NvEncConfig {
                    version: NV_ENC_CONFIG_VER,
                    ..Default::default()
                },
                ..Default::default()
            };
            let st = unsafe {
                get_preset(
                    encoder,
                    encode_guid,
                    candidate,
                    NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY,
                    &mut preset_cfg,
                )
            };
            if st == NV_ENC_SUCCESS {
                preset_guid = candidate;
                last_preset_st = NV_ENC_SUCCESS;
                break;
            }
            last_preset_st = st;
        }
        if last_preset_st != NV_ENC_SUCCESS {
            return Err(nv_err(
                lib,
                encoder,
                "nvEncGetEncodePresetConfigEx",
                last_preset_st,
            ));
        }

        let mut cfg = preset_cfg.preset_cfg;
        cfg.version = NV_ENC_CONFIG_VER;
        cfg.gop_length = NVENC_INFINITE_GOPLENGTH;
        cfg.frame_interval_p = 1;
        cfg.frame_field_mode = NV_ENC_PARAMS_FRAME_FIELD_MODE_FRAME;
        cfg.mv_precision = NV_ENC_MV_PRECISION_DEFAULT;

        let fps_u32 = u32::from(fps.max(1));
        let bps = kbps.saturating_mul(1000).max(100_000);
        let vbv = (bps / fps_u32).max(64_000);

        cfg.rc_params.rate_control_mode = NV_ENC_PARAMS_RC_CBR;
        cfg.rc_params.multi_pass = NV_ENC_MULTI_PASS_DISABLED;
        cfg.rc_params.average_bit_rate = bps;
        cfg.rc_params.max_bit_rate = bps;
        cfg.rc_params.vbv_buffer_size = vbv;
        cfg.rc_params.vbv_initial_delay = vbv;
        cfg.rc_params.flags |= 1 << 9; // zeroReorderDelay
        cfg.rc_params.low_delay_key_frame_scale = 1;

        match codec {
            Codec::H265 => {
                cfg.profile_guid = NV_ENC_HEVC_PROFILE_MAIN_GUID;
                unsafe {
                    let hevc = &mut cfg.encode_codec_config.hevc;
                    hevc.idr_period = NVENC_INFINITE_GOPLENGTH;
                    // clear disableSPSPPS(6), chromaFormatIDC(9..=10), pixelBitDepthMinus8(11..=13);
                    // set repeatSPSPPS(7), chromaFormatIDC=1.
                    hevc.flags = (hevc.flags & !(1 << 6) & !(0b11 << 9) & !(0b111 << 11))
                        | (1 << 7)
                        | (1 << 9);
                    hevc.hevc_vui_parameters.video_signal_type_present_flag = 1;
                    hevc.hevc_vui_parameters.video_full_range_flag = 0;
                    hevc.hevc_vui_parameters.colour_description_present_flag = 1;
                    hevc.hevc_vui_parameters.colour_primaries = 1;
                    hevc.hevc_vui_parameters.transfer_characteristics = 1;
                    hevc.hevc_vui_parameters.colour_matrix = 1;
                }
            }
            Codec::H264 => {
                cfg.profile_guid = NV_ENC_H264_PROFILE_HIGH_GUID;
                unsafe {
                    let h264 = &mut cfg.encode_codec_config.h264;
                    h264.idr_period = NVENC_INFINITE_GOPLENGTH;
                    // clear disableSPSPPS(7), set repeatSPSPPS(12)
                    h264.flags = (h264.flags & !(1 << 7)) | (1 << 12);
                    h264.chroma_format_idc = 1;
                    h264.h264_vui_parameters.video_signal_type_present_flag = 1;
                    h264.h264_vui_parameters.video_full_range_flag = 0;
                    h264.h264_vui_parameters.colour_description_present_flag = 1;
                    h264.h264_vui_parameters.colour_primaries = 1;
                    h264.h264_vui_parameters.transfer_characteristics = 1;
                    h264.h264_vui_parameters.colour_matrix = 1;
                }
            }
            Codec::AV1 | Codec::AV1High | Codec::Riv | Codec::Unknown(_) => unreachable!(),
        }

        let mut init_params = NvEncInitializeParams {
            version: NV_ENC_INITIALIZE_PARAMS_VER,
            encode_guid,
            preset_guid,
            encode_width: w,
            encode_height: h,
            dar_width: w,
            dar_height: h,
            frame_rate_num: fps_u32,
            frame_rate_den: 1,
            enable_encode_async: 0,
            enable_ptd: 1,
            encode_config: &mut cfg,
            max_encode_width: w,
            max_encode_height: h,
            tuning_info: NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY,
            buffer_format: NV_ENC_BUFFER_FORMAT_NV12,
            ..Default::default()
        };

        let init_fn = lib
            .fns
            .nv_enc_initialize_encoder
            .ok_or_else(|| anyhow!("missing nvEncInitializeEncoder"))?;
        let st = unsafe { init_fn(encoder, &mut init_params) };
        if st != NV_ENC_SUCCESS {
            return Err(nv_err(lib, encoder, "nvEncInitializeEncoder", st));
        }

        let create_bs = lib
            .fns
            .nv_enc_create_bitstream_buffer
            .ok_or_else(|| anyhow!("missing nvEncCreateBitstreamBuffer"))?;
        let mut bs_params = NvEncCreateBitstreamBuffer {
            version: NV_ENC_CREATE_BITSTREAM_BUFFER_VER,
            ..Default::default()
        };
        let st = unsafe { create_bs(encoder, &mut bs_params) };
        if st != NV_ENC_SUCCESS || bs_params.bitstream_buffer.is_null() {
            return Err(nv_err(lib, encoder, "nvEncCreateBitstreamBuffer", st));
        }
        guard.bs_buf = bs_params.bitstream_buffer;

        // Clear pointer to stack `cfg` before storing; reconfigure refreshes it to `&mut self.cfg`.
        init_params.encode_config = std::ptr::null_mut();
        guard.armed = false;

        Ok(Self {
            lib,
            encoder,
            _device: device,
            _ctx: ctx,
            codec_guid: encode_guid,
            preset_guid,
            cfg,
            init_params,
            bs_buf: bs_params.bitstream_buffer,
            input: InputMode::Uninit,
            info: EncoderInfo {
                codec,
                name: label.to_string(),
                hardware: true,
                width: w,
                height: h,
                stream: 0,
            },
            kbps,
            fps,
            frame_idx: 0,
        })
    }

    fn encode_registered(&mut self, reg_ptr: *mut c_void, force_key: bool) -> Result<EncodedFrame> {
        let map_fn = self
            .lib
            .fns
            .nv_enc_map_input_resource
            .ok_or_else(|| anyhow!("missing nvEncMapInputResource"))?;
        let unmap_fn = self
            .lib
            .fns
            .nv_enc_unmap_input_resource
            .ok_or_else(|| anyhow!("missing nvEncUnmapInputResource"))?;
        let encode_fn = self
            .lib
            .fns
            .nv_enc_encode_picture
            .ok_or_else(|| anyhow!("missing nvEncEncodePicture"))?;
        let lock_fn = self
            .lib
            .fns
            .nv_enc_lock_bitstream
            .ok_or_else(|| anyhow!("missing nvEncLockBitstream"))?;
        let unlock_fn = self
            .lib
            .fns
            .nv_enc_unlock_bitstream
            .ok_or_else(|| anyhow!("missing nvEncUnlockBitstream"))?;

        let mut map = NvEncMapInputResource {
            version: NV_ENC_MAP_INPUT_RESOURCE_VER,
            registered_resource: reg_ptr,
            ..Default::default()
        };
        let st = unsafe { map_fn(self.encoder, &mut map) };
        if st != NV_ENC_SUCCESS || map.mapped_resource.is_null() {
            return Err(nv_err(self.lib, self.encoder, "nvEncMapInputResource", st));
        }

        struct MappedGuard {
            encoder: *mut c_void,
            mapped: *mut c_void,
            unmap_fn: unsafe extern "system" fn(*mut c_void, *mut c_void) -> u32,
        }
        impl Drop for MappedGuard {
            fn drop(&mut self) {
                unsafe {
                    let _ = (self.unmap_fn)(self.encoder, self.mapped);
                }
            }
        }
        let _mapped_guard = MappedGuard {
            encoder: self.encoder,
            mapped: map.mapped_resource,
            unmap_fn,
        };

        let is_key_req = force_key || self.frame_idx == 0;
        let idx = self.frame_idx;
        self.frame_idx = self.frame_idx.wrapping_add(1);

        let mut pic = NvEncPicParams {
            version: NV_ENC_PIC_PARAMS_VER,
            input_width: self.info.width,
            input_height: self.info.height,
            input_pitch: self.info.width,
            encode_pic_flags: if is_key_req {
                NV_ENC_PIC_FLAG_FORCEIDR | NV_ENC_PIC_FLAG_OUTPUT_SPSPPS
            } else {
                0
            },
            frame_idx: idx,
            input_time_stamp: u64::from(idx),
            input_duration: 1,
            input_buffer: map.mapped_resource,
            output_bitstream: self.bs_buf,
            buffer_fmt: map.mapped_buffer_fmt,
            picture_struct: NV_ENC_PIC_STRUCT_FRAME,
            ..Default::default()
        };

        let st = unsafe { encode_fn(self.encoder, &mut pic) };
        if st != NV_ENC_SUCCESS {
            return Err(nv_err(self.lib, self.encoder, "nvEncEncodePicture", st));
        }

        let mut lock = NvEncLockBitstream {
            version: NV_ENC_LOCK_BITSTREAM_VER,
            output_bitstream: self.bs_buf,
            ..Default::default()
        };
        let st = unsafe { lock_fn(self.encoder, &mut lock) };
        if st != NV_ENC_SUCCESS {
            return Err(nv_err(self.lib, self.encoder, "nvEncLockBitstream", st));
        }

        let data = if lock.bitstream_size_in_bytes > 0 && !lock.bitstream_buffer_ptr.is_null() {
            unsafe {
                std::slice::from_raw_parts(
                    lock.bitstream_buffer_ptr as *const u8,
                    lock.bitstream_size_in_bytes as usize,
                )
            }
            .to_vec()
        } else {
            Vec::new()
        };
        let pic_type = lock.picture_type;
        let unlock_st = unsafe { unlock_fn(self.encoder, self.bs_buf) };
        if unlock_st != NV_ENC_SUCCESS {
            return Err(nv_err(
                self.lib,
                self.encoder,
                "nvEncUnlockBitstream",
                unlock_st,
            ));
        }

        let hevc = self.info.codec == Codec::H265;
        let key = matches!(pic_type, NV_ENC_PIC_TYPE_IDR | NV_ENC_PIC_TYPE_I)
            || annexb_nal_types(&data, hevc).any(|t| {
                if hevc {
                    t == 19 || t == 20
                } else {
                    t == 5
                }
            });

        Ok(EncodedFrame {
            data,
            key,
            ltr: None,
        })
    }
}

fn register_dx11_texture(
    lib: &NvencLibrary,
    encoder: *mut c_void,
    tex: &ID3D11Texture2D,
    w: u32,
    h: u32,
) -> Result<*mut c_void> {
    let reg_fn = lib
        .fns
        .nv_enc_register_resource
        .ok_or_else(|| anyhow!("missing nvEncRegisterResource"))?;
    let mut reg = NvEncRegisterResource {
        version: NV_ENC_REGISTER_RESOURCE_VER,
        resource_type: NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX,
        width: w,
        height: h,
        pitch: 0,
        resource_to_register: tex.as_raw(),
        buffer_format: NV_ENC_BUFFER_FORMAT_NV12,
        buffer_usage: NV_ENC_BUFFER_USAGE_INPUT_IMAGE,
        ..Default::default()
    };
    let st = unsafe { reg_fn(encoder, &mut reg) };
    if st != NV_ENC_SUCCESS || reg.registered_resource.is_null() {
        return Err(nv_err(lib, encoder, "nvEncRegisterResource", st));
    }
    Ok(reg.registered_resource)
}

impl VideoEncoder for NvencEncoder {
    fn info(&self) -> &EncoderInfo {
        &self.info
    }

    fn set_bitrate(&mut self, kbps: u32) {
        if kbps == self.kbps {
            return;
        }
        let Some(reconf_fn) = self.lib.fns.nv_enc_reconfigure_encoder else {
            return;
        };
        self.kbps = kbps;
        let fps_u32 = u32::from(self.fps.max(1));
        let bps = kbps.saturating_mul(1000).max(100_000);
        let vbv = (bps / fps_u32).max(64_000);
        self.cfg.rc_params.average_bit_rate = bps;
        self.cfg.rc_params.max_bit_rate = bps;
        self.cfg.rc_params.vbv_buffer_size = vbv;
        self.cfg.rc_params.vbv_initial_delay = vbv;

        let mut reconf = NvEncReconfigureParams {
            version: NV_ENC_RECONFIGURE_PARAMS_VER,
            re_init_encode_params: self.init_params,
            flags: 0,
        };
        reconf.re_init_encode_params.encode_guid = self.codec_guid;
        reconf.re_init_encode_params.preset_guid = self.preset_guid;
        reconf.re_init_encode_params.encode_config = &mut self.cfg;
        let st = unsafe { reconf_fn(self.encoder, &mut reconf) };
        if st != NV_ENC_SUCCESS {
            tracing::warn!("nvEncReconfigureEncoder failed (status {st})");
        }
    }

    fn encode(&mut self, bgra: &[u8], force_key: bool) -> Result<Option<EncodedFrame>> {
        let reg_ptr = match &self.input {
            InputMode::Cpu { uploader, slot } => {
                let _ = uploader.upload(bgra)?;
                slot.reg_ptr
            }
            InputMode::Gpu { .. } => bail!("this NVENC encoder takes textures on the GPU"),
            InputMode::Uninit => bail!("NVENC encoder input is not initialized"),
        };
        Ok(Some(self.encode_registered(reg_ptr, force_key)?))
    }

    fn takes_gpu(&self) -> bool {
        matches!(self.input, InputMode::Gpu { .. })
    }

    fn encode_gpu(&mut self, frame: &GpuFrame, force_key: bool) -> Result<Option<EncodedFrame>> {
        let reg_ptr = match &mut self.input {
            InputMode::Gpu { converter, slots } => {
                let (slot_idx, _tex) = converter.convert(frame)?;
                slots[slot_idx].reg_ptr
            }
            InputMode::Cpu { .. } => bail!("this NVENC encoder takes frames in memory"),
            InputMode::Uninit => bail!("NVENC encoder input is not initialized"),
        };
        Ok(Some(self.encode_registered(reg_ptr, force_key)?))
    }
}

impl Drop for NvencEncoder {
    fn drop(&mut self) {
        if let Some(unreg_fn) = self.lib.fns.nv_enc_unregister_resource {
            match &self.input {
                InputMode::Uninit => {}
                InputMode::Gpu { slots, .. } => {
                    for s in slots {
                        if !s.reg_ptr.is_null() {
                            unsafe {
                                let _ = unreg_fn(self.encoder, s.reg_ptr);
                            }
                        }
                    }
                }
                InputMode::Cpu { slot, .. } => {
                    if !slot.reg_ptr.is_null() {
                        unsafe {
                            let _ = unreg_fn(self.encoder, slot.reg_ptr);
                        }
                    }
                }
            }
        }
        if !self.bs_buf.is_null()
            && let Some(destroy_bs) = self.lib.fns.nv_enc_destroy_bitstream_buffer
        {
            unsafe {
                let _ = destroy_bs(self.encoder, self.bs_buf);
            }
        }
        if !self.encoder.is_null()
            && let Some(destroy_enc) = self.lib.fns.nv_enc_destroy_encoder
        {
            unsafe {
                let _ = destroy_enc(self.encoder);
            }
        }
    }
}

pub(crate) fn probe_in_process(
    codec: Codec,
    target_luid: Option<u64>,
    target_vendor: Option<u32>,
) -> Result<String> {
    if let Some(v) = target_vendor
        && v != NVIDIA_VENDOR_ID
    {
        bail!("selected GPU vendor 0x{v:04x} is not NVIDIA");
    }
    let lib = load_library().map_err(|e| anyhow!(e))?;
    let _ = codec_guid(codec)?;
    let target = target_luid.map(|luid| WindowsGpuTarget {
        id: String::new(),
        luid,
        vendor_id: NVIDIA_VENDOR_ID,
        raw_name: String::new(),
    });
    let (device, ctx, _vendor, _luid, adapter_name) =
        open_adapter_device(target.as_ref(), Some(NVIDIA_VENDOR_ID))?;
    let (w, h) = (640u32, 360u32);
    let mut enc =
        NvencEncoder::open_cpu_upload(lib, codec, w, h, 30, 2000, device, ctx, &adapter_name)?;
    let bgra = vec![0x40u8; (w * h * 4) as usize];
    let frame = enc
        .encode(&bgra, true)?
        .ok_or_else(|| anyhow!("NVENC probe returned no frame"))?;
    if !is_sync_keyframe_with_headers(codec, &frame.data) {
        bail!("NVENC probe did not produce a valid {codec:?} keyframe with sequence headers");
    }
    Ok(format!("NVENC ({adapter_name})"))
}
