use std::ffi::c_void;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct AmfGuid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

pub const IID_AMF_BUFFER: AmfGuid = AmfGuid {
    data1: 0xb04b7248,
    data2: 0xb6f0,
    data3: 0x4321,
    data4: [0xb6, 0x91, 0xba, 0xa4, 0x74, 0x0f, 0x9f, 0xcb],
};

pub const AMF_FULL_VERSION: u64 = (1u64 << 48) | (4u64 << 32);

pub const AMF_OK: i32 = 0;
pub const AMF_FAIL: i32 = 1;
pub const AMF_INVALID_ARG: i32 = 4;
pub const AMF_NOT_IMPLEMENTED: i32 = 9;
pub const AMF_NOT_SUPPORTED: i32 = 10;
pub const AMF_ALREADY_INITIALIZED: i32 = 12;
pub const AMF_NOT_INITIALIZED: i32 = 13;
pub const AMF_NO_DEVICE: i32 = 17;
pub const AMF_DIRECTX_FAILED: i32 = 18;
pub const AMF_EOF: i32 = 23;
pub const AMF_REPEAT: i32 = 24;
pub const AMF_INPUT_FULL: i32 = 25;
pub const AMF_NEED_MORE_INPUT: i32 = 44;

pub const AMF_DX11_0: i32 = 110;
pub const AMF_MEMORY_HOST: i32 = 1;
pub const AMF_MEMORY_DX11: i32 = 3;

pub const AMF_SURFACE_UNKNOWN: i32 = 0;
pub const AMF_SURFACE_NV12: i32 = 1;

pub const AMF_VARIANT_EMPTY: i32 = 0;
pub const AMF_VARIANT_BOOL: i32 = 1;
pub const AMF_VARIANT_INT64: i32 = 2;
pub const AMF_VARIANT_SIZE: i32 = 5;
pub const AMF_VARIANT_RATE: i32 = 7;

// Component IDs
pub const AMF_VIDEO_ENCODER_HEVC: &str = "AMFVideoEncoderHW_HEVC";
pub const AMF_VIDEO_ENCODER_VCE_AVC: &str = "AMFVideoEncoderVCE_AVC";
pub const AMF_VIDEO_ENCODER_AV1: &str = "AMFVideoEncoderHW_AV1";

// HEVC constants & properties
pub const AMF_VIDEO_ENCODER_HEVC_USAGE_ULTRA_LOW_LATENCY: i64 = 1;
pub const AMF_VIDEO_ENCODER_HEVC_PROFILE_MAIN: i64 = 1;
pub const AMF_VIDEO_ENCODER_HEVC_TIER_MAIN: i64 = 0;
pub const AMF_VIDEO_ENCODER_HEVC_QUALITY_PRESET_QUALITY: i64 = 0;
pub const AMF_VIDEO_ENCODER_HEVC_QUALITY_PRESET_BALANCED: i64 = 5;
pub const AMF_VIDEO_ENCODER_HEVC_QUALITY_PRESET_SPEED: i64 = 10;
pub const AMF_VIDEO_ENCODER_HEVC_RC_CBR: i64 = 3;
pub const AMF_VIDEO_ENCODER_HEVC_RC_LATENCY_CONSTRAINED_VBR: i64 = 1;
pub const AMF_VIDEO_ENCODER_HEVC_HEADER_INSERTION_IDR_ALIGNED: i64 = 2;
pub const AMF_VIDEO_ENCODER_HEVC_PICTURE_TYPE_NONE: i64 = 0;
pub const AMF_VIDEO_ENCODER_HEVC_PICTURE_TYPE_IDR: i64 = 2;
pub const AMF_VIDEO_ENCODER_HEVC_OUTPUT_DATA_TYPE_IDR: i64 = 0;

// AVC constants & properties
pub const AMF_VIDEO_ENCODER_USAGE_ULTRA_LOW_LATENCY: i64 = 1;
pub const AMF_VIDEO_ENCODER_PROFILE_HIGH: i64 = 100;
pub const AMF_VIDEO_ENCODER_PROFILE_MAIN: i64 = 77;
pub const AMF_VIDEO_ENCODER_QUALITY_PRESET_BALANCED: i64 = 0;
pub const AMF_VIDEO_ENCODER_QUALITY_PRESET_SPEED: i64 = 1;
pub const AMF_VIDEO_ENCODER_RC_CBR: i64 = 1;
pub const AMF_VIDEO_ENCODER_RC_LATENCY_CONSTRAINED_VBR: i64 = 3;
pub const AMF_VIDEO_ENCODER_PICTURE_TYPE_NONE: i64 = 0;
pub const AMF_VIDEO_ENCODER_PICTURE_TYPE_IDR: i64 = 2;
pub const AMF_VIDEO_ENCODER_OUTPUT_DATA_TYPE_IDR: i64 = 0;

// AV1 constants & properties
pub const AMF_VIDEO_ENCODER_AV1_USAGE_ULTRA_LOW_LATENCY: i64 = 2;
pub const AMF_VIDEO_ENCODER_AV1_PROFILE_MAIN: i64 = 1;
pub const AMF_VIDEO_ENCODER_AV1_QUALITY_PRESET_SPEED: i64 = 100;
pub const AMF_VIDEO_ENCODER_AV1_QUALITY_PRESET_BALANCED: i64 = 70;
pub const AMF_VIDEO_ENCODER_AV1_RC_CBR: i64 = 3;
pub const AMF_VIDEO_ENCODER_AV1_RC_LATENCY_CONSTRAINED_VBR: i64 = 1;
pub const AMF_VIDEO_ENCODER_AV1_HEADER_INSERTION_KEY_FRAME_ALIGNED: i64 = 2;
pub const AMF_VIDEO_ENCODER_AV1_ALIGNMENT_MODE_NO_RESTRICTIONS: i64 = 3;
pub const AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE_KEY: i64 = 1;
pub const AMF_VIDEO_ENCODER_AV1_OUTPUT_FRAME_TYPE_KEY: i64 = 0;

// Color space constants (ColorSpace.h)
pub const AMF_VIDEO_CONVERTER_COLOR_PROFILE_709: i64 = 1;
pub const AMF_COLOR_PRIMARIES_BT709: i64 = 1;
pub const AMF_COLOR_TRANSFER_CHARACTERISTIC_BT709: i64 = 1;
pub const AMF_COLOR_MATRIX_COEFF_BT_709: i64 = 1;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AmfSize {
    pub width: i32,
    pub height: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AmfRate {
    pub num: u32,
    pub den: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union AmfVariantValue {
    pub bool_val: u8,
    pub int64_val: i64,
    pub double_val: f64,
    pub string_ptr: *const i8,
    pub wstring_ptr: *const u16,
    pub interface_ptr: *mut c_void,
    pub rect_val: [i32; 4],
    pub size_val: AmfSize,
    pub rate_val: AmfRate,
    pub raw: [u64; 2],
}

impl Default for AmfVariantValue {
    fn default() -> Self {
        Self { raw: [0; 2] }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AmfVariantStruct {
    pub ty: i32,
    pub _pad: u32,
    pub val: AmfVariantValue,
}

impl Default for AmfVariantStruct {
    fn default() -> Self {
        Self {
            ty: AMF_VARIANT_EMPTY,
            _pad: 0,
            val: AmfVariantValue::default(),
        }
    }
}

impl AmfVariantStruct {
    #[inline]
    pub fn from_bool(v: bool) -> Self {
        let mut s = Self {
            ty: AMF_VARIANT_BOOL,
            ..Self::default()
        };
        s.val.bool_val = u8::from(v);
        s
    }

    #[inline]
    pub fn from_int64(v: i64) -> Self {
        let mut s = Self {
            ty: AMF_VARIANT_INT64,
            ..Self::default()
        };
        s.val.int64_val = v;
        s
    }

    #[inline]
    pub fn from_size(width: i32, height: i32) -> Self {
        let mut s = Self {
            ty: AMF_VARIANT_SIZE,
            ..Self::default()
        };
        s.val.size_val = AmfSize { width, height };
        s
    }

    #[inline]
    pub fn from_rate(num: u32, den: u32) -> Self {
        let mut s = Self {
            ty: AMF_VARIANT_RATE,
            ..Self::default()
        };
        s.val.rate_val = AmfRate { num, den };
        s
    }

    #[inline]
    pub fn as_int64(&self) -> Option<i64> {
        if self.ty == AMF_VARIANT_INT64 {
            Some(unsafe { self.val.int64_val })
        } else {
            None
        }
    }
}

pub fn wide_str(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub type AmfQueryVersionFn = unsafe extern "C" fn(version: *mut u64) -> i32;
pub type AmfInitFn = unsafe extern "C" fn(version: u64, factory: *mut *mut AmfFactory) -> i32;
pub type AmfOpaqueFn = Option<unsafe extern "system" fn()>;

#[repr(C)]
pub struct AmfFactory {
    pub p_vtbl: *const AmfFactoryVtbl,
}

#[repr(C)]
pub struct AmfFactoryVtbl {
    pub create_context: unsafe extern "system" fn(
        this: *mut AmfFactory,
        context: *mut *mut AmfContext,
    ) -> i32,
    pub create_component: unsafe extern "system" fn(
        this: *mut AmfFactory,
        context: *mut AmfContext,
        id: *const u16,
        component: *mut *mut AmfComponent,
    ) -> i32,
    pub set_cache_folder: AmfOpaqueFn,
    pub get_cache_folder: AmfOpaqueFn,
    pub get_debug: AmfOpaqueFn,
    pub get_trace: AmfOpaqueFn,
    pub get_programs: AmfOpaqueFn,
}

#[repr(C)]
pub struct AmfContext {
    pub p_vtbl: *const AmfContextVtbl,
}

#[repr(C)]
pub struct AmfContextVtbl {
    pub acquire: unsafe extern "system" fn(this: *mut AmfContext) -> isize,
    pub release: unsafe extern "system" fn(this: *mut AmfContext) -> isize,
    pub query_interface: AmfOpaqueFn,
    pub set_property: unsafe extern "system" fn(
        this: *mut AmfContext,
        name: *const u16,
        value: AmfVariantStruct,
    ) -> i32,
    pub get_property: unsafe extern "system" fn(
        this: *mut AmfContext,
        name: *const u16,
        value: *mut AmfVariantStruct,
    ) -> i32,
    pub has_property: AmfOpaqueFn,
    pub get_property_count: AmfOpaqueFn,
    pub get_property_at: AmfOpaqueFn,
    pub clear: AmfOpaqueFn,
    pub add_to: AmfOpaqueFn,
    pub copy_to: AmfOpaqueFn,
    pub add_observer: AmfOpaqueFn,
    pub remove_observer: AmfOpaqueFn,
    pub terminate: unsafe extern "system" fn(this: *mut AmfContext) -> i32,
    pub init_dx9: AmfOpaqueFn,
    pub get_dx9_device: AmfOpaqueFn,
    pub lock_dx9: AmfOpaqueFn,
    pub unlock_dx9: AmfOpaqueFn,
    pub init_dx11: unsafe extern "system" fn(
        this: *mut AmfContext,
        dx11_device: *mut c_void,
        dx_version_required: i32,
    ) -> i32,
    pub get_dx11_device: AmfOpaqueFn,
    pub lock_dx11: AmfOpaqueFn,
    pub unlock_dx11: AmfOpaqueFn,
    pub init_opencl: AmfOpaqueFn,
    pub get_opencl_context: AmfOpaqueFn,
    pub get_opencl_command_queue: AmfOpaqueFn,
    pub get_opencl_device_id: AmfOpaqueFn,
    pub get_opencl_compute_factory: AmfOpaqueFn,
    pub init_opencl_ex: AmfOpaqueFn,
    pub lock_opencl: AmfOpaqueFn,
    pub unlock_opencl: AmfOpaqueFn,
    pub init_opengl: AmfOpaqueFn,
    pub get_opengl_context: AmfOpaqueFn,
    pub get_opengl_drawable: AmfOpaqueFn,
    pub lock_opengl: AmfOpaqueFn,
    pub unlock_opengl: AmfOpaqueFn,
    pub init_xv: AmfOpaqueFn,
    pub get_xv_device: AmfOpaqueFn,
    pub lock_xv: AmfOpaqueFn,
    pub unlock_xv: AmfOpaqueFn,
    pub init_gralloc: AmfOpaqueFn,
    pub get_gralloc_device: AmfOpaqueFn,
    pub lock_gralloc: AmfOpaqueFn,
    pub unlock_gralloc: AmfOpaqueFn,
    pub alloc_buffer: AmfOpaqueFn,
    pub alloc_surface: unsafe extern "system" fn(
        this: *mut AmfContext,
        mem_type: i32,
        format: i32,
        width: i32,
        height: i32,
        surface: *mut *mut AmfSurface,
    ) -> i32,
    pub alloc_audio_buffer: AmfOpaqueFn,
    pub create_buffer_from_host_native: AmfOpaqueFn,
    pub create_surface_from_host_native: AmfOpaqueFn,
    pub create_surface_from_dx9_native: AmfOpaqueFn,
    pub create_surface_from_dx11_native: unsafe extern "system" fn(
        this: *mut AmfContext,
        dx11_surface: *mut c_void,
        surface: *mut *mut AmfSurface,
        observer: *mut c_void,
    ) -> i32,
    pub create_surface_from_opengl_native: AmfOpaqueFn,
    pub create_surface_from_gralloc_native: AmfOpaqueFn,
    pub create_surface_from_opencl_native: AmfOpaqueFn,
    pub create_buffer_from_opencl_native: AmfOpaqueFn,
    pub get_compute: AmfOpaqueFn,
}

#[repr(C)]
pub struct AmfData {
    pub p_vtbl: *const AmfDataVtbl,
}

#[repr(C)]
pub struct AmfDataVtbl {
    pub acquire: unsafe extern "system" fn(this: *mut AmfData) -> isize,
    pub release: unsafe extern "system" fn(this: *mut AmfData) -> isize,
    pub query_interface: unsafe extern "system" fn(
        this: *mut AmfData,
        interface_id: *const AmfGuid,
        interface: *mut *mut c_void,
    ) -> i32,
    pub set_property: unsafe extern "system" fn(
        this: *mut AmfData,
        name: *const u16,
        value: AmfVariantStruct,
    ) -> i32,
    pub get_property: unsafe extern "system" fn(
        this: *mut AmfData,
        name: *const u16,
        value: *mut AmfVariantStruct,
    ) -> i32,
    pub has_property: AmfOpaqueFn,
    pub get_property_count: AmfOpaqueFn,
    pub get_property_at: AmfOpaqueFn,
    pub clear: AmfOpaqueFn,
    pub add_to: AmfOpaqueFn,
    pub copy_to: AmfOpaqueFn,
    pub add_observer: AmfOpaqueFn,
    pub remove_observer: AmfOpaqueFn,
    pub get_memory_type: AmfOpaqueFn,
    pub duplicate: AmfOpaqueFn,
    pub convert: AmfOpaqueFn,
    pub interop: AmfOpaqueFn,
    pub get_data_type: AmfOpaqueFn,
    pub is_reusable: AmfOpaqueFn,
    pub set_pts: AmfOpaqueFn,
    pub get_pts: AmfOpaqueFn,
    pub set_duration: AmfOpaqueFn,
    pub get_duration: AmfOpaqueFn,
}

#[repr(C)]
pub struct AmfBuffer {
    pub p_vtbl: *const AmfBufferVtbl,
}

#[repr(C)]
pub struct AmfBufferVtbl {
    pub acquire: unsafe extern "system" fn(this: *mut AmfBuffer) -> isize,
    pub release: unsafe extern "system" fn(this: *mut AmfBuffer) -> isize,
    pub query_interface: unsafe extern "system" fn(
        this: *mut AmfBuffer,
        interface_id: *const AmfGuid,
        interface: *mut *mut c_void,
    ) -> i32,
    pub set_property: unsafe extern "system" fn(
        this: *mut AmfBuffer,
        name: *const u16,
        value: AmfVariantStruct,
    ) -> i32,
    pub get_property: unsafe extern "system" fn(
        this: *mut AmfBuffer,
        name: *const u16,
        value: *mut AmfVariantStruct,
    ) -> i32,
    pub has_property: AmfOpaqueFn,
    pub get_property_count: AmfOpaqueFn,
    pub get_property_at: AmfOpaqueFn,
    pub clear: AmfOpaqueFn,
    pub add_to: AmfOpaqueFn,
    pub copy_to: AmfOpaqueFn,
    pub add_observer: AmfOpaqueFn,
    pub remove_observer: AmfOpaqueFn,
    pub get_memory_type: AmfOpaqueFn,
    pub duplicate: AmfOpaqueFn,
    pub convert: AmfOpaqueFn,
    pub interop: AmfOpaqueFn,
    pub get_data_type: AmfOpaqueFn,
    pub is_reusable: AmfOpaqueFn,
    pub set_pts: AmfOpaqueFn,
    pub get_pts: AmfOpaqueFn,
    pub set_duration: AmfOpaqueFn,
    pub get_duration: AmfOpaqueFn,
    pub set_size: unsafe extern "system" fn(this: *mut AmfBuffer, new_size: usize) -> i32,
    pub get_size: unsafe extern "system" fn(this: *mut AmfBuffer) -> usize,
    pub get_native: unsafe extern "system" fn(this: *mut AmfBuffer) -> *mut c_void,
    pub add_observer_buffer: AmfOpaqueFn,
    pub remove_observer_buffer: AmfOpaqueFn,
}

#[repr(C)]
pub struct AmfPlane {
    pub p_vtbl: *const AmfPlaneVtbl,
}

#[repr(C)]
pub struct AmfPlaneVtbl {
    pub acquire: unsafe extern "system" fn(this: *mut AmfPlane) -> isize,
    pub release: unsafe extern "system" fn(this: *mut AmfPlane) -> isize,
    pub query_interface: AmfOpaqueFn,
    pub get_type: AmfOpaqueFn,
    pub get_native: unsafe extern "system" fn(this: *mut AmfPlane) -> *mut c_void,
    pub get_pixel_size_in_bytes: AmfOpaqueFn,
    pub get_offset_x: AmfOpaqueFn,
    pub get_offset_y: AmfOpaqueFn,
    pub get_width: unsafe extern "system" fn(this: *mut AmfPlane) -> i32,
    pub get_height: unsafe extern "system" fn(this: *mut AmfPlane) -> i32,
    pub get_h_pitch: unsafe extern "system" fn(this: *mut AmfPlane) -> i32,
    pub get_v_pitch: AmfOpaqueFn,
    pub is_tiled: AmfOpaqueFn,
}

#[repr(C)]
pub struct AmfSurface {
    pub p_vtbl: *const AmfSurfaceVtbl,
}

#[repr(C)]
pub struct AmfSurfaceVtbl {
    pub acquire: unsafe extern "system" fn(this: *mut AmfSurface) -> isize,
    pub release: unsafe extern "system" fn(this: *mut AmfSurface) -> isize,
    pub query_interface: AmfOpaqueFn,
    pub set_property: unsafe extern "system" fn(
        this: *mut AmfSurface,
        name: *const u16,
        value: AmfVariantStruct,
    ) -> i32,
    pub get_property: unsafe extern "system" fn(
        this: *mut AmfSurface,
        name: *const u16,
        value: *mut AmfVariantStruct,
    ) -> i32,
    pub has_property: AmfOpaqueFn,
    pub get_property_count: AmfOpaqueFn,
    pub get_property_at: AmfOpaqueFn,
    pub clear: AmfOpaqueFn,
    pub add_to: AmfOpaqueFn,
    pub copy_to: AmfOpaqueFn,
    pub add_observer: AmfOpaqueFn,
    pub remove_observer: AmfOpaqueFn,
    pub get_memory_type: AmfOpaqueFn,
    pub duplicate: AmfOpaqueFn,
    pub convert: AmfOpaqueFn,
    pub interop: AmfOpaqueFn,
    pub get_data_type: AmfOpaqueFn,
    pub is_reusable: AmfOpaqueFn,
    pub set_pts: AmfOpaqueFn,
    pub get_pts: AmfOpaqueFn,
    pub set_duration: AmfOpaqueFn,
    pub get_duration: AmfOpaqueFn,
    pub get_format: AmfOpaqueFn,
    pub get_planes_count: AmfOpaqueFn,
    pub get_plane_at: unsafe extern "system" fn(this: *mut AmfSurface, index: usize) -> *mut AmfPlane,
    pub get_plane: AmfOpaqueFn,
    pub get_frame_type: AmfOpaqueFn,
    pub set_frame_type: AmfOpaqueFn,
    pub set_crop: AmfOpaqueFn,
    pub copy_surface_region: AmfOpaqueFn,
    pub add_observer_surface: AmfOpaqueFn,
    pub remove_observer_surface: AmfOpaqueFn,
}

#[repr(C)]
pub struct AmfComponent {
    pub p_vtbl: *const AmfComponentVtbl,
}

/// Win32 ABI layout (`#if defined(_WIN32)` places `GetPropertyInfo` at [14] and `GetPropertyInfoAt` at [15]).
#[repr(C)]
pub struct AmfComponentVtbl {
    pub acquire: unsafe extern "system" fn(this: *mut AmfComponent) -> isize,
    pub release: unsafe extern "system" fn(this: *mut AmfComponent) -> isize,
    pub query_interface: AmfOpaqueFn,
    pub set_property: unsafe extern "system" fn(
        this: *mut AmfComponent,
        name: *const u16,
        value: AmfVariantStruct,
    ) -> i32,
    pub get_property: unsafe extern "system" fn(
        this: *mut AmfComponent,
        name: *const u16,
        value: *mut AmfVariantStruct,
    ) -> i32,
    pub has_property: AmfOpaqueFn,
    pub get_property_count: AmfOpaqueFn,
    pub get_property_at: AmfOpaqueFn,
    pub clear: AmfOpaqueFn,
    pub add_to: AmfOpaqueFn,
    pub copy_to: AmfOpaqueFn,
    pub add_observer: AmfOpaqueFn,
    pub remove_observer: AmfOpaqueFn,
    pub get_properties_info_count: AmfOpaqueFn,
    pub get_property_info: AmfOpaqueFn,
    pub get_property_info_at: AmfOpaqueFn,
    pub validate_property: AmfOpaqueFn,
    pub init: unsafe extern "system" fn(
        this: *mut AmfComponent,
        format: i32,
        width: i32,
        height: i32,
    ) -> i32,
    pub re_init: unsafe extern "system" fn(this: *mut AmfComponent, width: i32, height: i32) -> i32,
    pub terminate: unsafe extern "system" fn(this: *mut AmfComponent) -> i32,
    pub drain: unsafe extern "system" fn(this: *mut AmfComponent) -> i32,
    pub flush: unsafe extern "system" fn(this: *mut AmfComponent) -> i32,
    pub submit_input: unsafe extern "system" fn(this: *mut AmfComponent, data: *mut AmfData) -> i32,
    pub query_output: unsafe extern "system" fn(
        this: *mut AmfComponent,
        data: *mut *mut AmfData,
    ) -> i32,
    pub get_context: AmfOpaqueFn,
    pub set_output_data_allocator_cb: AmfOpaqueFn,
    pub get_caps: AmfOpaqueFn,
    pub optimize: AmfOpaqueFn,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    use std::mem::{align_of, size_of};

    assert!(size_of::<AmfGuid>() == 16);
    assert!(size_of::<AmfSize>() == 8);
    assert!(size_of::<AmfRate>() == 8);
    assert!(size_of::<AmfVariantValue>() == 16);
    assert!(size_of::<AmfVariantStruct>() == 24);
    assert!(align_of::<AmfVariantStruct>() == 8);

    assert!(size_of::<AmfFactoryVtbl>() == 7 * 8);
    assert!(size_of::<AmfContextVtbl>() == 55 * 8);
    assert!(size_of::<AmfDataVtbl>() == 23 * 8);
    assert!(size_of::<AmfBufferVtbl>() == 28 * 8);
    assert!(size_of::<AmfSurfaceVtbl>() == 33 * 8);
    assert!(size_of::<AmfPlaneVtbl>() == 13 * 8);
    assert!(size_of::<AmfComponentVtbl>() == 28 * 8);
};

#[cfg(all(test, target_pointer_width = "64"))]
mod tests {
    use super::*;
    use std::mem::offset_of;

    #[test]
    fn amf_offsets_and_vtables_match_win32_headers() {
        assert_eq!(offset_of!(AmfVariantStruct, ty), 0);
        assert_eq!(offset_of!(AmfVariantStruct, val), 8);

        assert_eq!(offset_of!(AmfFactoryVtbl, create_context), 0 * 8);
        assert_eq!(offset_of!(AmfFactoryVtbl, create_component), 1 * 8);

        assert_eq!(offset_of!(AmfContextVtbl, release), 1 * 8);
        assert_eq!(offset_of!(AmfContextVtbl, terminate), 13 * 8);
        assert_eq!(offset_of!(AmfContextVtbl, init_dx11), 18 * 8);
        assert_eq!(offset_of!(AmfContextVtbl, alloc_surface), 44 * 8);
        assert_eq!(offset_of!(AmfContextVtbl, create_surface_from_dx11_native), 49 * 8);

        assert_eq!(offset_of!(AmfDataVtbl, release), 1 * 8);
        assert_eq!(offset_of!(AmfDataVtbl, query_interface), 2 * 8);
        assert_eq!(offset_of!(AmfDataVtbl, set_property), 3 * 8);
        assert_eq!(offset_of!(AmfDataVtbl, get_property), 4 * 8);

        assert_eq!(offset_of!(AmfBufferVtbl, get_size), 24 * 8);
        assert_eq!(offset_of!(AmfBufferVtbl, get_native), 25 * 8);

        assert_eq!(offset_of!(AmfSurfaceVtbl, set_property), 3 * 8);
        assert_eq!(offset_of!(AmfSurfaceVtbl, get_plane_at), 25 * 8);

        assert_eq!(offset_of!(AmfPlaneVtbl, get_native), 4 * 8);
        assert_eq!(offset_of!(AmfPlaneVtbl, get_width), 8 * 8);
        assert_eq!(offset_of!(AmfPlaneVtbl, get_height), 9 * 8);
        assert_eq!(offset_of!(AmfPlaneVtbl, get_h_pitch), 10 * 8);

        assert_eq!(offset_of!(AmfComponentVtbl, init), 17 * 8);
        assert_eq!(offset_of!(AmfComponentVtbl, terminate), 19 * 8);
        assert_eq!(offset_of!(AmfComponentVtbl, drain), 20 * 8);
        assert_eq!(offset_of!(AmfComponentVtbl, flush), 21 * 8);
        assert_eq!(offset_of!(AmfComponentVtbl, submit_input), 22 * 8);
        assert_eq!(offset_of!(AmfComponentVtbl, query_output), 23 * 8);

        let v = AmfVariantStruct::from_int64(42);
        assert_eq!(v.as_int64(), Some(42));
        assert_eq!(wide_str("abc"), vec![b'a' as u16, b'b' as u16, b'c' as u16, 0]);
    }
}
