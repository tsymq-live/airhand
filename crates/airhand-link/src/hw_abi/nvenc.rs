use std::ffi::{c_char, c_int, c_void};

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

pub const NVENCAPI_MAJOR_VERSION: u32 = 11;
pub const NVENCAPI_MINOR_VERSION: u32 = 1;
pub const NVENCAPI_VERSION: u32 = NVENCAPI_MAJOR_VERSION | (NVENCAPI_MINOR_VERSION << 24);
pub const NVENC_INFINITE_GOPLENGTH: u32 = 0xffff_ffff;

pub const fn nvenc_struct_ver(ver: u32) -> u32 {
    NVENCAPI_VERSION | (ver << 16) | (0x7 << 28)
}

pub const NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER: u32 = nvenc_struct_ver(1);
pub const NV_ENC_CAPS_PARAM_VER: u32 = nvenc_struct_ver(1);
pub const NV_ENC_CREATE_BITSTREAM_BUFFER_VER: u32 = nvenc_struct_ver(1);
pub const NV_ENC_LOCK_BITSTREAM_VER: u32 = nvenc_struct_ver(1);
pub const NV_ENC_MAP_INPUT_RESOURCE_VER: u32 = nvenc_struct_ver(4);
pub const NV_ENC_REGISTER_RESOURCE_VER: u32 = nvenc_struct_ver(3);
pub const NV_ENCODE_API_FUNCTION_LIST_VER: u32 = nvenc_struct_ver(2);
pub const NV_ENC_CONFIG_VER: u32 = nvenc_struct_ver(7) | (1u32 << 31);
pub const NV_ENC_PRESET_CONFIG_VER: u32 = nvenc_struct_ver(4) | (1u32 << 31);
pub const NV_ENC_INITIALIZE_PARAMS_VER: u32 = nvenc_struct_ver(5) | (1u32 << 31);
pub const NV_ENC_RECONFIGURE_PARAMS_VER: u32 = nvenc_struct_ver(1) | (1u32 << 31);
pub const NV_ENC_PIC_PARAMS_VER: u32 = nvenc_struct_ver(4) | (1u32 << 31);

pub const NV_ENC_CODEC_H264_GUID: Guid = Guid {
    data1: 0x6bc82762,
    data2: 0x4e63,
    data3: 0x4ca4,
    data4: [0xaa, 0x85, 0x1e, 0x50, 0xf3, 0x21, 0xf6, 0xbf],
};
pub const NV_ENC_CODEC_HEVC_GUID: Guid = Guid {
    data1: 0x790cdc88,
    data2: 0x4522,
    data3: 0x4d7b,
    data4: [0x94, 0x25, 0xbd, 0xa9, 0x97, 0x5f, 0x76, 0x03],
};
pub const NV_ENC_CODEC_PROFILE_AUTOSELECT_GUID: Guid = Guid {
    data1: 0xbfd6f8e7,
    data2: 0x233c,
    data3: 0x4341,
    data4: [0x8b, 0x3e, 0x48, 0x18, 0x52, 0x38, 0x03, 0xf4],
};
pub const NV_ENC_H264_PROFILE_BASELINE_GUID: Guid = Guid {
    data1: 0x0727bcaa,
    data2: 0x78c4,
    data3: 0x4c83,
    data4: [0x8c, 0x2f, 0xef, 0x3d, 0xff, 0x26, 0x7c, 0x6a],
};
pub const NV_ENC_H264_PROFILE_MAIN_GUID: Guid = Guid {
    data1: 0x60b5c1d4,
    data2: 0x67fe,
    data3: 0x4790,
    data4: [0x94, 0xd5, 0xc4, 0x72, 0x6d, 0x7b, 0x6e, 0x6d],
};
pub const NV_ENC_H264_PROFILE_HIGH_GUID: Guid = Guid {
    data1: 0xe7cbc309,
    data2: 0x4f7a,
    data3: 0x4b89,
    data4: [0xaf, 0x2a, 0xd5, 0x37, 0xc9, 0x2b, 0xe3, 0x10],
};
pub const NV_ENC_HEVC_PROFILE_MAIN_GUID: Guid = Guid {
    data1: 0xb514c39a,
    data2: 0xb55b,
    data3: 0x40fa,
    data4: [0x87, 0x8f, 0xf1, 0x25, 0x3b, 0x4d, 0xfd, 0xec],
};
pub const NV_ENC_PRESET_P1_GUID: Guid = Guid {
    data1: 0xfc0a8d3e,
    data2: 0x45f8,
    data3: 0x4cf8,
    data4: [0x80, 0xc7, 0x29, 0x88, 0x71, 0x59, 0x0e, 0xbf],
};
pub const NV_ENC_PRESET_P2_GUID: Guid = Guid {
    data1: 0xf581cfb8,
    data2: 0x88d6,
    data3: 0x4381,
    data4: [0x93, 0xf0, 0xdf, 0x13, 0xf9, 0xc2, 0x7d, 0xab],
};
pub const NV_ENC_PRESET_P3_GUID: Guid = Guid {
    data1: 0x36850110,
    data2: 0x3a07,
    data3: 0x441f,
    data4: [0x94, 0xd5, 0x36, 0x70, 0x63, 0x1f, 0x91, 0xf6],
};
pub const NV_ENC_PRESET_P4_GUID: Guid = Guid {
    data1: 0x90a7b826,
    data2: 0xdf06,
    data3: 0x4862,
    data4: [0xb9, 0xd2, 0xcd, 0x6d, 0x73, 0xa0, 0x86, 0x81],
};

pub const NV_ENC_SUCCESS: u32 = 0;
pub const NV_ENC_ERR_NO_ENCODE_DEVICE: u32 = 1;
pub const NV_ENC_ERR_UNSUPPORTED_DEVICE: u32 = 2;
pub const NV_ENC_ERR_INVALID_PARAM: u32 = 8;
pub const NV_ENC_ERR_NEED_MORE_INPUT: u32 = 17;
pub const NV_ENC_ERR_ENCODER_BUSY: u32 = 18;

pub const NV_ENC_DEVICE_TYPE_DIRECTX: u32 = 0;

pub const NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX: u32 = 0;
pub const NV_ENC_BUFFER_USAGE_INPUT_IMAGE: u32 = 0;

pub const NV_ENC_BUFFER_FORMAT_NV12: u32 = 0x0000_0001;

pub const NV_ENC_TUNING_INFO_HIGH_QUALITY: u32 = 1;
pub const NV_ENC_TUNING_INFO_LOW_LATENCY: u32 = 2;
pub const NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY: u32 = 3;

pub const NV_ENC_PARAMS_RC_VBR: u32 = 0x1;
pub const NV_ENC_PARAMS_RC_CBR: u32 = 0x2;
pub const NV_ENC_MULTI_PASS_DISABLED: u32 = 0x0;
pub const NV_ENC_TWO_PASS_QUARTER_RESOLUTION: u32 = 0x1;

pub const NV_ENC_PARAMS_FRAME_FIELD_MODE_FRAME: u32 = 0x01;
pub const NV_ENC_MV_PRECISION_DEFAULT: u32 = 0x0;

pub const NV_ENC_PIC_STRUCT_FRAME: u32 = 0x01;
pub const NV_ENC_PIC_TYPE_P: u32 = 0x0;
pub const NV_ENC_PIC_TYPE_I: u32 = 0x2;
pub const NV_ENC_PIC_TYPE_IDR: u32 = 0x3;

pub const NV_ENC_PIC_FLAG_FORCEINTRA: u32 = 0x1;
pub const NV_ENC_PIC_FLAG_FORCEIDR: u32 = 0x2;
pub const NV_ENC_PIC_FLAG_OUTPUT_SPSPPS: u32 = 0x4;
pub const NV_ENC_PIC_FLAG_EOS: u32 = 0x8;

pub const NV_ENC_CAPS_SUPPORTED_RATECONTROL_MODES: u32 = 1;
pub const NV_ENC_CAPS_WIDTH_MAX: u32 = 16;
pub const NV_ENC_CAPS_HEIGHT_MAX: u32 = 17;
pub const NV_ENC_CAPS_SUPPORT_DYN_BITRATE_CHANGE: u32 = 20;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NvEncOpenEncodeSessionExParams {
    pub version: u32,
    pub device_type: u32,
    pub device: *mut c_void,
    pub reserved: *mut c_void,
    pub api_version: u32,
    pub reserved1: [u32; 253],
    pub reserved2: [*mut c_void; 64],
}

impl Default for NvEncOpenEncodeSessionExParams {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NvEncCapsParam {
    pub version: u32,
    pub caps_to_query: u32,
    pub reserved: [u32; 62],
}

impl Default for NvEncCapsParam {
    fn default() -> Self {
        Self {
            version: NV_ENC_CAPS_PARAM_VER,
            caps_to_query: 0,
            reserved: [0; 62],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NvEncQp {
    pub qp_inter_p: u32,
    pub qp_inter_b: u32,
    pub qp_intra: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NvEncRcParams {
    pub version: u32,
    pub rate_control_mode: u32,
    pub const_qp: NvEncQp,
    pub average_bit_rate: u32,
    pub max_bit_rate: u32,
    pub vbv_buffer_size: u32,
    pub vbv_initial_delay: u32,
    /// Bitfield word at offset 36:
    /// bit 0 enableMinQP, 1 enableMaxQP, 2 enableInitialRCQP, 3 enableAQ,
    /// 5 enableLookahead, 6 disableIadapt, 7 disableBadapt, 8 enableTemporalAQ,
    /// 9 zeroReorderDelay, 10 enableNonRefP, 11 strictGOPTarget, 12..15 aqStrength.
    pub flags: u32,
    pub min_qp: NvEncQp,
    pub max_qp: NvEncQp,
    pub initial_rc_qp: NvEncQp,
    pub temporal_layer_idx_mask: u32,
    pub temporal_layer_qp: [u8; 8],
    pub target_quality: u8,
    pub target_quality_lsb: u8,
    pub lookahead_depth: u16,
    pub low_delay_key_frame_scale: u8,
    pub reserved1: [u8; 3],
    pub qp_map_mode: u32,
    pub multi_pass: u32,
    pub alpha_layer_bitrate_ratio: u32,
    pub cb_qp_index_offset: i8,
    pub cr_qp_index_offset: i8,
    pub reserved2: u16,
    pub reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NvEncConfigVuiParameters {
    pub overscan_info_present_flag: u32,
    pub overscan_info: u32,
    pub video_signal_type_present_flag: u32,
    pub video_format: u32,
    pub video_full_range_flag: u32,
    pub colour_description_present_flag: u32,
    pub colour_primaries: u32,
    pub transfer_characteristics: u32,
    pub colour_matrix: u32,
    pub chroma_sample_location_flag: u32,
    pub chroma_sample_location_top: u32,
    pub chroma_sample_location_bot: u32,
    pub bitstream_restriction_flag: u32,
    pub reserved: [u32; 15],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NvEncConfigH264 {
    /// bit 6 outputAUD, 7 disableSPSPPS, 12 repeatSPSPPS, 14 enableLTR.
    pub flags: u32,
    pub level: u32,
    pub idr_period: u32,
    pub separate_colour_plane_flag: u32,
    pub disable_deblocking_filter_idc: u32,
    pub num_temporal_layers: u32,
    pub sps_id: u32,
    pub pps_id: u32,
    pub adaptive_transform_mode: u32,
    pub fmo_mode: u32,
    pub bdirect_mode: u32,
    pub entropy_coding_mode: u32,
    pub stereo_mode: u32,
    pub intra_refresh_period: u32,
    pub intra_refresh_cnt: u32,
    pub max_num_ref_frames: u32,
    pub slice_mode: u32,
    pub slice_mode_data: u32,
    pub h264_vui_parameters: NvEncConfigVuiParameters,
    pub ltr_num_frames: u32,
    pub ltr_trust_mode: u32,
    pub chroma_format_idc: u32,
    pub max_temporal_layers: u32,
    pub use_b_frames_as_ref: u32,
    pub num_ref_l0: u32,
    pub num_ref_l1: u32,
    pub reserved1: [u32; 267],
    pub reserved2: [*mut c_void; 64],
}

impl Default for NvEncConfigH264 {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NvEncConfigHevc {
    pub level: u32,
    pub tier: u32,
    pub min_cu_size: u32,
    pub max_cu_size: u32,
    /// bit 4 outputAUD, 5 enableLTR, 6 disableSPSPPS, 7 repeatSPSPPS,
    /// bit 8 enableIntraRefresh, 9..=10 chromaFormatIDC, 11..=13 pixelBitDepthMinus8.
    pub flags: u32,
    pub idr_period: u32,
    pub intra_refresh_period: u32,
    pub intra_refresh_cnt: u32,
    pub max_num_ref_frames_in_dpb: u32,
    pub ltr_num_frames: u32,
    pub vps_id: u32,
    pub sps_id: u32,
    pub pps_id: u32,
    pub slice_mode: u32,
    pub slice_mode_data: u32,
    pub max_temporal_layers_minus1: u32,
    pub hevc_vui_parameters: NvEncConfigVuiParameters,
    pub ltr_trust_mode: u32,
    pub use_b_frames_as_ref: u32,
    pub num_ref_l0: u32,
    pub num_ref_l1: u32,
    pub reserved1: [u32; 214],
    pub reserved2: [*mut c_void; 64],
}

impl Default for NvEncConfigHevc {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union NvEncCodecConfig {
    pub h264: NvEncConfigH264,
    pub hevc: NvEncConfigHevc,
    pub reserved: [u32; 320],
}

impl Default for NvEncCodecConfig {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NvEncConfig {
    pub version: u32,
    pub profile_guid: Guid,
    pub gop_length: u32,
    pub frame_interval_p: i32,
    pub mono_chrome_encoding: u32,
    pub frame_field_mode: u32,
    pub mv_precision: u32,
    pub rc_params: NvEncRcParams,
    pub encode_codec_config: NvEncCodecConfig,
    pub reserved: [u32; 278],
    pub reserved2: [*mut c_void; 64],
}

impl Default for NvEncConfig {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NvEncPresetConfig {
    pub version: u32,
    pub preset_cfg: NvEncConfig,
    pub reserved1: [u32; 255],
    pub reserved2: [*mut c_void; 64],
}

impl Default for NvEncPresetConfig {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NvEncExternalMeHintCountsPerBlockType {
    pub packed: u32,
    pub reserved1: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NvEncInitializeParams {
    pub version: u32,
    pub encode_guid: Guid,
    pub preset_guid: Guid,
    pub encode_width: u32,
    pub encode_height: u32,
    pub dar_width: u32,
    pub dar_height: u32,
    pub frame_rate_num: u32,
    pub frame_rate_den: u32,
    pub enable_encode_async: u32,
    pub enable_ptd: u32,
    /// bit 4: enableWeightedPrediction.
    pub flags: u32,
    pub priv_data_size: u32,
    pub priv_data: *mut c_void,
    pub encode_config: *mut NvEncConfig,
    pub max_encode_width: u32,
    pub max_encode_height: u32,
    pub max_me_hint_counts_per_block: [NvEncExternalMeHintCountsPerBlockType; 2],
    pub tuning_info: u32,
    pub buffer_format: u32,
    pub reserved: [u32; 287],
    pub reserved2: [*mut c_void; 64],
}

impl Default for NvEncInitializeParams {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NvEncReconfigureParams {
    pub version: u32,
    pub re_init_encode_params: NvEncInitializeParams,
    /// bit 0: resetEncoder, bit 1: forceIDR.
    pub flags: u32,
}

impl Default for NvEncReconfigureParams {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NvEncRegisterResource {
    pub version: u32,
    pub resource_type: u32,
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub sub_resource_index: u32,
    pub resource_to_register: *mut c_void,
    pub registered_resource: *mut c_void,
    pub buffer_format: u32,
    pub buffer_usage: u32,
    pub p_input_fence_point: *mut c_void,
    pub p_output_fence_point: *mut c_void,
    pub reserved1: [u32; 247],
    pub reserved2: [*mut c_void; 60],
}

impl Default for NvEncRegisterResource {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NvEncMapInputResource {
    pub version: u32,
    pub sub_resource_index: u32,
    pub input_resource: *mut c_void,
    pub registered_resource: *mut c_void,
    pub mapped_resource: *mut c_void,
    pub mapped_buffer_fmt: u32,
    pub reserved1: [u32; 251],
    pub reserved2: [*mut c_void; 63],
}

impl Default for NvEncMapInputResource {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NvEncCreateBitstreamBuffer {
    pub version: u32,
    pub size: u32,
    pub memory_heap: u32,
    pub reserved: u32,
    pub bitstream_buffer: *mut c_void,
    pub bitstream_buffer_ptr: *mut c_void,
    pub reserved1: [u32; 58],
    pub reserved2: [*mut c_void; 64],
}

impl Default for NvEncCreateBitstreamBuffer {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NvEncCodecPicParams {
    pub raw: [u64; 192],
}

impl Default for NvEncCodecPicParams {
    fn default() -> Self {
        Self { raw: [0; 192] }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NvEncPicParams {
    pub version: u32,
    pub input_width: u32,
    pub input_height: u32,
    pub input_pitch: u32,
    pub encode_pic_flags: u32,
    pub frame_idx: u32,
    pub input_time_stamp: u64,
    pub input_duration: u64,
    pub input_buffer: *mut c_void,
    pub output_bitstream: *mut c_void,
    pub completion_event: *mut c_void,
    pub buffer_fmt: u32,
    pub picture_struct: u32,
    pub picture_type: u32,
    pub codec_pic_params: NvEncCodecPicParams,
    pub me_hint_counts_per_block: [NvEncExternalMeHintCountsPerBlockType; 2],
    pub me_external_hints: *mut c_void,
    pub reserved1: [u32; 6],
    pub reserved2: [*mut c_void; 2],
    pub qp_delta_map: *mut i8,
    pub qp_delta_map_size: u32,
    pub reserved_bit_fields: u32,
    pub me_hint_ref_pic_dist: [u16; 2],
    pub alpha_buffer: *mut c_void,
    pub reserved3: [u32; 286],
    pub reserved4: [*mut c_void; 59],
}

impl Default for NvEncPicParams {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NvEncLockBitstream {
    pub version: u32,
    /// bit 0: doNotWait, bit 1: ltrFrame, bit 2: getRCStats.
    pub flags: u32,
    pub output_bitstream: *mut c_void,
    pub slice_offsets: *mut u32,
    pub frame_idx: u32,
    pub hw_encode_status: u32,
    pub num_slices: u32,
    pub bitstream_size_in_bytes: u32,
    pub output_time_stamp: u64,
    pub output_duration: u64,
    pub bitstream_buffer_ptr: *mut c_void,
    pub picture_type: u32,
    pub picture_struct: u32,
    pub frame_avg_qp: u32,
    pub frame_satd: u32,
    pub ltr_frame_idx: u32,
    pub ltr_frame_bitmap: u32,
    pub temporal_id: u32,
    pub reserved: [u32; 12],
    pub intra_mb_count: u32,
    pub inter_mb_count: u32,
    pub average_mv_x: i32,
    pub average_mv_y: i32,
    pub alpha_layer_size_in_bytes: u32,
    pub reserved1: [u32; 218],
    pub reserved2: [*mut c_void; 64],
}

impl Default for NvEncLockBitstream {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

pub type PnvEncGetEncodeGuidCount =
    Option<unsafe extern "system" fn(encoder: *mut c_void, encode_guid_count: *mut u32) -> u32>;
pub type PnvEncGetEncodeGuids = Option<
    unsafe extern "system" fn(
        encoder: *mut c_void,
        guids: *mut Guid,
        guid_array_size: u32,
        guid_count: *mut u32,
    ) -> u32,
>;
pub type PnvEncGetEncodeCaps = Option<
    unsafe extern "system" fn(
        encoder: *mut c_void,
        encode_guid: Guid,
        caps_param: *mut NvEncCapsParam,
        caps_val: *mut c_int,
    ) -> u32,
>;
pub type PnvEncGetEncodePresetConfigEx = Option<
    unsafe extern "system" fn(
        encoder: *mut c_void,
        encode_guid: Guid,
        preset_guid: Guid,
        tuning_info: u32,
        preset_config: *mut NvEncPresetConfig,
    ) -> u32,
>;
pub type PnvEncInitializeEncoder = Option<
    unsafe extern "system" fn(
        encoder: *mut c_void,
        create_encode_params: *mut NvEncInitializeParams,
    ) -> u32,
>;
pub type PnvEncCreateBitstreamBuffer = Option<
    unsafe extern "system" fn(
        encoder: *mut c_void,
        create_bs_params: *mut NvEncCreateBitstreamBuffer,
    ) -> u32,
>;
pub type PnvEncDestroyBitstreamBuffer =
    Option<unsafe extern "system" fn(encoder: *mut c_void, bitstream_buffer: *mut c_void) -> u32>;
pub type PnvEncEncodePicture = Option<
    unsafe extern "system" fn(encoder: *mut c_void, encode_pic_params: *mut NvEncPicParams) -> u32,
>;
pub type PnvEncLockBitstream = Option<
    unsafe extern "system" fn(
        encoder: *mut c_void,
        lock_bs_params: *mut NvEncLockBitstream,
    ) -> u32,
>;
pub type PnvEncUnlockBitstream =
    Option<unsafe extern "system" fn(encoder: *mut c_void, bitstream_buffer: *mut c_void) -> u32>;
pub type PnvEncMapInputResource = Option<
    unsafe extern "system" fn(
        encoder: *mut c_void,
        map_input_res_params: *mut NvEncMapInputResource,
    ) -> u32,
>;
pub type PnvEncUnmapInputResource =
    Option<unsafe extern "system" fn(encoder: *mut c_void, mapped_input_buffer: *mut c_void) -> u32>;
pub type PnvEncDestroyEncoder = Option<unsafe extern "system" fn(encoder: *mut c_void) -> u32>;
pub type PnvEncOpenEncodeSessionEx = Option<
    unsafe extern "system" fn(
        open_session_ex_params: *mut NvEncOpenEncodeSessionExParams,
        encoder: *mut *mut c_void,
    ) -> u32,
>;
pub type PnvEncRegisterResource = Option<
    unsafe extern "system" fn(
        encoder: *mut c_void,
        register_res_params: *mut NvEncRegisterResource,
    ) -> u32,
>;
pub type PnvEncUnregisterResource =
    Option<unsafe extern "system" fn(encoder: *mut c_void, registered_res: *mut c_void) -> u32>;
pub type PnvEncReconfigureEncoder = Option<
    unsafe extern "system" fn(
        encoder: *mut c_void,
        re_init_encode_params: *mut NvEncReconfigureParams,
    ) -> u32,
>;
pub type PnvEncGetLastErrorString =
    Option<unsafe extern "system" fn(encoder: *mut c_void) -> *const c_char>;
pub type NvOpaqueFn = Option<unsafe extern "system" fn()>;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NvEncodeApiFunctionList {
    pub version: u32,
    pub reserved: u32,
    pub nv_enc_open_encode_session: NvOpaqueFn,
    pub nv_enc_get_encode_guid_count: PnvEncGetEncodeGuidCount,
    pub nv_enc_get_encode_profile_guid_count: NvOpaqueFn,
    pub nv_enc_get_encode_profile_guids: NvOpaqueFn,
    pub nv_enc_get_encode_guids: PnvEncGetEncodeGuids,
    pub nv_enc_get_input_format_count: NvOpaqueFn,
    pub nv_enc_get_input_formats: NvOpaqueFn,
    pub nv_enc_get_encode_caps: PnvEncGetEncodeCaps,
    pub nv_enc_get_encode_preset_count: NvOpaqueFn,
    pub nv_enc_get_encode_preset_guids: NvOpaqueFn,
    pub nv_enc_get_encode_preset_config: NvOpaqueFn,
    pub nv_enc_initialize_encoder: PnvEncInitializeEncoder,
    pub nv_enc_create_input_buffer: NvOpaqueFn,
    pub nv_enc_destroy_input_buffer: NvOpaqueFn,
    pub nv_enc_create_bitstream_buffer: PnvEncCreateBitstreamBuffer,
    pub nv_enc_destroy_bitstream_buffer: PnvEncDestroyBitstreamBuffer,
    pub nv_enc_encode_picture: PnvEncEncodePicture,
    pub nv_enc_lock_bitstream: PnvEncLockBitstream,
    pub nv_enc_unlock_bitstream: PnvEncUnlockBitstream,
    pub nv_enc_lock_input_buffer: NvOpaqueFn,
    pub nv_enc_unlock_input_buffer: NvOpaqueFn,
    pub nv_enc_get_encode_stats: NvOpaqueFn,
    pub nv_enc_get_sequence_params: NvOpaqueFn,
    pub nv_enc_register_async_event: NvOpaqueFn,
    pub nv_enc_unregister_async_event: NvOpaqueFn,
    pub nv_enc_map_input_resource: PnvEncMapInputResource,
    pub nv_enc_unmap_input_resource: PnvEncUnmapInputResource,
    pub nv_enc_destroy_encoder: PnvEncDestroyEncoder,
    pub nv_enc_invalidate_ref_frames: NvOpaqueFn,
    pub nv_enc_open_encode_session_ex: PnvEncOpenEncodeSessionEx,
    pub nv_enc_register_resource: PnvEncRegisterResource,
    pub nv_enc_unregister_resource: PnvEncUnregisterResource,
    pub nv_enc_reconfigure_encoder: PnvEncReconfigureEncoder,
    pub reserved1: *mut c_void,
    pub nv_enc_create_mv_buffer: NvOpaqueFn,
    pub nv_enc_destroy_mv_buffer: NvOpaqueFn,
    pub nv_enc_run_motion_estimation_only: NvOpaqueFn,
    pub nv_enc_get_last_error_string: PnvEncGetLastErrorString,
    pub nv_enc_set_io_cuda_streams: NvOpaqueFn,
    pub nv_enc_get_encode_preset_config_ex: PnvEncGetEncodePresetConfigEx,
    pub nv_enc_get_sequence_param_ex: NvOpaqueFn,
    pub reserved2: [*mut c_void; 277],
}

impl Default for NvEncodeApiFunctionList {
    fn default() -> Self {
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.version = NV_ENCODE_API_FUNCTION_LIST_VER;
        s
    }
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    use std::mem::{align_of, size_of};

    assert!(size_of::<NvEncodeApiFunctionList>() == 2552);
    assert!(align_of::<NvEncodeApiFunctionList>() == 8);
    assert!(size_of::<NvEncOpenEncodeSessionExParams>() == 1552);
    assert!(size_of::<NvEncCapsParam>() == 256);
    assert!(size_of::<NvEncQp>() == 12);
    assert!(size_of::<NvEncRcParams>() == 128);
    assert!(size_of::<NvEncConfigVuiParameters>() == 112);
    assert!(size_of::<NvEncConfigH264>() == 1792);
    assert!(size_of::<NvEncConfigHevc>() == 1560);
    assert!(size_of::<NvEncCodecConfig>() == 1792);
    assert!(size_of::<NvEncConfig>() == 3584);
    assert!(size_of::<NvEncPresetConfig>() == 5128);
    assert!(size_of::<NvEncInitializeParams>() == 1808);
    assert!(size_of::<NvEncReconfigureParams>() == 1824);
    assert!(size_of::<NvEncRegisterResource>() == 1536);
    assert!(size_of::<NvEncMapInputResource>() == 1544);
    assert!(size_of::<NvEncCreateBitstreamBuffer>() == 776);
    assert!(size_of::<NvEncCodecPicParams>() == 1536);
    assert!(size_of::<NvEncPicParams>() == 3344);
    assert!(size_of::<NvEncLockBitstream>() == 1544);
};

#[cfg(all(test, target_pointer_width = "64"))]
mod tests {
    use super::*;
    use std::mem::offset_of;

    #[test]
    fn nvenc_offsets_match_header() {
        assert_eq!(NVENCAPI_VERSION, 0x0100000b);
        assert_eq!(NV_ENCODE_API_FUNCTION_LIST_VER, 0x7102000b);
        assert_eq!(NV_ENC_INITIALIZE_PARAMS_VER, 0xf105000b);
        assert_eq!(NV_ENC_CONFIG_VER, 0xf107000b);
        assert_eq!(NV_ENC_PRESET_CONFIG_VER, 0xf104000b);
        assert_eq!(NV_ENC_PIC_PARAMS_VER, 0xf104000b);

        assert_eq!(offset_of!(NvEncodeApiFunctionList, nv_enc_get_encode_guid_count), 16);
        assert_eq!(offset_of!(NvEncodeApiFunctionList, nv_enc_get_encode_guids), 40);
        assert_eq!(offset_of!(NvEncodeApiFunctionList, nv_enc_get_encode_caps), 64);
        assert_eq!(offset_of!(NvEncodeApiFunctionList, nv_enc_initialize_encoder), 96);
        assert_eq!(offset_of!(NvEncodeApiFunctionList, nv_enc_create_bitstream_buffer), 120);
        assert_eq!(offset_of!(NvEncodeApiFunctionList, nv_enc_encode_picture), 136);
        assert_eq!(offset_of!(NvEncodeApiFunctionList, nv_enc_lock_bitstream), 144);
        assert_eq!(offset_of!(NvEncodeApiFunctionList, nv_enc_map_input_resource), 208);
        assert_eq!(offset_of!(NvEncodeApiFunctionList, nv_enc_open_encode_session_ex), 240);
        assert_eq!(offset_of!(NvEncodeApiFunctionList, nv_enc_register_resource), 248);
        assert_eq!(offset_of!(NvEncodeApiFunctionList, nv_enc_reconfigure_encoder), 264);
        assert_eq!(offset_of!(NvEncodeApiFunctionList, nv_enc_get_last_error_string), 304);
        assert_eq!(offset_of!(NvEncodeApiFunctionList, nv_enc_get_encode_preset_config_ex), 320);

        assert_eq!(offset_of!(NvEncOpenEncodeSessionExParams, device_type), 4);
        assert_eq!(offset_of!(NvEncOpenEncodeSessionExParams, device), 8);
        assert_eq!(offset_of!(NvEncOpenEncodeSessionExParams, api_version), 24);

        assert_eq!(offset_of!(NvEncRcParams, flags), 36);
        assert_eq!(offset_of!(NvEncRcParams, min_qp), 40);
        assert_eq!(offset_of!(NvEncRcParams, low_delay_key_frame_scale), 92);
        assert_eq!(offset_of!(NvEncRcParams, qp_map_mode), 96);
        assert_eq!(offset_of!(NvEncRcParams, multi_pass), 100);

        assert_eq!(offset_of!(NvEncConfigH264, idr_period), 8);
        assert_eq!(offset_of!(NvEncConfigH264, max_num_ref_frames), 60);
        assert_eq!(offset_of!(NvEncConfigH264, h264_vui_parameters), 72);
        assert_eq!(offset_of!(NvEncConfigH264, chroma_format_idc), 192);

        assert_eq!(offset_of!(NvEncConfigHevc, flags), 16);
        assert_eq!(offset_of!(NvEncConfigHevc, idr_period), 20);
        assert_eq!(offset_of!(NvEncConfigHevc, max_num_ref_frames_in_dpb), 32);
        assert_eq!(offset_of!(NvEncConfigHevc, hevc_vui_parameters), 64);

        assert_eq!(offset_of!(NvEncConfig, rc_params), 40);
        assert_eq!(offset_of!(NvEncConfig, encode_codec_config), 168);

        assert_eq!(offset_of!(NvEncPresetConfig, preset_cfg), 8);

        assert_eq!(offset_of!(NvEncInitializeParams, flags), 68);
        assert_eq!(offset_of!(NvEncInitializeParams, encode_config), 88);
        assert_eq!(offset_of!(NvEncInitializeParams, tuning_info), 136);
        assert_eq!(offset_of!(NvEncReconfigureParams, re_init_encode_params), 8);
        assert_eq!(offset_of!(NvEncReconfigureParams, flags), 1816);

        assert_eq!(offset_of!(NvEncRegisterResource, resource_to_register), 24);
        assert_eq!(offset_of!(NvEncRegisterResource, registered_resource), 32);
        assert_eq!(offset_of!(NvEncRegisterResource, buffer_format), 40);

        assert_eq!(offset_of!(NvEncMapInputResource, registered_resource), 16);
        assert_eq!(offset_of!(NvEncMapInputResource, mapped_resource), 24);
        assert_eq!(offset_of!(NvEncMapInputResource, mapped_buffer_fmt), 32);

        assert_eq!(offset_of!(NvEncCreateBitstreamBuffer, bitstream_buffer), 16);
        assert_eq!(offset_of!(NvEncPicParams, input_buffer), 40);
        assert_eq!(offset_of!(NvEncPicParams, output_bitstream), 48);
        assert_eq!(offset_of!(NvEncPicParams, codec_pic_params), 80);
        assert_eq!(offset_of!(NvEncLockBitstream, bitstream_size_in_bytes), 36);
        assert_eq!(offset_of!(NvEncLockBitstream, bitstream_buffer_ptr), 56);
        assert_eq!(offset_of!(NvEncLockBitstream, picture_type), 64);
    }
}
