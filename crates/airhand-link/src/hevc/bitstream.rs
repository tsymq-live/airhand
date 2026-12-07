use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HevcError {
    UnexpectedEof,
    InvalidSyntax(&'static str),
    MissingSps(u8),
    MissingPps(u8),
    Unsupported(&'static str),
}

impl fmt::Display for HevcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEof => write!(f, "unexpected end of HEVC bitstream"),
            Self::InvalidSyntax(msg) => write!(f, "invalid HEVC syntax: {msg}"),
            Self::MissingSps(id) => write!(f, "missing HEVC SPS id {id}"),
            Self::MissingPps(id) => write!(f, "missing HEVC PPS id {id}"),
            Self::Unsupported(msg) => write!(f, "unsupported HEVC stream feature: {msg}"),
        }
    }
}

impl std::error::Error for HevcError {}

pub mod nal_type {
    pub const TRAIL_N: u8 = 0;
    pub const TRAIL_R: u8 = 1;
    pub const TSA_N: u8 = 2;
    pub const TSA_R: u8 = 3;
    pub const STSA_N: u8 = 4;
    pub const STSA_R: u8 = 5;
    pub const RADL_N: u8 = 6;
    pub const RADL_R: u8 = 7;
    pub const RASL_N: u8 = 8;
    pub const RASL_R: u8 = 9;
    pub const BLA_W_LP: u8 = 16;
    pub const BLA_W_RADL: u8 = 17;
    pub const BLA_N_LP: u8 = 18;
    pub const IDR_W_RADL: u8 = 19;
    pub const IDR_N_LP: u8 = 20;
    pub const CRA_NUT: u8 = 21;
    pub const VPS: u8 = 32;
    pub const SPS: u8 = 33;
    pub const PPS: u8 = 34;
    pub const AUD: u8 = 35;

    #[inline]
    pub const fn is_vcl(t: u8) -> bool {
        t <= 31
    }

    #[inline]
    pub const fn is_idr(t: u8) -> bool {
        t == IDR_W_RADL || t == IDR_N_LP
    }

    #[inline]
    pub const fn is_bla(t: u8) -> bool {
        t == BLA_W_LP || t == BLA_W_RADL || t == BLA_N_LP
    }

    #[inline]
    pub const fn is_irap(t: u8) -> bool {
        t >= 16 && t <= 23
    }

    #[inline]
    pub const fn is_rasl(t: u8) -> bool {
        t == RASL_N || t == RASL_R
    }

    #[inline]
    pub const fn is_radl(t: u8) -> bool {
        t == RADL_N || t == RADL_R
    }

    #[inline]
    pub const fn is_sublayer_non_ref(t: u8) -> bool {
        matches!(t, TRAIL_N | TSA_N | STSA_N | RADL_N | RASL_N)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct NalUnit<'a> {
    pub nal_unit_type: u8,
    pub nuh_layer_id: u8,
    pub nuh_temporal_id_plus1: u8,
    pub ebsp: &'a [u8],
}

/// Splits an Annex-B HEVC byte stream into individual NAL units (`ebsp` excludes the start code prefix
/// and trailing zero padding bytes, while keeping emulation-prevention `0x03` bytes intact for DXVA).
pub fn split_annexb(data: &[u8]) -> Vec<NalUnit<'_>> {
    let mut out = Vec::new();
    let mut i = 0;
    let len = data.len();

    let find_start_code = |mut pos: usize| -> Option<usize> {
        while pos + 2 < len {
            if data[pos] == 0 && data[pos + 1] == 0 && data[pos + 2] == 1 {
                return Some(pos);
            }
            pos += 1;
        }
        None
    };

    while let Some(sc) = find_start_code(i) {
        let start = sc + 3;
        let next = find_start_code(start);
        let mut end = next.unwrap_or(len);
        while end > start && data[end - 1] == 0 {
            end -= 1;
        }
        if end - start >= 2 {
            let ebsp = &data[start..end];
            let b0 = ebsp[0];
            let b1 = ebsp[1];
            let nal_unit_type = (b0 >> 1) & 0x3f;
            let nuh_layer_id = ((b0 & 0x01) << 5) | ((b1 >> 3) & 0x1f);
            let nuh_temporal_id_plus1 = b1 & 0x07;
            out.push(NalUnit {
                nal_unit_type,
                nuh_layer_id,
                nuh_temporal_id_plus1,
                ebsp,
            });
        }
        match next {
            Some(pos) => i = pos,
            None => break,
        }
    }

    out
}

/// Converts a NAL unit EBSP (starting with the 2-byte NAL header) into the RBSP payload after the 2-byte header.
pub fn ebsp_to_rbsp(ebsp: &[u8]) -> Vec<u8> {
    if ebsp.len() <= 2 {
        return Vec::new();
    }
    let body = &ebsp[2..];
    let mut rbsp = Vec::with_capacity(body.len());
    let mut zeros = 0u8;
    for &b in body {
        if zeros == 2 && b == 3 {
            zeros = 0;
            continue;
        }
        rbsp.push(b);
        if b == 0 {
            zeros = zeros.saturating_add(1).min(2);
        } else {
            zeros = 0;
        }
    }
    rbsp
}

pub struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
    total_bits: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            bit_pos: 0,
            total_bits: data.len() * 8,
        }
    }

    #[inline]
    pub fn bits_read(&self) -> usize {
        self.bit_pos
    }

    #[inline]
    pub fn bits_left(&self) -> usize {
        self.total_bits.saturating_sub(self.bit_pos)
    }

    #[inline]
    pub fn read_bit(&mut self) -> Result<bool, HevcError> {
        if self.bit_pos >= self.total_bits {
            return Err(HevcError::UnexpectedEof);
        }
        let byte = self.data[self.bit_pos >> 3];
        let shift = 7 - (self.bit_pos & 7);
        self.bit_pos += 1;
        Ok(((byte >> shift) & 1) != 0)
    }

    pub fn read_bits(&mut self, n: usize) -> Result<u32, HevcError> {
        if n > 32 {
            return Err(HevcError::InvalidSyntax("read_bits > 32"));
        }
        if n == 0 {
            return Ok(0);
        }
        if self.bit_pos + n > self.total_bits {
            return Err(HevcError::UnexpectedEof);
        }
        let mut val = 0u64;
        for _ in 0..n {
            let bit = u64::from(self.read_bit()?);
            val = (val << 1) | bit;
        }
        Ok(val as u32)
    }

    pub fn skip_bits(&mut self, n: usize) -> Result<(), HevcError> {
        if self.bit_pos.saturating_add(n) > self.total_bits {
            return Err(HevcError::UnexpectedEof);
        }
        self.bit_pos += n;
        Ok(())
    }

    pub fn read_ue(&mut self) -> Result<u32, HevcError> {
        let mut lz = 0usize;
        while !self.read_bit()? {
            lz += 1;
            if lz > 31 {
                return Err(HevcError::InvalidSyntax("exp-golomb overflow"));
            }
        }
        if lz == 0 {
            return Ok(0);
        }
        let suffix = self.read_bits(lz)? as u64;
        let val = ((1u64 << lz) - 1) + suffix;
        u32::try_from(val).map_err(|_| HevcError::InvalidSyntax("ue(v) exceeds u32"))
    }

    pub fn read_se(&mut self) -> Result<i32, HevcError> {
        let v = self.read_ue()? as u64;
        let mag = ((v + 1) >> 1) as i64;
        let signed = if (v & 1) == 1 { mag } else { -mag };
        i32::try_from(signed).map_err(|_| HevcError::InvalidSyntax("se(v) exceeds i32"))
    }
}

#[inline]
pub fn ceil_log2(n: usize) -> usize {
    if n <= 1 {
        0
    } else {
        (usize::BITS - (n - 1).leading_zeros()) as usize
    }
}

// ITU-T H.265 Table 7-5 / Table 7-6 default scaling lists (raster scan order 8x8)
const DEFAULT_SCALING_LIST_INTRA: [u8; 64] = [
    16, 16, 16, 16, 17, 18, 21, 24,
    16, 16, 16, 16, 17, 19, 22, 25,
    16, 16, 17, 18, 20, 22, 25, 29,
    16, 16, 18, 21, 24, 27, 31, 36,
    17, 17, 20, 24, 30, 35, 41, 47,
    18, 19, 22, 27, 35, 44, 54, 65,
    21, 22, 25, 31, 41, 54, 70, 88,
    24, 25, 29, 36, 47, 65, 88, 115,
];

const DEFAULT_SCALING_LIST_INTER: [u8; 64] = [
    16, 16, 16, 16, 17, 18, 20, 24,
    16, 16, 16, 17, 18, 20, 24, 25,
    16, 16, 17, 18, 20, 24, 25, 28,
    16, 17, 18, 20, 24, 25, 28, 33,
    17, 18, 20, 24, 25, 28, 33, 41,
    18, 20, 24, 25, 28, 33, 41, 54,
    20, 24, 25, 28, 33, 41, 54, 71,
    24, 25, 28, 33, 41, 54, 71, 91,
];

pub const DIAG_SCAN_4X4_X: [u8; 16] = [
    0, 0, 1, 0, 1, 2, 0, 1, 2, 3, 1, 2, 3, 2, 3, 3,
];
pub const DIAG_SCAN_4X4_Y: [u8; 16] = [
    0, 1, 0, 2, 1, 0, 3, 2, 1, 0, 3, 2, 1, 3, 2, 3,
];
pub const DIAG_SCAN_8X8_X: [u8; 64] = [
    0, 0, 1, 0, 1, 2, 0, 1, 2, 3, 0, 1, 2, 3, 4, 0,
    1, 2, 3, 4, 5, 0, 1, 2, 3, 4, 5, 6, 0, 1, 2, 3,
    4, 5, 6, 7, 1, 2, 3, 4, 5, 6, 7, 2, 3, 4, 5, 6,
    7, 3, 4, 5, 6, 7, 4, 5, 6, 7, 5, 6, 7, 6, 7, 7,
];
pub const DIAG_SCAN_8X8_Y: [u8; 64] = [
    0, 1, 0, 2, 1, 0, 3, 2, 1, 0, 4, 3, 2, 1, 0, 5,
    4, 3, 2, 1, 0, 6, 5, 4, 3, 2, 1, 0, 7, 6, 5, 4,
    3, 2, 1, 0, 7, 6, 5, 4, 3, 2, 1, 7, 6, 5, 4, 3,
    2, 7, 6, 5, 4, 3, 7, 6, 5, 4, 7, 6, 5, 7, 6, 7,
];

#[derive(Debug, Clone)]
pub struct ScalingList {
    pub sl: [[[u8; 64]; 6]; 4],
    pub sl_dc: [[u8; 6]; 2],
}

impl Default for ScalingList {
    fn default() -> Self {
        Self::default_hevc()
    }
}

impl ScalingList {
    pub fn default_hevc() -> Self {
        let mut sl = [[[0u8; 64]; 6]; 4];
        let mut sl_dc = [[16u8; 6]; 2];
        for m in 0..6 {
            sl[0][m][..16].fill(16);
            sl_dc[0][m] = 16;
            sl_dc[1][m] = 16;
        }
        for size_id in 1..4 {
            for m in 0..3 {
                sl[size_id][m].copy_from_slice(&DEFAULT_SCALING_LIST_INTRA);
            }
            for m in 3..6 {
                sl[size_id][m].copy_from_slice(&DEFAULT_SCALING_LIST_INTER);
            }
        }
        Self { sl, sl_dc }
    }
}

fn parse_scaling_list_data(r: &mut BitReader<'_>, chroma_format_idc: u8) -> Result<ScalingList, HevcError> {
    let mut sl = ScalingList::default_hevc();
    for size_id in 0..4usize {
        let step = if size_id == 3 { 3 } else { 1 };
        let mut matrix_id = 0usize;
        while matrix_id < 6 {
            let pred_mode_flag = r.read_bit()?;
            if !pred_mode_flag {
                let delta = r.read_ue()? as usize;
                if delta > 0 {
                    let scaled_delta = delta * step;
                    if matrix_id < scaled_delta {
                        return Err(HevcError::InvalidSyntax("invalid scaling_list_pred_matrix_id_delta"));
                    }
                    let src_idx = matrix_id - scaled_delta;
                    let copy_len = if size_id > 0 { 64 } else { 16 };
                    let (left, right) = sl.sl[size_id].split_at_mut(matrix_id);
                    right[0][..copy_len].copy_from_slice(&left[src_idx][..copy_len]);
                    if size_id > 1 {
                        sl.sl_dc[size_id - 2][matrix_id] = sl.sl_dc[size_id - 2][src_idx];
                    }
                }
            } else {
                let mut next_coef: i32 = 8;
                let coef_num = 64.min(1usize << (4 + (size_id << 1)));
                if size_id > 1 {
                    let dc_minus8 = r.read_se()?;
                    next_coef = dc_minus8 + 8;
                    if !(0..=255).contains(&next_coef) {
                        return Err(HevcError::InvalidSyntax("scaling_list_dc_coef out of range"));
                    }
                    sl.sl_dc[size_id - 2][matrix_id] = next_coef as u8;
                }
                for i in 0..coef_num {
                    let delta = r.read_se()?;
                    next_coef = (next_coef + 256 + delta).rem_euclid(256);
                    let pos = if size_id == 0 {
                        4 * DIAG_SCAN_4X4_Y[i] as usize + DIAG_SCAN_4X4_X[i] as usize
                    } else {
                        8 * DIAG_SCAN_8X8_Y[i] as usize + DIAG_SCAN_8X8_X[i] as usize
                    };
                    sl.sl[size_id][matrix_id][pos] = next_coef as u8;
                }
            }
            matrix_id += step;
        }
    }

    if chroma_format_idc == 3 {
        for i in 0..64 {
            sl.sl[3][1][i] = sl.sl[2][1][i];
            sl.sl[3][2][i] = sl.sl[2][2][i];
            sl.sl[3][4][i] = sl.sl[2][4][i];
            sl.sl[3][5][i] = sl.sl[2][5][i];
        }
        sl.sl_dc[1][1] = sl.sl_dc[0][1];
        sl.sl_dc[1][2] = sl.sl_dc[0][2];
        sl.sl_dc[1][4] = sl.sl_dc[0][4];
        sl.sl_dc[1][5] = sl.sl_dc[0][5];
    }

    Ok(sl)
}

#[derive(Debug, Clone, Default)]
pub struct ShortTermRps {
    pub num_negative_pics: usize,
    pub num_delta_pocs: usize,
    pub rps_idx_num_delta_pocs: u8,
    pub delta_poc: [i32; 32],
    pub used: u32,
}

fn parse_st_rps(
    r: &mut BitReader<'_>,
    idx: usize,
    sps_rps: &[ShortTermRps],
    is_slice_header: bool,
) -> Result<ShortTermRps, HevcError> {
    let mut rps = ShortTermRps::default();
    let predict = if idx > 0 && !sps_rps.is_empty() {
        r.read_bit()?
    } else {
        false
    };

    if predict {
        let ref_rps = if is_slice_header {
            let delta_idx = r.read_ue()? as usize + 1;
            if delta_idx > sps_rps.len() {
                return Err(HevcError::InvalidSyntax("st_rps delta_idx out of bounds"));
            }
            let r_rps = &sps_rps[sps_rps.len() - delta_idx];
            rps.rps_idx_num_delta_pocs = r_rps.num_delta_pocs as u8;
            r_rps
        } else {
            &sps_rps[idx - 1]
        };

        let delta_rps_sign = r.read_bit()?;
        let abs_delta_rps = r.read_ue()? as i32 + 1;
        if abs_delta_rps > 32768 {
            return Err(HevcError::InvalidSyntax("abs_delta_rps > 32768"));
        }
        let delta_rps = (1 - 2 * i32::from(delta_rps_sign)) * abs_delta_rps;

        let mut used_arr = [0u8; 32];
        let mut k = 0usize;
        let mut k0 = 0usize;

        for i in 0..=ref_rps.num_delta_pocs {
            if k >= 32 {
                return Err(HevcError::InvalidSyntax("too many delta_poc entries"));
            }
            let used_flag = r.read_bit()?;
            let use_delta = if used_flag { true } else { r.read_bit()? };
            if used_flag || use_delta {
                let d_poc = if i < ref_rps.num_delta_pocs {
                    delta_rps + ref_rps.delta_poc[i]
                } else {
                    delta_rps
                };
                rps.delta_poc[k] = d_poc;
                used_arr[k] = u8::from(used_flag);
                if d_poc < 0 {
                    k0 += 1;
                }
                k += 1;
            }
        }

        rps.num_delta_pocs = k;
        rps.num_negative_pics = k0;

        // Sort all delta_poc entries ascending
        for i in 1..rps.num_delta_pocs {
            let d = rps.delta_poc[i];
            let u = used_arr[i];
            let mut j = i;
            while j > 0 && d < rps.delta_poc[j - 1] {
                rps.delta_poc[j] = rps.delta_poc[j - 1];
                used_arr[j] = used_arr[j - 1];
                j -= 1;
            }
            rps.delta_poc[j] = d;
            used_arr[j] = u;
        }

        // Flip negative entries so closest-to-0 (largest negative) comes first
        if rps.num_negative_pics > 1 {
            rps.delta_poc[..rps.num_negative_pics].reverse();
            used_arr[..rps.num_negative_pics].reverse();
        }

        for (i, &u) in used_arr.iter().enumerate() {
            rps.used |= u32::from(u) << i;
        }
    } else {
        let num_neg = r.read_ue()? as usize;
        let num_pos = r.read_ue()? as usize;
        if num_neg >= 16 || num_pos >= 16 || num_neg + num_pos >= 32 {
            return Err(HevcError::InvalidSyntax("too many refs in st_rps"));
        }
        rps.num_negative_pics = num_neg;
        rps.num_delta_pocs = num_neg + num_pos;

        let mut prev = 0i32;
        for i in 0..num_neg {
            let delta = r.read_ue()? as i32 + 1;
            if delta > 32768 {
                return Err(HevcError::InvalidSyntax("delta_poc_s0_minus1 out of range"));
            }
            prev -= delta;
            rps.delta_poc[i] = prev;
            if r.read_bit()? {
                rps.used |= 1u32 << i;
            }
        }

        let mut prev = 0i32;
        for i in 0..num_pos {
            let delta = r.read_ue()? as i32 + 1;
            if delta > 32768 {
                return Err(HevcError::InvalidSyntax("delta_poc_s1_minus1 out of range"));
            }
            prev += delta;
            rps.delta_poc[num_neg + i] = prev;
            if r.read_bit()? {
                rps.used |= 1u32 << (num_neg + i);
            }
        }
    }

    Ok(rps)
}

#[derive(Debug, Clone, Default)]
pub struct LongTermRps {
    pub nb_refs: usize,
    pub poc: [i32; 32],
    pub used: [bool; 32],
    pub poc_msb_present: [bool; 32],
}

#[derive(Debug, Clone)]
pub struct Sps {
    pub sps_id: u8,
    pub max_sub_layers_minus1: u8,
    pub chroma_format_idc: u8,
    pub separate_colour_plane_flag: bool,
    pub width: u32,
    pub height: u32,
    pub conf_win_left: u32,
    pub conf_win_right: u32,
    pub conf_win_top: u32,
    pub conf_win_bottom: u32,
    pub bit_depth_luma_minus8: u8,
    pub bit_depth_chroma_minus8: u8,
    pub log2_max_poc_lsb: u8,
    pub sps_max_dec_pic_buffering_minus1: u8,
    pub max_num_reorder_pics: u8,
    pub log2_min_luma_cb_size_minus3: u8,
    pub log2_diff_max_min_luma_cb_size: u8,
    pub log2_min_tb_size_minus2: u8,
    pub log2_diff_max_min_tb_size: u8,
    pub max_transform_hierarchy_depth_inter: u8,
    pub max_transform_hierarchy_depth_intra: u8,
    pub min_cb_width: u16,
    pub min_cb_height: u16,
    pub pic_size_in_ctbs_y: u32,
    pub scaling_list_enabled: bool,
    pub scaling_list: ScalingList,
    pub amp_enabled: bool,
    pub sao_enabled: bool,
    pub pcm_enabled: bool,
    pub pcm_bit_depth_luma_minus1: u8,
    pub pcm_bit_depth_chroma_minus1: u8,
    pub pcm_log2_min_cb_size_minus3: u8,
    pub pcm_log2_diff_max_min_cb_size: u8,
    pub pcm_loop_filter_disabled: bool,
    pub st_rps: Vec<ShortTermRps>,
    pub long_term_ref_pics_present: bool,
    pub lt_ref_pic_poc_lsb_sps: Vec<u32>,
    pub used_by_curr_pic_lt_sps: Vec<bool>,
    pub temporal_mvp_enabled: bool,
    pub strong_intra_smoothing_enabled: bool,
}

impl Sps {
    pub fn display_width(&self) -> u32 {
        self.width.saturating_sub(self.conf_win_left + self.conf_win_right)
    }

    pub fn display_height(&self) -> u32 {
        self.height.saturating_sub(self.conf_win_top + self.conf_win_bottom)
    }
}

pub fn parse_sps(rbsp: &[u8]) -> Result<Sps, HevcError> {
    let mut r = BitReader::new(rbsp);
    let _vps_id = r.read_bits(4)?;
    let max_sub_layers_minus1 = r.read_bits(3)? as u8;
    if max_sub_layers_minus1 > 6 {
        return Err(HevcError::InvalidSyntax("sps_max_sub_layers_minus1 > 6"));
    }
    let _temporal_id_nesting_flag = r.read_bit()?;

    // profile_tier_level(1, max_sub_layers_minus1)
    r.skip_bits(88)?; // profile_space(2)+tier(1)+profile_idc(5)+compat(32)+constraints(48)
    let _general_level_idc = r.read_bits(8)?;
    let mut sub_profile = [false; 8];
    let mut sub_level = [false; 8];
    for i in 0..max_sub_layers_minus1 as usize {
        sub_profile[i] = r.read_bit()?;
        sub_level[i] = r.read_bit()?;
    }
    if max_sub_layers_minus1 > 0 {
        for _ in max_sub_layers_minus1..8 {
            r.skip_bits(2)?;
        }
    }
    for i in 0..max_sub_layers_minus1 as usize {
        if sub_profile[i] {
            r.skip_bits(88)?;
        }
        if sub_level[i] {
            r.skip_bits(8)?;
        }
    }

    let sps_id = r.read_ue()?;
    if sps_id >= 16 {
        return Err(HevcError::InvalidSyntax("sps_seq_parameter_set_id >= 16"));
    }
    let chroma_format_idc = r.read_ue()?;
    if chroma_format_idc > 3 {
        return Err(HevcError::InvalidSyntax("chroma_format_idc > 3"));
    }
    let separate_colour_plane_flag = if chroma_format_idc == 3 {
        r.read_bit()?
    } else {
        false
    };

    let width = r.read_ue()?;
    let height = r.read_ue()?;
    if width == 0 || height == 0 {
        return Err(HevcError::InvalidSyntax("SPS width or height is 0"));
    }

    let (mut conf_win_left, mut conf_win_right, mut conf_win_top, mut conf_win_bottom) = (0, 0, 0, 0);
    if r.read_bit()? {
        let sub_width_c = match chroma_format_idc {
            1 | 2 => 2u32,
            _ => 1u32,
        };
        let sub_height_c = match chroma_format_idc {
            1 => 2u32,
            _ => 1u32,
        };
        conf_win_left = r.read_ue()? * sub_width_c;
        conf_win_right = r.read_ue()? * sub_width_c;
        conf_win_top = r.read_ue()? * sub_height_c;
        conf_win_bottom = r.read_ue()? * sub_height_c;
        if conf_win_left + conf_win_right >= width || conf_win_top + conf_win_bottom >= height {
            return Err(HevcError::InvalidSyntax("invalid SPS conformance window"));
        }
    }

    let bit_depth_luma_minus8 = r.read_ue()?;
    let bit_depth_chroma_minus8 = r.read_ue()?;
    if bit_depth_luma_minus8 > 6 || bit_depth_chroma_minus8 > 6 {
        return Err(HevcError::InvalidSyntax("bit_depth_minus8 > 6"));
    }

    let log2_max_poc_lsb_minus4 = r.read_ue()?;
    if log2_max_poc_lsb_minus4 > 12 {
        return Err(HevcError::InvalidSyntax("log2_max_poc_lsb_minus4 > 12"));
    }
    let log2_max_poc_lsb = (log2_max_poc_lsb_minus4 + 4) as u8;

    let sub_layer_ordering_info = r.read_bit()?;
    let start_layer = if sub_layer_ordering_info {
        0
    } else {
        max_sub_layers_minus1
    };
    let mut max_dec_pic_buffering_minus1 = 0u32;
    let mut max_num_reorder_pics = 0u32;
    for _ in start_layer..=max_sub_layers_minus1 {
        max_dec_pic_buffering_minus1 = r.read_ue()?;
        max_num_reorder_pics = r.read_ue()?;
        let _max_latency_increase_plus1 = r.read_ue()?;
    }
    if max_dec_pic_buffering_minus1 >= 16 {
        return Err(HevcError::InvalidSyntax("max_dec_pic_buffering_minus1 >= 16"));
    }

    let log2_min_luma_cb_size_minus3 = r.read_ue()?;
    let log2_diff_max_min_luma_cb_size = r.read_ue()?;
    let log2_min_tb_size_minus2 = r.read_ue()?;
    let log2_diff_max_min_tb_size = r.read_ue()?;
    let max_transform_hierarchy_depth_inter = r.read_ue()?;
    let max_transform_hierarchy_depth_intra = r.read_ue()?;

    let log2_min_cb_size = log2_min_luma_cb_size_minus3 + 3;
    let log2_ctb_size = log2_min_cb_size + log2_diff_max_min_luma_cb_size;
    if log2_ctb_size > 6 {
        return Err(HevcError::InvalidSyntax("log2_ctb_size > 6"));
    }
    let min_cb_size = 1u32 << log2_min_cb_size;
    if width % min_cb_size != 0 || height % min_cb_size != 0 {
        return Err(HevcError::InvalidSyntax("dimensions not aligned to MinCbSize"));
    }
    let min_cb_width = (width / min_cb_size) as u16;
    let min_cb_height = (height / min_cb_size) as u16;
    let ctb_size = 1u32 << log2_ctb_size;
    let pic_width_in_ctbs_y = width.div_ceil(ctb_size);
    let pic_height_in_ctbs_y = height.div_ceil(ctb_size);
    let pic_size_in_ctbs_y = pic_width_in_ctbs_y * pic_height_in_ctbs_y;

    let scaling_list_enabled = r.read_bit()?;
    let scaling_list = if scaling_list_enabled {
        if r.read_bit()? {
            parse_scaling_list_data(&mut r, chroma_format_idc as u8)?
        } else {
            ScalingList::default_hevc()
        }
    } else {
        ScalingList::default_hevc()
    };

    let amp_enabled = r.read_bit()?;
    let sao_enabled = r.read_bit()?;
    let pcm_enabled = r.read_bit()?;
    let mut pcm_bit_depth_luma_minus1 = 0u8;
    let mut pcm_bit_depth_chroma_minus1 = 0u8;
    let mut pcm_log2_min_cb_size_minus3 = 0u8;
    let mut pcm_log2_diff_max_min_cb_size = 0u8;
    let mut pcm_loop_filter_disabled = false;
    if pcm_enabled {
        pcm_bit_depth_luma_minus1 = r.read_bits(4)? as u8;
        pcm_bit_depth_chroma_minus1 = r.read_bits(4)? as u8;
        pcm_log2_min_cb_size_minus3 = r.read_ue()? as u8;
        pcm_log2_diff_max_min_cb_size = r.read_ue()? as u8;
        pcm_loop_filter_disabled = r.read_bit()?;
    }

    let nb_st_rps = r.read_ue()? as usize;
    if nb_st_rps > 64 {
        return Err(HevcError::InvalidSyntax("num_short_term_ref_pic_sets > 64"));
    }
    let mut st_rps = Vec::with_capacity(nb_st_rps);
    for i in 0..nb_st_rps {
        let parsed = parse_st_rps(&mut r, i, &st_rps, false)?;
        st_rps.push(parsed);
    }

    let long_term_ref_pics_present = r.read_bit()?;
    let mut lt_ref_pic_poc_lsb_sps = Vec::new();
    let mut used_by_curr_pic_lt_sps = Vec::new();
    if long_term_ref_pics_present {
        let num_lt = r.read_ue()? as usize;
        if num_lt > 32 {
            return Err(HevcError::InvalidSyntax("num_long_term_ref_pics_sps > 32"));
        }
        lt_ref_pic_poc_lsb_sps.reserve(num_lt);
        used_by_curr_pic_lt_sps.reserve(num_lt);
        for _ in 0..num_lt {
            lt_ref_pic_poc_lsb_sps.push(r.read_bits(log2_max_poc_lsb as usize)?);
            used_by_curr_pic_lt_sps.push(r.read_bit()?);
        }
    }

    let temporal_mvp_enabled = r.read_bit()?;
    let strong_intra_smoothing_enabled = r.read_bit()?;

    Ok(Sps {
        sps_id: sps_id as u8,
        max_sub_layers_minus1,
        chroma_format_idc: chroma_format_idc as u8,
        separate_colour_plane_flag,
        width,
        height,
        conf_win_left,
        conf_win_right,
        conf_win_top,
        conf_win_bottom,
        bit_depth_luma_minus8: bit_depth_luma_minus8 as u8,
        bit_depth_chroma_minus8: bit_depth_chroma_minus8 as u8,
        log2_max_poc_lsb,
        sps_max_dec_pic_buffering_minus1: max_dec_pic_buffering_minus1 as u8,
        max_num_reorder_pics: max_num_reorder_pics as u8,
        log2_min_luma_cb_size_minus3: log2_min_luma_cb_size_minus3 as u8,
        log2_diff_max_min_luma_cb_size: log2_diff_max_min_luma_cb_size as u8,
        log2_min_tb_size_minus2: log2_min_tb_size_minus2 as u8,
        log2_diff_max_min_tb_size: log2_diff_max_min_tb_size as u8,
        max_transform_hierarchy_depth_inter: max_transform_hierarchy_depth_inter as u8,
        max_transform_hierarchy_depth_intra: max_transform_hierarchy_depth_intra as u8,
        min_cb_width,
        min_cb_height,
        pic_size_in_ctbs_y,
        scaling_list_enabled,
        scaling_list,
        amp_enabled,
        sao_enabled,
        pcm_enabled,
        pcm_bit_depth_luma_minus1,
        pcm_bit_depth_chroma_minus1,
        pcm_log2_min_cb_size_minus3,
        pcm_log2_diff_max_min_cb_size,
        pcm_loop_filter_disabled,
        st_rps,
        long_term_ref_pics_present,
        lt_ref_pic_poc_lsb_sps,
        used_by_curr_pic_lt_sps,
        temporal_mvp_enabled,
        strong_intra_smoothing_enabled,
    })
}

#[derive(Debug, Clone)]
pub struct Pps {
    pub pps_id: u8,
    pub sps_id: u8,
    pub dependent_slice_segments_enabled_flag: bool,
    pub output_flag_present_flag: bool,
    pub num_extra_slice_header_bits: u8,
    pub sign_data_hiding_enabled_flag: bool,
    pub cabac_init_present_flag: bool,
    pub num_ref_idx_l0_default_active_minus1: u8,
    pub num_ref_idx_l1_default_active_minus1: u8,
    pub init_qp_minus26: i8,
    pub constrained_intra_pred_flag: bool,
    pub transform_skip_enabled_flag: bool,
    pub cu_qp_delta_enabled_flag: bool,
    pub diff_cu_qp_delta_depth: u8,
    pub pps_cb_qp_offset: i8,
    pub pps_cr_qp_offset: i8,
    pub pps_slice_chroma_qp_offsets_present_flag: bool,
    pub weighted_pred_flag: bool,
    pub weighted_bipred_flag: bool,
    pub transquant_bypass_enabled_flag: bool,
    pub tiles_enabled_flag: bool,
    pub entropy_coding_sync_enabled_flag: bool,
    pub num_tile_columns_minus1: u8,
    pub num_tile_rows_minus1: u8,
    pub uniform_spacing_flag: bool,
    pub column_width_minus1: [u16; 19],
    pub row_height_minus1: [u16; 21],
    pub loop_filter_across_tiles_enabled_flag: bool,
    pub pps_loop_filter_across_slices_enabled_flag: bool,
    pub deblocking_filter_override_enabled_flag: bool,
    pub pps_deblocking_filter_disabled_flag: bool,
    pub pps_beta_offset_div2: i8,
    pub pps_tc_offset_div2: i8,
    pub pps_scaling_list_data_present_flag: bool,
    pub scaling_list: ScalingList,
    pub lists_modification_present_flag: bool,
    pub log2_parallel_merge_level_minus2: u8,
    pub slice_segment_header_extension_present_flag: bool,
}

pub fn parse_pps(rbsp: &[u8], sps_table: &[Option<Sps>; 16]) -> Result<Pps, HevcError> {
    let mut r = BitReader::new(rbsp);
    let pps_id = r.read_ue()?;
    if pps_id >= 64 {
        return Err(HevcError::InvalidSyntax("pps_pic_parameter_set_id >= 64"));
    }
    let sps_id = r.read_ue()?;
    if sps_id >= 16 {
        return Err(HevcError::InvalidSyntax("pps_seq_parameter_set_id >= 16"));
    }
    let sps = sps_table[sps_id as usize]
        .as_ref()
        .ok_or(HevcError::MissingSps(sps_id as u8))?;

    let dependent_slice_segments_enabled_flag = r.read_bit()?;
    let output_flag_present_flag = r.read_bit()?;
    let num_extra_slice_header_bits = r.read_bits(3)? as u8;
    let sign_data_hiding_enabled_flag = r.read_bit()?;
    let cabac_init_present_flag = r.read_bit()?;
    let num_ref_idx_l0_default_active_minus1 = r.read_ue()?.min(14) as u8;
    let num_ref_idx_l1_default_active_minus1 = r.read_ue()?.min(14) as u8;
    let init_qp_minus26 = r.read_se()? as i8;
    let constrained_intra_pred_flag = r.read_bit()?;
    let transform_skip_enabled_flag = r.read_bit()?;
    let cu_qp_delta_enabled_flag = r.read_bit()?;
    let diff_cu_qp_delta_depth = if cu_qp_delta_enabled_flag {
        r.read_ue()? as u8
    } else {
        0
    };
    let pps_cb_qp_offset = r.read_se()? as i8;
    let pps_cr_qp_offset = r.read_se()? as i8;
    let pps_slice_chroma_qp_offsets_present_flag = r.read_bit()?;
    let weighted_pred_flag = r.read_bit()?;
    let weighted_bipred_flag = r.read_bit()?;
    let transquant_bypass_enabled_flag = r.read_bit()?;
    let tiles_enabled_flag = r.read_bit()?;
    let entropy_coding_sync_enabled_flag = r.read_bit()?;

    let mut num_tile_columns_minus1 = 0u8;
    let mut num_tile_rows_minus1 = 0u8;
    let mut uniform_spacing_flag = true;
    let mut column_width_minus1 = [0u16; 19];
    let mut row_height_minus1 = [0u16; 21];
    let mut loop_filter_across_tiles_enabled_flag = true;

    if tiles_enabled_flag {
        let cols_m1 = r.read_ue()? as usize;
        let rows_m1 = r.read_ue()? as usize;
        if cols_m1 > 19 || rows_m1 > 21 {
            return Err(HevcError::Unsupported("too many HEVC tiles for DXVA"));
        }
        num_tile_columns_minus1 = cols_m1 as u8;
        num_tile_rows_minus1 = rows_m1 as u8;
        uniform_spacing_flag = r.read_bit()?;
        if !uniform_spacing_flag {
            for col in column_width_minus1.iter_mut().take(cols_m1) {
                *col = r.read_ue()? as u16;
            }
            for row in row_height_minus1.iter_mut().take(rows_m1) {
                *row = r.read_ue()? as u16;
            }
        }
        loop_filter_across_tiles_enabled_flag = r.read_bit()?;
    }

    let pps_loop_filter_across_slices_enabled_flag = r.read_bit()?;
    let deblocking_filter_control_present_flag = r.read_bit()?;
    let mut deblocking_filter_override_enabled_flag = false;
    let mut pps_deblocking_filter_disabled_flag = false;
    let mut pps_beta_offset_div2 = 0i8;
    let mut pps_tc_offset_div2 = 0i8;
    if deblocking_filter_control_present_flag {
        deblocking_filter_override_enabled_flag = r.read_bit()?;
        pps_deblocking_filter_disabled_flag = r.read_bit()?;
        if !pps_deblocking_filter_disabled_flag {
            pps_beta_offset_div2 = r.read_se()? as i8;
            pps_tc_offset_div2 = r.read_se()? as i8;
        }
    }

    let pps_scaling_list_data_present_flag = r.read_bit()?;
    let scaling_list = if pps_scaling_list_data_present_flag {
        parse_scaling_list_data(&mut r, sps.chroma_format_idc)?
    } else {
        sps.scaling_list.clone()
    };

    let lists_modification_present_flag = r.read_bit()?;
    let log2_parallel_merge_level_minus2 = r.read_ue()? as u8;
    let slice_segment_header_extension_present_flag = r.read_bit()?;

    Ok(Pps {
        pps_id: pps_id as u8,
        sps_id: sps_id as u8,
        dependent_slice_segments_enabled_flag,
        output_flag_present_flag,
        num_extra_slice_header_bits,
        sign_data_hiding_enabled_flag,
        cabac_init_present_flag,
        num_ref_idx_l0_default_active_minus1,
        num_ref_idx_l1_default_active_minus1,
        init_qp_minus26,
        constrained_intra_pred_flag,
        transform_skip_enabled_flag,
        cu_qp_delta_enabled_flag,
        diff_cu_qp_delta_depth,
        pps_cb_qp_offset,
        pps_cr_qp_offset,
        pps_slice_chroma_qp_offsets_present_flag,
        weighted_pred_flag,
        weighted_bipred_flag,
        transquant_bypass_enabled_flag,
        tiles_enabled_flag,
        entropy_coding_sync_enabled_flag,
        num_tile_columns_minus1,
        num_tile_rows_minus1,
        uniform_spacing_flag,
        column_width_minus1,
        row_height_minus1,
        loop_filter_across_tiles_enabled_flag,
        pps_loop_filter_across_slices_enabled_flag,
        deblocking_filter_override_enabled_flag,
        pps_deblocking_filter_disabled_flag,
        pps_beta_offset_div2,
        pps_tc_offset_div2,
        pps_scaling_list_data_present_flag,
        scaling_list,
        lists_modification_present_flag,
        log2_parallel_merge_level_minus2,
        slice_segment_header_extension_present_flag,
    })
}

#[derive(Debug, Clone)]
pub struct SliceHeader {
    pub nal_unit_type: u8,
    pub temporal_id: u8,
    pub first_slice_segment_in_pic_flag: bool,
    pub no_output_of_prior_pics_flag: bool,
    pub pps_id: u8,
    pub dependent_slice_segment_flag: bool,
    pub pic_output_flag: bool,
    pub pic_order_cnt_lsb: u32,
    pub poc: i32,
    pub short_term_ref_pic_set_sps_flag: bool,
    pub short_term_rps: Option<ShortTermRps>,
    pub w_num_bits_for_short_term_rps_in_slice: u16,
    pub uc_num_delta_pocs_of_ref_rps_idx: u8,
    pub long_term_rps: LongTermRps,
}

pub fn compute_poc(
    nal_unit_type: u8,
    pic_order_cnt_lsb: u32,
    log2_max_poc_lsb: u8,
    prev_tid0_poc: i32,
) -> i32 {
    if nal_type::is_idr(nal_unit_type) {
        return 0;
    }
    let max_poc_lsb = 1i32 << log2_max_poc_lsb;
    let prev_poc_lsb = prev_tid0_poc & (max_poc_lsb - 1);
    let prev_poc_msb = prev_tid0_poc - prev_poc_lsb;
    let poc_lsb = pic_order_cnt_lsb as i32;
    let poc_msb = if poc_lsb < prev_poc_lsb && (prev_poc_lsb - poc_lsb) >= (max_poc_lsb / 2) {
        prev_poc_msb + max_poc_lsb
    } else if poc_lsb > prev_poc_lsb && (poc_lsb - prev_poc_lsb) > (max_poc_lsb / 2) {
        prev_poc_msb - max_poc_lsb
    } else {
        prev_poc_msb
    };
    poc_msb + poc_lsb
}

pub fn parse_slice_header(
    nal: &NalUnit<'_>,
    rbsp: &[u8],
    sps_table: &[Option<Sps>; 16],
    pps_table: &[Option<Pps>; 64],
    prev_tid0_poc: i32,
) -> Result<SliceHeader, HevcError> {
    let mut r = BitReader::new(rbsp);
    let first_slice_segment_in_pic_flag = r.read_bit()?;
    let no_output_of_prior_pics_flag = if nal_type::is_irap(nal.nal_unit_type) {
        r.read_bit()?
    } else {
        false
    };

    let pps_id = r.read_ue()?;
    if pps_id >= 64 {
        return Err(HevcError::InvalidSyntax("slice pps_id >= 64"));
    }
    let pps = pps_table[pps_id as usize]
        .as_ref()
        .ok_or(HevcError::MissingPps(pps_id as u8))?;
    let sps = sps_table[pps.sps_id as usize]
        .as_ref()
        .ok_or(HevcError::MissingSps(pps.sps_id))?;

    let dependent_slice_segment_flag = if !first_slice_segment_in_pic_flag {
        let dep = if pps.dependent_slice_segments_enabled_flag {
            r.read_bit()?
        } else {
            false
        };
        let addr_bits = ceil_log2(sps.pic_size_in_ctbs_y as usize);
        if addr_bits > 0 {
            r.skip_bits(addr_bits)?;
        }
        dep
    } else {
        false
    };

    let temporal_id = nal.nuh_temporal_id_plus1.saturating_sub(1);

    if dependent_slice_segment_flag {
        return Ok(SliceHeader {
            nal_unit_type: nal.nal_unit_type,
            temporal_id,
            first_slice_segment_in_pic_flag,
            no_output_of_prior_pics_flag,
            pps_id: pps_id as u8,
            dependent_slice_segment_flag: true,
            pic_output_flag: true,
            pic_order_cnt_lsb: 0,
            poc: 0,
            short_term_ref_pic_set_sps_flag: false,
            short_term_rps: None,
            w_num_bits_for_short_term_rps_in_slice: 0,
            uc_num_delta_pocs_of_ref_rps_idx: 0,
            long_term_rps: LongTermRps::default(),
        });
    }

    if pps.num_extra_slice_header_bits > 0 {
        r.skip_bits(pps.num_extra_slice_header_bits as usize)?;
    }

    let _slice_type = r.read_ue()?;
    let pic_output_flag = if pps.output_flag_present_flag {
        r.read_bit()?
    } else {
        true
    };
    if sps.separate_colour_plane_flag {
        let _colour_plane_id = r.read_bits(2)?;
    }

    let mut pic_order_cnt_lsb = 0u32;
    let mut short_term_ref_pic_set_sps_flag = false;
    let mut short_term_rps = None;
    let mut w_num_bits_for_short_term_rps_in_slice = 0u16;
    let mut uc_num_delta_pocs_of_ref_rps_idx = 0u8;
    let mut long_term_rps = LongTermRps::default();

    let poc = if !nal_type::is_idr(nal.nal_unit_type) {
        pic_order_cnt_lsb = r.read_bits(sps.log2_max_poc_lsb as usize)?;
        let poc = compute_poc(
            nal.nal_unit_type,
            pic_order_cnt_lsb,
            sps.log2_max_poc_lsb,
            prev_tid0_poc,
        );

        short_term_ref_pic_set_sps_flag = r.read_bit()?;
        let st_rps_start_bit = r.bits_read();
        if !short_term_ref_pic_set_sps_flag {
            let parsed = parse_st_rps(&mut r, sps.st_rps.len(), &sps.st_rps, true)?;
            w_num_bits_for_short_term_rps_in_slice = (r.bits_read() - st_rps_start_bit) as u16;
            uc_num_delta_pocs_of_ref_rps_idx = parsed.rps_idx_num_delta_pocs;
            short_term_rps = Some(parsed);
        } else {
            if sps.st_rps.is_empty() {
                return Err(HevcError::InvalidSyntax("slice references SPS ST-RPS when SPS has none"));
            }
            let nb_bits = ceil_log2(sps.st_rps.len());
            let rps_idx = if nb_bits > 0 {
                r.read_bits(nb_bits)? as usize
            } else {
                0
            };
            if rps_idx >= sps.st_rps.len() {
                return Err(HevcError::InvalidSyntax("short_term_ref_pic_set_idx out of bounds"));
            }
            short_term_rps = Some(sps.st_rps[rps_idx].clone());
        }

        if sps.long_term_ref_pics_present {
            let max_poc_lsb = 1i32 << sps.log2_max_poc_lsb;
            let nb_sps = if !sps.lt_ref_pic_poc_lsb_sps.is_empty() {
                r.read_ue()? as usize
            } else {
                0
            };
            let nb_sh = r.read_ue()? as usize;
            if nb_sps > sps.lt_ref_pic_poc_lsb_sps.len() || nb_sps + nb_sh > 32 {
                return Err(HevcError::InvalidSyntax("invalid long-term ref pic count"));
            }
            long_term_rps.nb_refs = nb_sps + nb_sh;
            let mut prev_delta_msb = 0i64;
            for i in 0..long_term_rps.nb_refs {
                if i < nb_sps {
                    let lt_idx_sps = if sps.lt_ref_pic_poc_lsb_sps.len() > 1 {
                        r.read_bits(ceil_log2(sps.lt_ref_pic_poc_lsb_sps.len()))? as usize
                    } else {
                        0
                    };
                    if lt_idx_sps >= sps.lt_ref_pic_poc_lsb_sps.len() {
                        return Err(HevcError::InvalidSyntax("lt_idx_sps out of bounds"));
                    }
                    long_term_rps.poc[i] = sps.lt_ref_pic_poc_lsb_sps[lt_idx_sps] as i32;
                    long_term_rps.used[i] = sps.used_by_curr_pic_lt_sps[lt_idx_sps];
                } else {
                    long_term_rps.poc[i] = r.read_bits(sps.log2_max_poc_lsb as usize)? as i32;
                    long_term_rps.used[i] = r.read_bit()?;
                }

                long_term_rps.poc_msb_present[i] = r.read_bit()?;
                if long_term_rps.poc_msb_present[i] {
                    let mut delta = i64::from(r.read_ue()?);
                    if i > 0 && i != nb_sps {
                        delta += prev_delta_msb;
                    }
                    let lt_poc = i64::from(long_term_rps.poc[i])
                        + i64::from(poc)
                        - delta * i64::from(max_poc_lsb)
                        - i64::from(pic_order_cnt_lsb);
                    long_term_rps.poc[i] = i32::try_from(lt_poc)
                        .map_err(|_| HevcError::InvalidSyntax("LT POC overflow"))?;
                    prev_delta_msb = delta;
                }
            }
        }
        poc
    } else {
        0
    };

    Ok(SliceHeader {
        nal_unit_type: nal.nal_unit_type,
        temporal_id,
        first_slice_segment_in_pic_flag,
        no_output_of_prior_pics_flag,
        pps_id: pps_id as u8,
        dependent_slice_segment_flag: false,
        pic_output_flag,
        pic_order_cnt_lsb,
        poc,
        short_term_ref_pic_set_sps_flag,
        short_term_rps,
        w_num_bits_for_short_term_rps_in_slice,
        uc_num_delta_pocs_of_ref_rps_idx,
        long_term_rps,
    })
}
