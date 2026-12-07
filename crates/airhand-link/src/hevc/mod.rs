pub mod bitstream;
pub mod dpb;
pub mod dxva;

use bitstream::{
    ebsp_to_rbsp, nal_type, parse_pps, parse_slice_header, parse_sps, split_annexb, HevcError, Pps,
    Sps,
};
use dpb::DpbState;
use dxva::{DxvaPicParamsHevc, DxvaQmatrixHevc, DxvaSliceHevcShort};

pub const MAX_HEVC_SLICES: usize = 256;

#[derive(Debug, Clone)]
pub struct FrameGeometry {
    pub coded_width: u32,
    pub coded_height: u32,
    pub display_width: u32,
    pub display_height: u32,
    pub crop_left: u32,
    pub crop_top: u32,
}

#[derive(Debug, Clone)]
pub struct PreparedPicture<'a> {
    pub nal_unit_type: u8,
    pub temporal_id: u8,
    pub poc: i32,
    pub pic_output_flag: bool,
    pub max_num_reorder_pics: u8,
    pub curr_surface_idx: u8,
    pub flush_before: Vec<u8>,
    pub reconfig_needed: bool,
    pub geometry: FrameGeometry,
    pub pic_params: DxvaPicParamsHevc,
    pub qmatrix: Option<DxvaQmatrixHevc>,
    pub slices: Vec<&'a [u8]>,
}

impl<'a> PreparedPicture<'a> {
    /// Required D3D11VA bitstream buffer size rounded up to a 128-byte boundary.
    pub fn aligned_bitstream_len(&self) -> usize {
        let raw: usize = self.slices.iter().map(|s| 3 + s.len()).sum();
        if raw == 0 {
            128
        } else {
            (raw + 127) & !127
        }
    }

    /// Writes `[0x00, 0x00, 0x01] || slice_ebsp` for each slice into `dst`, pads the tail with zeros
    /// to a 128-byte multiple, and returns `(bytes_written, slice_descriptors)`.
    pub fn write_dxva_bitstream(
        &self,
        dst: &mut [u8],
    ) -> Result<(usize, Vec<DxvaSliceHevcShort>), HevcError> {
        let needed = self.aligned_bitstream_len();
        if dst.len() < needed {
            return Err(HevcError::InvalidSyntax("D3D11VA bitstream buffer too small"));
        }
        if self.slices.is_empty() || self.slices.len() > MAX_HEVC_SLICES {
            return Err(HevcError::InvalidSyntax("invalid HEVC slice count"));
        }

        let mut offset = 0usize;
        let mut shorts = Vec::with_capacity(self.slices.len());
        for &ebsp in &self.slices {
            dst[offset] = 0;
            dst[offset + 1] = 0;
            dst[offset + 2] = 1;
            let start = offset + 3;
            dst[start..start + ebsp.len()].copy_from_slice(ebsp);
            let total = 3 + ebsp.len();
            shorts.push(DxvaSliceHevcShort {
                bs_nal_unit_data_location: offset as u32,
                slice_bytes_in_buffer: total as u32,
                w_bad_slice_chopping: 0,
            });
            offset += total;
        }

        let padding = (128 - (offset & 127)) & 127;
        if padding > 0 {
            dst[offset..offset + padding].fill(0);
            offset += padding;
            if let Some(last) = shorts.last_mut() {
                let prev = last.slice_bytes_in_buffer;
                last.slice_bytes_in_buffer = prev + padding as u32;
            }
        }

        Ok((offset, shorts))
    }
}

pub enum PrepareOutcome<'a> {
    Picture(PreparedPicture<'a>),
    NeedKeyFrame,
    NoVclSlices,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StreamFormat {
    width: u32,
    height: u32,
    bit_depth_luma_minus8: u8,
    chroma_format_idc: u8,
}

pub struct HevcDxvaParser {
    sps: [Option<Sps>; 16],
    pps: [Option<Pps>; 64],
    dpb: DpbState,
    prev_tid0_poc: i32,
    seen_irap: bool,
    skip_rasl_after_initial_cra: bool,
    active_format: Option<StreamFormat>,
}

impl Default for HevcDxvaParser {
    fn default() -> Self {
        Self::new()
    }
}

impl HevcDxvaParser {
    pub fn new() -> Self {
        Self {
            sps: std::array::from_fn(|_| None),
            pps: std::array::from_fn(|_| None),
            dpb: DpbState::default(),
            prev_tid0_poc: 0,
            seen_irap: false,
            skip_rasl_after_initial_cra: false,
            active_format: None,
        }
    }

    pub fn reset(&mut self) {
        self.dpb.reset();
        self.prev_tid0_poc = 0;
        self.seen_irap = false;
        self.skip_rasl_after_initial_cra = false;
        self.active_format = None;
    }

    pub fn prepare_access_unit<'a>(
        &mut self,
        annexb: &'a [u8],
    ) -> Result<PrepareOutcome<'a>, HevcError> {
        let nals = split_annexb(annexb);
        let mut slices: Vec<&'a [u8]> = Vec::new();
        let mut first_indep = None;

        for nal in nals {
            if nal.nuh_layer_id != 0 {
                continue;
            }
            match nal.nal_unit_type {
                nal_type::VPS | nal_type::AUD => {}
                nal_type::SPS => {
                    let rbsp = ebsp_to_rbsp(nal.ebsp);
                    let parsed = parse_sps(&rbsp)?;
                    let id = usize::from(parsed.sps_id);
                    self.sps[id] = Some(parsed);
                }
                nal_type::PPS => {
                    let rbsp = ebsp_to_rbsp(nal.ebsp);
                    let parsed = parse_pps(&rbsp, &self.sps)?;
                    let id = usize::from(parsed.pps_id);
                    self.pps[id] = Some(parsed);
                }
                t if nal_type::is_vcl(t) => {
                    if first_indep.is_none() {
                        let rbsp = ebsp_to_rbsp(nal.ebsp);
                        let sh = parse_slice_header(&nal, &rbsp, &self.sps, &self.pps, self.prev_tid0_poc)?;
                        if !sh.dependent_slice_segment_flag {
                            first_indep = Some(sh);
                        }
                    }
                    if slices.len() >= MAX_HEVC_SLICES {
                        return Err(HevcError::Unsupported("too many HEVC slices in access unit"));
                    }
                    slices.push(nal.ebsp);
                }
                _ => {}
            }
        }

        let Some(sh) = first_indep else {
            return Ok(PrepareOutcome::NoVclSlices);
        };

        let is_irap = nal_type::is_irap(sh.nal_unit_type);
        if !self.seen_irap {
            if !is_irap {
                return Ok(PrepareOutcome::NeedKeyFrame);
            }
            self.seen_irap = true;
            self.skip_rasl_after_initial_cra = sh.nal_unit_type == nal_type::CRA_NUT;
        } else if is_irap {
            self.skip_rasl_after_initial_cra = false;
        } else if self.skip_rasl_after_initial_cra && nal_type::is_rasl(sh.nal_unit_type) {
            return Ok(PrepareOutcome::NeedKeyFrame);
        } else if !nal_type::is_rasl(sh.nal_unit_type) && !nal_type::is_radl(sh.nal_unit_type) {
            self.skip_rasl_after_initial_cra = false;
        }

        let pps = self.pps[usize::from(sh.pps_id)]
            .as_ref()
            .ok_or(HevcError::MissingPps(sh.pps_id))?
            .clone();
        let sps = self.sps[usize::from(pps.sps_id)]
            .as_ref()
            .ok_or(HevcError::MissingSps(pps.sps_id))?
            .clone();

        if sps.chroma_format_idc != 1 || sps.bit_depth_luma_minus8 != 0 || sps.bit_depth_chroma_minus8 != 0 {
            return Err(HevcError::Unsupported("only 8-bit 4:2:0 Main profile HEVC is supported by NV12 D3D11VA"));
        }

        let fmt = StreamFormat {
            width: sps.width,
            height: sps.height,
            bit_depth_luma_minus8: sps.bit_depth_luma_minus8,
            chroma_format_idc: sps.chroma_format_idc,
        };
        let reconfig_needed = self.active_format != Some(fmt);
        let mut flush_on_reconfig = Vec::new();
        if reconfig_needed && self.active_format.is_some() {
            flush_on_reconfig = self.dpb.drain_pending();
            self.dpb.reset();
        }
        self.active_format = Some(fmt);

        let (curr_surface_idx, mut flush_before, pic_params, qmatrix) = self
            .dpb
            .start_picture(&sps, &pps, &sh)
            .ok_or(HevcError::InvalidSyntax("DPB surface pool exhausted"))?;
        if !flush_on_reconfig.is_empty() {
            flush_on_reconfig.extend(flush_before);
            flush_before = flush_on_reconfig;
        }

        Ok(PrepareOutcome::Picture(PreparedPicture {
            nal_unit_type: sh.nal_unit_type,
            temporal_id: sh.temporal_id,
            poc: sh.poc,
            pic_output_flag: sh.pic_output_flag,
            max_num_reorder_pics: sps.max_num_reorder_pics,
            curr_surface_idx,
            flush_before,
            reconfig_needed,
            geometry: FrameGeometry {
                coded_width: sps.width,
                coded_height: sps.height,
                display_width: sps.display_width(),
                display_height: sps.display_height(),
                crop_left: sps.conf_win_left,
                crop_top: sps.conf_win_top,
            },
            pic_params,
            qmatrix,
            slices,
        }))
    }

    /// Commits a decoded frame to DPB and updates `prev_tid0_poc`, returning DPB surface indices
    /// ready to be outputted in POC order.
    pub fn commit_picture(&mut self, pic: &PreparedPicture<'_>) -> Vec<u8> {
        if pic.temporal_id == 0
            && !nal_type::is_rasl(pic.nal_unit_type)
            && !nal_type::is_radl(pic.nal_unit_type)
            && !nal_type::is_sublayer_non_ref(pic.nal_unit_type)
        {
            self.prev_tid0_poc = pic.poc;
        }
        self.dpb
            .finish_picture(pic.curr_surface_idx, pic.pic_output_flag, pic.max_num_reorder_pics)
    }

    pub fn drain_pending(&mut self) -> Vec<u8> {
        self.dpb.drain_pending()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct BitWriter {
        bytes: Vec<u8>,
        cur_byte: u8,
        used_bits: u8,
    }

    impl BitWriter {
        fn new() -> Self {
            Self {
                bytes: Vec::new(),
                cur_byte: 0,
                used_bits: 0,
            }
        }

        fn write_bit(&mut self, b: bool) {
            self.cur_byte = (self.cur_byte << 1) | u8::from(b);
            self.used_bits += 1;
            if self.used_bits == 8 {
                self.bytes.push(self.cur_byte);
                self.cur_byte = 0;
                self.used_bits = 0;
            }
        }

        fn write_bits(&mut self, val: u32, n: usize) {
            for i in (0..n).rev() {
                self.write_bit(((val >> i) & 1) != 0);
            }
        }

        fn write_ue(&mut self, v: u32) {
            let code_num = u64::from(v) + 1;
            let len = 64 - code_num.leading_zeros() as usize;
            let lz = len - 1;
            for _ in 0..lz {
                self.write_bit(false);
            }
            self.write_bits(code_num as u32, len);
        }

        fn write_se(&mut self, v: i32) {
            let code = if v <= 0 {
                ((-i64::from(v)) * 2) as u32
            } else {
                (i64::from(v) * 2 - 1) as u32
            };
            self.write_ue(code);
        }

        fn finish_rbsp(mut self) -> Vec<u8> {
            self.write_bit(true);
            while self.used_bits != 0 {
                self.write_bit(false);
            }
            self.bytes
        }
    }

    fn make_nal(nal_type: u8, temporal_id: u8, rbsp: &[u8]) -> Vec<u8> {
        let mut out = vec![0x00, 0x00, 0x00, 0x01];
        out.push(nal_type << 1);
        out.push((temporal_id + 1).max(1));
        let mut zeros = 0u8;
        for &b in rbsp {
            if zeros == 2 && b <= 3 {
                out.push(0x03);
                zeros = 0;
            }
            out.push(b);
            if b == 0 {
                zeros = zeros.saturating_add(1).min(2);
            } else {
                zeros = 0;
            }
        }
        out
    }

    fn synth_sps(
        width: u32,
        height: u32,
        crop: Option<(u32, u32, u32, u32)>,
        log2_max_poc_lsb: u8,
        max_reorder: u32,
        include_sps_rps: bool,
        scaling_enabled: bool,
    ) -> Vec<u8> {
        let mut w = BitWriter::new();
        w.write_bits(0, 4); // vps_id
        w.write_bits(0, 3); // max_sub_layers_minus1 = 0
        w.write_bit(true); // temporal_id_nesting
        // PTL 96 bits (11 bytes + 1 byte level)
        for _ in 0..12 {
            w.write_bits(0, 8);
        }
        w.write_ue(0); // sps_id
        w.write_ue(1); // chroma_format_idc = 4:2:0
        w.write_ue(width);
        w.write_ue(height);
        if let Some((l, r, t, b)) = crop {
            w.write_bit(true);
            w.write_ue(l);
            w.write_ue(r);
            w.write_ue(t);
            w.write_ue(b);
        } else {
            w.write_bit(false);
        }
        w.write_ue(0); // bit_depth_luma_minus8
        w.write_ue(0); // bit_depth_chroma_minus8
        w.write_ue(u32::from(log2_max_poc_lsb - 4));
        w.write_bit(false); // sub_layer_ordering_info_present_flag
        w.write_ue(3); // max_dec_pic_buffering_minus1 = 3 (4 frames)
        w.write_ue(max_reorder);
        w.write_ue(0);
        w.write_ue(0); // log2_min_luma_cb_size_minus3 = 0 -> min_cb=8
        w.write_ue(3); // diff max/min cb = 3 -> CTB=64
        w.write_ue(0); // min_tb = 4
        w.write_ue(3); // diff max/min tb = 3 -> max_tb=32
        w.write_ue(2); // max_transform_hierarchy_depth_inter
        w.write_ue(2); // max_transform_hierarchy_depth_intra
        w.write_bit(scaling_enabled);
        if scaling_enabled {
            w.write_bit(false); // use default scaling lists
        }
        w.write_bit(true); // amp
        w.write_bit(true); // sao
        w.write_bit(false); // pcm
        if include_sps_rps {
            w.write_ue(2); // nb_st_rps = 2
            // RPS 0: delta_poc = [-1], used=1
            w.write_ue(1);
            w.write_ue(0);
            w.write_ue(0);
            w.write_bit(true);
            // RPS 1 (predicted from RPS 0): delta_rps_sign=0, abs_delta_rps=1 (+1), i=0 (-1+1=0?! wait: -1+0?), test explicit RPS 1:
            w.write_bit(false); // inter_ref_pic_set_prediction_flag = 0
            w.write_ue(2); // num_negative = 2
            w.write_ue(0); // num_positive = 0
            w.write_ue(0); // -1
            w.write_bit(true);
            w.write_ue(0); // -2
            w.write_bit(true);
        } else {
            w.write_ue(0);
        }
        w.write_bit(false); // long_term_ref_pics_present
        w.write_bit(true); // temporal_mvp
        w.write_bit(true); // strong_intra_smoothing
        let rbsp = w.finish_rbsp();
        make_nal(nal_type::SPS, 0, &rbsp)
    }

    fn synth_pps() -> Vec<u8> {
        let mut w = BitWriter::new();
        w.write_ue(0); // pps_id
        w.write_ue(0); // sps_id
        w.write_bit(false); // dependent_slice_segments
        w.write_bit(false); // output_flag_present
        w.write_bits(0, 3); // num_extra_slice_header_bits
        w.write_bit(false); // sign_data_hiding
        w.write_bit(true); // cabac_init_present
        w.write_ue(0); // l0 active - 1
        w.write_ue(0); // l1 active - 1
        w.write_se(-2); // init_qp_minus26
        w.write_bit(false); // constrained_intra_pred
        w.write_bit(false); // transform_skip
        w.write_bit(true); // cu_qp_delta
        w.write_ue(0); // diff_cu_qp_delta_depth
        w.write_se(1); // cb_qp_offset
        w.write_se(-1); // cr_qp_offset
        w.write_bit(false); // slice_chroma_qp_offsets
        w.write_bit(false); // weighted_pred
        w.write_bit(false); // weighted_bipred
        w.write_bit(false); // transquant_bypass
        w.write_bit(false); // tiles
        w.write_bit(false); // wpp
        w.write_bit(true); // loop_filter_across_slices
        w.write_bit(false); // deblocking_filter_control_present
        w.write_bit(false); // pps_scaling_list_data_present
        w.write_bit(false); // lists_modification_present
        w.write_ue(0); // log2_parallel_merge_level_minus2
        w.write_bit(false); // slice_segment_header_extension
        make_nal(nal_type::PPS, 0, &w.finish_rbsp())
    }

    fn synth_idr_slice() -> Vec<u8> {
        let mut w = BitWriter::new();
        w.write_bit(true); // first_slice_segment_in_pic
        w.write_bit(false); // no_output_of_prior_pics
        w.write_ue(0); // pps_id
        w.write_ue(2); // I slice
        make_nal(nal_type::IDR_W_RADL, 0, &w.finish_rbsp())
    }

    fn synth_trail_slice_sps_rps(poc_lsb: u32, log2_max_poc_lsb: u8, sps_rps_count: usize, rps_idx: u32) -> Vec<u8> {
        let mut w = BitWriter::new();
        w.write_bit(true); // first_slice_segment_in_pic
        w.write_ue(0); // pps_id
        w.write_ue(1); // P slice
        w.write_bits(poc_lsb, usize::from(log2_max_poc_lsb));
        w.write_bit(true); // short_term_ref_pic_set_sps_flag = 1
        let bits = bitstream::ceil_log2(sps_rps_count);
        if bits > 0 {
            w.write_bits(rps_idx, bits);
        }
        make_nal(nal_type::TRAIL_R, 0, &w.finish_rbsp())
    }

    fn synth_trail_slice_inline_rps(
        poc_lsb: u32,
        log2_max_poc_lsb: u8,
        has_sps_rps: bool,
        delta_pocs_neg: &[u32],
        delta_pocs_pos: &[u32],
    ) -> (Vec<u8>, u16) {
        let mut w = BitWriter::new();
        w.write_bit(true); // first_slice_segment_in_pic
        w.write_ue(0); // pps_id
        w.write_ue(if delta_pocs_pos.is_empty() { 1 } else { 0 });
        w.write_bits(poc_lsb, usize::from(log2_max_poc_lsb));
        w.write_bit(false); // short_term_ref_pic_set_sps_flag = 0

        let mut st_w = BitWriter::new();
        if has_sps_rps {
            st_w.write_bit(false); // inter_ref_pic_set_prediction_flag = 0
        }
        st_w.write_ue(delta_pocs_neg.len() as u32);
        st_w.write_ue(delta_pocs_pos.len() as u32);
        for &d_m1 in delta_pocs_neg {
            st_w.write_ue(d_m1);
            st_w.write_bit(true);
        }
        for &d_m1 in delta_pocs_pos {
            st_w.write_ue(d_m1);
            st_w.write_bit(true);
        }
        let st_bits = st_w.bytes.len() * 8 + usize::from(st_w.used_bits);

        if has_sps_rps {
            w.write_bit(false); // inter_ref_pic_set_prediction_flag = 0
        }
        w.write_ue(delta_pocs_neg.len() as u32);
        w.write_ue(delta_pocs_pos.len() as u32);
        for &d_m1 in delta_pocs_neg {
            w.write_ue(d_m1);
            w.write_bit(true);
        }
        for &d_m1 in delta_pocs_pos {
            w.write_ue(d_m1);
            w.write_bit(true);
        }
        (make_nal(nal_type::TRAIL_R, 0, &w.finish_rbsp()), st_bits as u16)
    }

    #[test]
    fn skips_p_frame_before_irap_and_decodes_idr_with_crop() {
        let mut parser = HevcDxvaParser::new();
        let mut au = synth_sps(1920, 1088, Some((0, 0, 0, 4)), 8, 0, true, false);
        au.extend_from_slice(&synth_pps());
        au.extend_from_slice(&synth_trail_slice_sps_rps(1, 8, 2, 0));

        assert!(matches!(parser.prepare_access_unit(&au).unwrap(), PrepareOutcome::NeedKeyFrame));

        let mut idr_au = synth_sps(1920, 1088, Some((0, 0, 0, 4)), 8, 0, true, false);
        idr_au.extend_from_slice(&synth_pps());
        idr_au.extend_from_slice(&synth_idr_slice());

        let PrepareOutcome::Picture(pic) = parser.prepare_access_unit(&idr_au).unwrap() else {
            panic!("expected Picture for IDR");
        };
        assert_eq!(pic.geometry.coded_width, 1920);
        assert_eq!(pic.geometry.coded_height, 1088);
        assert_eq!(pic.geometry.display_width, 1920);
        assert_eq!(pic.geometry.display_height, 1080); // 4 * SubHeightC(2) = 8 -> 1088 - 8 = 1080
        assert_eq!(pic.poc, 0);
        assert!(pic.reconfig_needed);
        assert_eq!(pic.pic_params.pic_width_in_min_cbs_y, 240);
        assert_eq!(pic.pic_params.pic_height_in_min_cbs_y, 136);
        assert_eq!(pic.pic_params.curr_pic.index(), pic.curr_surface_idx);
        assert_eq!(pic.pic_params.init_qp_minus26, -2);
        assert!(pic.qmatrix.is_none());

        let mut buf = vec![0xffu8; pic.aligned_bitstream_len()];
        let (written, shorts) = pic.write_dxva_bitstream(&mut buf).unwrap();
        assert_eq!(written % 128, 0);
        assert_eq!(shorts.len(), 1);
        let nal_loc = shorts[0].bs_nal_unit_data_location;
        assert_eq!(nal_loc, 0);
        let padded_slice_bytes = shorts[0].slice_bytes_in_buffer;
        assert_eq!(padded_slice_bytes as usize, written);
        assert_eq!(&buf[..3], &[0, 0, 1]);

        let ready = parser.commit_picture(&pic);
        assert_eq!(ready, vec![pic.curr_surface_idx]);
    }

    #[test]
    fn tracks_ref_pic_list_indirection_inline_rps_bits_and_poc_wrap() {
        let mut parser = HevcDxvaParser::new();
        let mut idr = synth_sps(1280, 720, None, 4, 0, true, true);
        idr.extend_from_slice(&synth_pps());
        idr.extend_from_slice(&synth_idr_slice());

        let PrepareOutcome::Picture(p0) = parser.prepare_access_unit(&idr).unwrap() else {
            panic!("expected IDR");
        };
        assert!(p0.qmatrix.is_some());
        let idr_surf = p0.curr_surface_idx;
        parser.commit_picture(&p0);

        // POC 1..16 (tests log2_max_poc_lsb = 4 -> max_poc_lsb = 16 wrap at 16!)
        let mut last_surf = idr_surf;
        for step in 1..=16u32 {
            let poc_lsb = step & 0x0f;
            let p_slice = synth_trail_slice_sps_rps(poc_lsb, 4, 2, 0);
            let PrepareOutcome::Picture(p) = parser.prepare_access_unit(&p_slice).unwrap() else {
                panic!("expected P frame at step {step}");
            };
            assert_eq!(p.poc, step as i32);
            // Using SPS ST-RPS means DXVA wNumBitsForShortTermRPSInSlice MUST be 0!
            assert_eq!(p.pic_params.w_num_bits_for_short_term_rps_in_slice, 0);
            // Reference index 0 in StCurrBefore MUST resolve to index inside RefPicList matching `last_surf`!
            let rpl_idx = usize::from(p.pic_params.ref_pic_set_st_curr_before[0]);
            assert!(rpl_idx < 15);
            assert_eq!(p.pic_params.ref_pic_list[rpl_idx].index(), last_surf);
            assert_eq!(p.pic_params.pic_order_cnt_val_list[rpl_idx], (step - 1) as i32);
            last_surf = p.curr_surface_idx;
            parser.commit_picture(&p);
        }

        // Now test inline ST-RPS bit measurement at step 17 (POC 17, refs -1 (16) and -2 (15))
        let (inline_slice, expected_bits) = synth_trail_slice_inline_rps(17 & 0x0f, 4, true, &[0, 0], &[]);
        let PrepareOutcome::Picture(p17) = parser.prepare_access_unit(&inline_slice).unwrap() else {
            panic!("expected inline ST-RPS P frame");
        };
        assert_eq!(p17.poc, 17);
        assert_eq!(p17.pic_params.w_num_bits_for_short_term_rps_in_slice, expected_bits);
        assert_ne!(p17.pic_params.ref_pic_set_st_curr_before[0], 0xff);
        assert_ne!(p17.pic_params.ref_pic_set_st_curr_before[1], 0xff);
        let idx0 = usize::from(p17.pic_params.ref_pic_set_st_curr_before[0]);
        let idx1 = usize::from(p17.pic_params.ref_pic_set_st_curr_before[1]);
        assert_eq!(p17.pic_params.pic_order_cnt_val_list[idx0], 16);
        assert_eq!(p17.pic_params.pic_order_cnt_val_list[idx1], 15);
    }

    #[test]
    fn reorders_b_frames_by_poc() {
        let mut parser = HevcDxvaParser::new();
        let mut idr = synth_sps(640, 360, None, 8, 1, false, false);
        idr.extend_from_slice(&synth_pps());
        idr.extend_from_slice(&synth_idr_slice());
        let PrepareOutcome::Picture(p0) = parser.prepare_access_unit(&idr).unwrap() else {
            panic!("expected IDR");
        };
        let out0 = parser.commit_picture(&p0);
        // With max_num_reorder_pics == 1, P0 is held until second frame completes!
        assert!(out0.is_empty());

        // Encode P frame POC=2 referencing POC=0 (-2 -> delta_m1 = 1)
        let (p2_bytes, _) = synth_trail_slice_inline_rps(2, 8, false, &[1], &[]);
        let PrepareOutcome::Picture(p2) = parser.prepare_access_unit(&p2_bytes).unwrap() else {
            panic!("expected P2");
        };
        let out2 = parser.commit_picture(&p2);
        // P0 (poc=0) emitted now!
        assert_eq!(out2, vec![p0.curr_surface_idx]);

        // Encode B frame POC=1 referencing POC=0 (-1 -> 0) and POC=2 (+1 -> 0)
        let (b1_bytes, _) = synth_trail_slice_inline_rps(1, 8, false, &[0], &[0]);
        let PrepareOutcome::Picture(b1) = parser.prepare_access_unit(&b1_bytes).unwrap() else {
            panic!("expected B1");
        };
        assert_ne!(b1.pic_params.ref_pic_set_st_curr_before[0], 0xff);
        assert_ne!(b1.pic_params.ref_pic_set_st_curr_after[0], 0xff);
        let out_b1 = parser.commit_picture(&b1);
        // B1 (poc=1) emitted BEFORE P2 (poc=2)!
        assert_eq!(out_b1, vec![b1.curr_surface_idx]);
        assert_eq!(parser.drain_pending(), vec![p2.curr_surface_idx]);
    }
}
