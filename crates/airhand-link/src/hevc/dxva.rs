use std::mem::{align_of, offset_of, size_of};

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DxvaPicEntryHevc {
    pub b_pic_entry: u8,
}

impl DxvaPicEntryHevc {
    pub const UNUSED: Self = Self { b_pic_entry: 0xff };

    #[inline]
    pub const fn new(index: u8, associated_flag: bool) -> Self {
        Self {
            b_pic_entry: (index & 0x7f) | ((associated_flag as u8) << 7),
        }
    }

    #[inline]
    pub const fn index(self) -> u8 {
        self.b_pic_entry & 0x7f
    }

    #[inline]
    pub const fn associated_flag(self) -> bool {
        (self.b_pic_entry & 0x80) != 0
    }
}

impl Default for DxvaPicEntryHevc {
    fn default() -> Self {
        Self::UNUSED
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DxvaPicParamsHevc {
    pub pic_width_in_min_cbs_y: u16,
    pub pic_height_in_min_cbs_y: u16,
    pub w_format_and_sequence_info_flags: u16,
    pub curr_pic: DxvaPicEntryHevc,
    pub sps_max_dec_pic_buffering_minus1: u8,
    pub log2_min_luma_coding_block_size_minus3: u8,
    pub log2_diff_max_min_luma_coding_block_size: u8,
    pub log2_min_transform_block_size_minus2: u8,
    pub log2_diff_max_min_transform_block_size: u8,
    pub max_transform_hierarchy_depth_inter: u8,
    pub max_transform_hierarchy_depth_intra: u8,
    pub num_short_term_ref_pic_sets: u8,
    pub num_long_term_ref_pics_sps: u8,
    pub num_ref_idx_l0_default_active_minus1: u8,
    pub num_ref_idx_l1_default_active_minus1: u8,
    pub init_qp_minus26: i8,
    pub uc_num_delta_pocs_of_ref_rps_idx: u8,
    pub w_num_bits_for_short_term_rps_in_slice: u16,
    pub reserved_bits2: u16,
    pub dw_coding_param_tool_flags: u32,
    pub dw_coding_setting_picture_property_flags: u32,
    pub pps_cb_qp_offset: i8,
    pub pps_cr_qp_offset: i8,
    pub num_tile_columns_minus1: u8,
    pub num_tile_rows_minus1: u8,
    pub column_width_minus1: [u16; 19],
    pub row_height_minus1: [u16; 21],
    pub diff_cu_qp_delta_depth: u8,
    pub pps_beta_offset_div2: i8,
    pub pps_tc_offset_div2: i8,
    pub log2_parallel_merge_level_minus2: u8,
    pub curr_pic_order_cnt_val: i32,
    pub ref_pic_list: [DxvaPicEntryHevc; 15],
    pub reserved_bits5: u8,
    pub pic_order_cnt_val_list: [i32; 15],
    pub ref_pic_set_st_curr_before: [u8; 8],
    pub ref_pic_set_st_curr_after: [u8; 8],
    pub ref_pic_set_lt_curr: [u8; 8],
    pub reserved_bits6: u16,
    pub reserved_bits7: u16,
    pub status_report_feedback_number: u32,
}

impl Default for DxvaPicParamsHevc {
    fn default() -> Self {
        Self {
            pic_width_in_min_cbs_y: 0,
            pic_height_in_min_cbs_y: 0,
            w_format_and_sequence_info_flags: 0,
            curr_pic: DxvaPicEntryHevc::UNUSED,
            sps_max_dec_pic_buffering_minus1: 0,
            log2_min_luma_coding_block_size_minus3: 0,
            log2_diff_max_min_luma_coding_block_size: 0,
            log2_min_transform_block_size_minus2: 0,
            log2_diff_max_min_transform_block_size: 0,
            max_transform_hierarchy_depth_inter: 0,
            max_transform_hierarchy_depth_intra: 0,
            num_short_term_ref_pic_sets: 0,
            num_long_term_ref_pics_sps: 0,
            num_ref_idx_l0_default_active_minus1: 0,
            num_ref_idx_l1_default_active_minus1: 0,
            init_qp_minus26: 0,
            uc_num_delta_pocs_of_ref_rps_idx: 0,
            w_num_bits_for_short_term_rps_in_slice: 0,
            reserved_bits2: 0,
            dw_coding_param_tool_flags: 0,
            dw_coding_setting_picture_property_flags: 0,
            pps_cb_qp_offset: 0,
            pps_cr_qp_offset: 0,
            num_tile_columns_minus1: 0,
            num_tile_rows_minus1: 0,
            column_width_minus1: [0; 19],
            row_height_minus1: [0; 21],
            diff_cu_qp_delta_depth: 0,
            pps_beta_offset_div2: 0,
            pps_tc_offset_div2: 0,
            log2_parallel_merge_level_minus2: 0,
            curr_pic_order_cnt_val: 0,
            ref_pic_list: [DxvaPicEntryHevc::UNUSED; 15],
            reserved_bits5: 0,
            pic_order_cnt_val_list: [0; 15],
            ref_pic_set_st_curr_before: [0xff; 8],
            ref_pic_set_st_curr_after: [0xff; 8],
            ref_pic_set_lt_curr: [0xff; 8],
            reserved_bits6: 0,
            reserved_bits7: 0,
            status_report_feedback_number: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DxvaQmatrixHevc {
    pub uc_scaling_lists0: [[u8; 16]; 6],
    pub uc_scaling_lists1: [[u8; 64]; 6],
    pub uc_scaling_lists2: [[u8; 64]; 6],
    pub uc_scaling_lists3: [[u8; 64]; 2],
    pub uc_scaling_list_dc_coef_size_id2: [u8; 6],
    pub uc_scaling_list_dc_coef_size_id3: [u8; 2],
}

impl Default for DxvaQmatrixHevc {
    fn default() -> Self {
        Self {
            uc_scaling_lists0: [[0; 16]; 6],
            uc_scaling_lists1: [[0; 64]; 6],
            uc_scaling_lists2: [[0; 64]; 6],
            uc_scaling_lists3: [[0; 64]; 2],
            uc_scaling_list_dc_coef_size_id2: [0; 6],
            uc_scaling_list_dc_coef_size_id3: [0; 2],
        }
    }
}

#[repr(C, packed(1))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DxvaSliceHevcShort {
    pub bs_nal_unit_data_location: u32,
    pub slice_bytes_in_buffer: u32,
    pub w_bad_slice_chopping: u16,
}

const _: () = {
    assert!(size_of::<DxvaPicEntryHevc>() == 1);
    assert!(size_of::<DxvaPicParamsHevc>() == 232);
    assert!(align_of::<DxvaPicParamsHevc>() == 4);
    assert!(size_of::<DxvaQmatrixHevc>() == 1000);
    assert!(align_of::<DxvaQmatrixHevc>() == 1);
    assert!(size_of::<DxvaSliceHevcShort>() == 10);
    assert!(align_of::<DxvaSliceHevcShort>() == 1);

    assert!(offset_of!(DxvaPicParamsHevc, w_format_and_sequence_info_flags) == 4);
    assert!(offset_of!(DxvaPicParamsHevc, curr_pic) == 6);
    assert!(offset_of!(DxvaPicParamsHevc, w_num_bits_for_short_term_rps_in_slice) == 20);
    assert!(offset_of!(DxvaPicParamsHevc, dw_coding_param_tool_flags) == 24);
    assert!(offset_of!(DxvaPicParamsHevc, dw_coding_setting_picture_property_flags) == 28);
    assert!(offset_of!(DxvaPicParamsHevc, column_width_minus1) == 36);
    assert!(offset_of!(DxvaPicParamsHevc, row_height_minus1) == 74);
    assert!(offset_of!(DxvaPicParamsHevc, curr_pic_order_cnt_val) == 120);
    assert!(offset_of!(DxvaPicParamsHevc, ref_pic_list) == 124);
    assert!(offset_of!(DxvaPicParamsHevc, reserved_bits5) == 139);
    assert!(offset_of!(DxvaPicParamsHevc, pic_order_cnt_val_list) == 140);
    assert!(offset_of!(DxvaPicParamsHevc, ref_pic_set_st_curr_before) == 200);
    assert!(offset_of!(DxvaPicParamsHevc, ref_pic_set_st_curr_after) == 208);
    assert!(offset_of!(DxvaPicParamsHevc, ref_pic_set_lt_curr) == 216);
    assert!(offset_of!(DxvaPicParamsHevc, status_report_feedback_number) == 228);
    assert!(offset_of!(DxvaSliceHevcShort, bs_nal_unit_data_location) == 0);
    assert!(offset_of!(DxvaSliceHevcShort, slice_bytes_in_buffer) == 4);
    assert!(offset_of!(DxvaSliceHevcShort, w_bad_slice_chopping) == 8);
};
