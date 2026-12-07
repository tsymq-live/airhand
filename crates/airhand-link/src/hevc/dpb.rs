use super::bitstream::{
    nal_type, Pps, SliceHeader, Sps, DIAG_SCAN_4X4_X, DIAG_SCAN_4X4_Y, DIAG_SCAN_8X8_X,
    DIAG_SCAN_8X8_Y,
};
use super::dxva::{DxvaPicEntryHevc, DxvaPicParamsHevc, DxvaQmatrixHevc};

pub const MAX_DPB_SURFACES: usize = 20;

#[derive(Debug, Clone, Default)]
pub struct DpbSlot {
    pub poc: i32,
    pub decode_order: u64,
    pub short_ref: bool,
    pub long_ref: bool,
    pub output_pending: bool,
}

impl DpbSlot {
    #[inline]
    pub fn is_ref(&self) -> bool {
        self.short_ref || self.long_ref
    }

    #[inline]
    pub fn is_free(&self) -> bool {
        !self.short_ref && !self.long_ref && !self.output_pending
    }
}

pub struct DpbState {
    slots: [DpbSlot; MAX_DPB_SURFACES],
    feedback_number: u32,
    decode_seq: u64,
}

impl Default for DpbState {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| DpbSlot::default()),
            feedback_number: 0,
            decode_seq: 0,
        }
    }
}

impl DpbState {
    pub fn reset(&mut self) {
        for slot in &mut self.slots {
            *slot = DpbSlot::default();
        }
    }

    fn find_ref_by_poc(&self, poc: i32) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.is_ref() && s.poc == poc)
    }

    fn find_lt_ref(&self, poc_or_lsb: i32, msb_present: bool, max_poc_lsb: i32) -> Option<usize> {
        if msb_present {
            self.find_ref_by_poc(poc_or_lsb)
        } else {
            let mask = max_poc_lsb - 1;
            self.slots
                .iter()
                .position(|s| s.is_ref() && (s.poc & mask) == (poc_or_lsb & mask))
        }
    }

    fn bump_oldest_pending(&mut self) -> Option<u8> {
        let idx = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.output_pending)
            .min_by_key(|(_, s)| (s.poc, s.decode_order))
            .map(|(idx, _)| idx)?;
        self.slots[idx].output_pending = false;
        Some(idx as u8)
    }

    /// Flushes all pending frames in ascending POC order.
    pub fn drain_pending(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        while let Some(idx) = self.bump_oldest_pending() {
            out.push(idx);
        }
        out
    }

    /// Prepares DPB references and fills `DXVA_PicParams_HEVC` (+ optional `DXVA_Qmatrix_HEVC`)
    /// for the next picture. Returns `(curr_surface_idx, flush_before_decode, pic_params, qmatrix)`.
    pub fn start_picture(
        &mut self,
        sps: &Sps,
        pps: &Pps,
        sh: &SliceHeader,
    ) -> Option<(u8, Vec<u8>, DxvaPicParamsHevc, Option<DxvaQmatrixHevc>)> {
        let is_idr = nal_type::is_idr(sh.nal_unit_type);
        let is_bla = nal_type::is_bla(sh.nal_unit_type);
        let is_irap = nal_type::is_irap(sh.nal_unit_type);

        let mut flush_before = Vec::new();
        if is_idr || is_bla {
            if sh.no_output_of_prior_pics_flag {
                for s in &mut self.slots {
                    s.output_pending = false;
                }
            } else {
                flush_before = self.drain_pending();
            }
            for s in &mut self.slots {
                s.short_ref = false;
                s.long_ref = false;
            }
        }

        let mut st_curr_before = Vec::<usize>::new();
        let mut st_curr_after = Vec::<usize>::new();
        let mut lt_curr = Vec::<usize>::new();
        let mut keep_short = [false; MAX_DPB_SURFACES];
        let mut keep_long = [false; MAX_DPB_SURFACES];

        if !is_idr && !is_bla {
            if let Some(st_rps) = &sh.short_term_rps {
                for i in 0..st_rps.num_delta_pocs {
                    let ref_poc = sh.poc.wrapping_add(st_rps.delta_poc[i]);
                    if let Some(idx) = self.find_ref_by_poc(ref_poc) {
                        keep_short[idx] = true;
                        if (st_rps.used & (1u32 << i)) != 0 {
                            if i < st_rps.num_negative_pics {
                                st_curr_before.push(idx);
                            } else {
                                st_curr_after.push(idx);
                            }
                        }
                    }
                }
            }

            let max_poc_lsb = 1i32 << sps.log2_max_poc_lsb;
            for i in 0..sh.long_term_rps.nb_refs {
                if let Some(idx) = self.find_lt_ref(
                    sh.long_term_rps.poc[i],
                    sh.long_term_rps.poc_msb_present[i],
                    max_poc_lsb,
                ) {
                    keep_long[idx] = true;
                    if sh.long_term_rps.used[i] {
                        lt_curr.push(idx);
                    }
                }
            }

            for (i, slot) in self.slots.iter_mut().enumerate() {
                slot.short_ref = keep_short[i];
                slot.long_ref = keep_long[i];
            }
        }

        // Allocate a free DPB surface; if full, bump oldest pending frame first.
        let curr_idx = match self.slots.iter().position(|s| s.is_free()) {
            Some(idx) => idx,
            None => {
                if let Some(bumped) = self.bump_oldest_pending() {
                    flush_before.push(bumped);
                }
                self.slots.iter().position(|s| s.is_free())?
            }
        };

        // Mark current slot temporarily inactive as reference until finish_picture,
        // so it won't appear inside RefPicList.
        self.decode_seq += 1;
        self.slots[curr_idx] = DpbSlot {
            poc: sh.poc,
            decode_order: self.decode_seq,
            short_ref: false,
            long_ref: false,
            output_pending: false,
        };

        let mut pp = DxvaPicParamsHevc::default();
        pp.pic_width_in_min_cbs_y = sps.min_cb_width;
        pp.pic_height_in_min_cbs_y = sps.min_cb_height;
        pp.w_format_and_sequence_info_flags = u16::from(sps.chroma_format_idc & 0x03)
            | (u16::from(sps.separate_colour_plane_flag) << 2)
            | (u16::from(sps.bit_depth_luma_minus8 & 0x07) << 3)
            | (u16::from(sps.bit_depth_chroma_minus8 & 0x07) << 6)
            | (u16::from(sps.log2_max_poc_lsb.saturating_sub(4) & 0x0f) << 9);

        pp.curr_pic = DxvaPicEntryHevc::new(curr_idx as u8, false);
        pp.sps_max_dec_pic_buffering_minus1 = sps.sps_max_dec_pic_buffering_minus1;
        pp.log2_min_luma_coding_block_size_minus3 = sps.log2_min_luma_cb_size_minus3;
        pp.log2_diff_max_min_luma_coding_block_size = sps.log2_diff_max_min_luma_cb_size;
        pp.log2_min_transform_block_size_minus2 = sps.log2_min_tb_size_minus2;
        pp.log2_diff_max_min_transform_block_size = sps.log2_diff_max_min_tb_size;
        pp.max_transform_hierarchy_depth_inter = sps.max_transform_hierarchy_depth_inter;
        pp.max_transform_hierarchy_depth_intra = sps.max_transform_hierarchy_depth_intra;
        pp.num_short_term_ref_pic_sets = sps.st_rps.len() as u8;
        pp.num_long_term_ref_pics_sps = sps.lt_ref_pic_poc_lsb_sps.len() as u8;
        pp.num_ref_idx_l0_default_active_minus1 = pps.num_ref_idx_l0_default_active_minus1;
        pp.num_ref_idx_l1_default_active_minus1 = pps.num_ref_idx_l1_default_active_minus1;
        pp.init_qp_minus26 = pps.init_qp_minus26;
        if !sh.short_term_ref_pic_set_sps_flag && sh.short_term_rps.is_some() {
            pp.uc_num_delta_pocs_of_ref_rps_idx = sh.uc_num_delta_pocs_of_ref_rps_idx;
            pp.w_num_bits_for_short_term_rps_in_slice = sh.w_num_bits_for_short_term_rps_in_slice;
        }

        let pcm_luma = if sps.pcm_enabled {
            u32::from(sps.pcm_bit_depth_luma_minus1 & 0x0f)
        } else {
            0
        };
        let pcm_chroma = if sps.pcm_enabled {
            u32::from(sps.pcm_bit_depth_chroma_minus1 & 0x0f)
        } else {
            0
        };
        let pcm_min_cb = if sps.pcm_enabled {
            u32::from(sps.pcm_log2_min_cb_size_minus3 & 0x03)
        } else {
            0
        };
        let pcm_diff_cb = if sps.pcm_enabled {
            u32::from(sps.pcm_log2_diff_max_min_cb_size & 0x03)
        } else {
            0
        };
        pp.dw_coding_param_tool_flags = u32::from(sps.scaling_list_enabled)
            | (u32::from(sps.amp_enabled) << 1)
            | (u32::from(sps.sao_enabled) << 2)
            | (u32::from(sps.pcm_enabled) << 3)
            | (pcm_luma << 4)
            | (pcm_chroma << 8)
            | (pcm_min_cb << 12)
            | (pcm_diff_cb << 14)
            | (u32::from(sps.pcm_loop_filter_disabled) << 16)
            | (u32::from(sps.long_term_ref_pics_present) << 17)
            | (u32::from(sps.temporal_mvp_enabled) << 18)
            | (u32::from(sps.strong_intra_smoothing_enabled) << 19)
            | (u32::from(pps.dependent_slice_segments_enabled_flag) << 20)
            | (u32::from(pps.output_flag_present_flag) << 21)
            | (u32::from(pps.num_extra_slice_header_bits & 0x07) << 22)
            | (u32::from(pps.sign_data_hiding_enabled_flag) << 25)
            | (u32::from(pps.cabac_init_present_flag) << 26);

        let loop_across_tiles = pps.tiles_enabled_flag && pps.loop_filter_across_tiles_enabled_flag;
        pp.dw_coding_setting_picture_property_flags = u32::from(pps.constrained_intra_pred_flag)
            | (u32::from(pps.transform_skip_enabled_flag) << 1)
            | (u32::from(pps.cu_qp_delta_enabled_flag) << 2)
            | (u32::from(pps.pps_slice_chroma_qp_offsets_present_flag) << 3)
            | (u32::from(pps.weighted_pred_flag) << 4)
            | (u32::from(pps.weighted_bipred_flag) << 5)
            | (u32::from(pps.transquant_bypass_enabled_flag) << 6)
            | (u32::from(pps.tiles_enabled_flag) << 7)
            | (u32::from(pps.entropy_coding_sync_enabled_flag) << 8)
            | (u32::from(pps.uniform_spacing_flag) << 9)
            | (u32::from(loop_across_tiles) << 10)
            | (u32::from(pps.pps_loop_filter_across_slices_enabled_flag) << 11)
            | (u32::from(pps.deblocking_filter_override_enabled_flag) << 12)
            | (u32::from(pps.pps_deblocking_filter_disabled_flag) << 13)
            | (u32::from(pps.lists_modification_present_flag) << 14)
            | (u32::from(pps.slice_segment_header_extension_present_flag) << 15)
            | (u32::from(is_irap) << 16)
            | (u32::from(is_idr) << 17)
            | (u32::from(is_irap) << 18);

        pp.pps_cb_qp_offset = pps.pps_cb_qp_offset;
        pp.pps_cr_qp_offset = pps.pps_cr_qp_offset;
        if pps.tiles_enabled_flag {
            pp.num_tile_columns_minus1 = pps.num_tile_columns_minus1;
            pp.num_tile_rows_minus1 = pps.num_tile_rows_minus1;
            if !pps.uniform_spacing_flag {
                pp.column_width_minus1 = pps.column_width_minus1;
                pp.row_height_minus1 = pps.row_height_minus1;
            }
        }
        pp.diff_cu_qp_delta_depth = pps.diff_cu_qp_delta_depth;
        pp.pps_beta_offset_div2 = pps.pps_beta_offset_div2;
        pp.pps_tc_offset_div2 = pps.pps_tc_offset_div2;
        pp.log2_parallel_merge_level_minus2 = pps.log2_parallel_merge_level_minus2;
        pp.curr_pic_order_cnt_val = sh.poc;

        // Populate RefPicList[0..15] with active DPB references (other than curr_idx).
        let mut ref_idx = 0usize;
        for (slot_idx, slot) in self.slots.iter().enumerate() {
            if slot_idx == curr_idx || !slot.is_ref() {
                continue;
            }
            if ref_idx < 15 {
                pp.ref_pic_list[ref_idx] = DxvaPicEntryHevc::new(slot_idx as u8, slot.long_ref);
                pp.pic_order_cnt_val_list[ref_idx] = slot.poc;
                ref_idx += 1;
            }
        }

        let find_in_ref_pic_list = |surface_idx: usize| -> u8 {
            pp.ref_pic_list
                .iter()
                .position(|e| *e != DxvaPicEntryHevc::UNUSED && e.index() as usize == surface_idx)
                .map(|p| p as u8)
                .unwrap_or(0xff)
        };

        for (i, &surface_idx) in st_curr_before.iter().take(8).enumerate() {
            pp.ref_pic_set_st_curr_before[i] = find_in_ref_pic_list(surface_idx);
        }
        for (i, &surface_idx) in st_curr_after.iter().take(8).enumerate() {
            pp.ref_pic_set_st_curr_after[i] = find_in_ref_pic_list(surface_idx);
        }
        for (i, &surface_idx) in lt_curr.iter().take(8).enumerate() {
            pp.ref_pic_set_lt_curr[i] = find_in_ref_pic_list(surface_idx);
        }

        self.feedback_number = self.feedback_number.wrapping_add(1).max(1);
        pp.status_report_feedback_number = self.feedback_number;

        let qmatrix = if sps.scaling_list_enabled {
            Some(build_qmatrix(pps))
        } else {
            None
        };

        Some((curr_idx as u8, flush_before, pp, qmatrix))
    }

    /// Commits a decoded picture to the DPB and yields surface indices ready for display in POC order.
    pub fn finish_picture(
        &mut self,
        curr_idx: u8,
        pic_output_flag: bool,
        max_num_reorder_pics: u8,
    ) -> Vec<u8> {
        let idx = curr_idx as usize;
        if idx < MAX_DPB_SURFACES {
            self.slots[idx].short_ref = true;
            self.slots[idx].output_pending = pic_output_flag;
        }

        let mut out = Vec::new();
        let max_reorder = usize::from(max_num_reorder_pics);

        if max_reorder == 0 {
            // Immediate output in POC order (lowest POC first; for P/I-only IPPP streams this is curr_idx).
            while let Some(idx) = self.bump_oldest_pending() {
                out.push(idx);
            }
        } else {
            while self.slots.iter().filter(|s| s.output_pending).count() > max_reorder {
                if let Some(idx) = self.bump_oldest_pending() {
                    out.push(idx);
                } else {
                    break;
                }
            }
        }
        out
    }
}

fn build_qmatrix(pps: &Pps) -> DxvaQmatrixHevc {
    let sl = &pps.scaling_list;
    let mut qm = DxvaQmatrixHevc::default();
    for i in 0..6usize {
        for j in 0..16usize {
            let pos = 4 * usize::from(DIAG_SCAN_4X4_Y[j]) + usize::from(DIAG_SCAN_4X4_X[j]);
            qm.uc_scaling_lists0[i][j] = sl.sl[0][i][pos];
        }
        for j in 0..64usize {
            let pos = 8 * usize::from(DIAG_SCAN_8X8_Y[j]) + usize::from(DIAG_SCAN_8X8_X[j]);
            qm.uc_scaling_lists1[i][j] = sl.sl[1][i][pos];
            qm.uc_scaling_lists2[i][j] = sl.sl[2][i][pos];
            if i < 2 {
                qm.uc_scaling_lists3[i][j] = sl.sl[3][i * 3][pos];
            }
        }
        qm.uc_scaling_list_dc_coef_size_id2[i] = sl.sl_dc[0][i];
        if i < 2 {
            qm.uc_scaling_list_dc_coef_size_id3[i] = sl.sl_dc[1][i * 3];
        }
    }
    qm
}
