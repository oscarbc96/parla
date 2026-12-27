//! The H.264 parameter sets and slice header the encoder writes itself (VA-API packed headers).
//!
//! Constrained Baseline: `profile_idc` 66 with `constraint_set0_flag` and `constraint_set1_flag`,
//! CAVLC, frame coding only, one reference frame, `pic_order_cnt_type` 2 (output order is decode
//! order), no VUI. This is the stream shape of Parla's other encoders.
//!
//! # Hand derivation of the reference bytes the tests compare with
//!
//! `ue(v)` writes `v + 1` in binary behind as many zeros as it has bits minus one. Fields in order:
//!
//! SPS (NAL header `0x67`), 640x360, level 3.1:
//! ```text
//! profile_idc 66                       01000010            0x42
//! constraint_set0..5, reserved         11000000            0xC0
//! level_idc 31                         00011111            0x1F
//! seq_parameter_set_id 0               ue(0)  = 1
//! log2_max_frame_num_minus4 0          ue(0)  = 1
//! pic_order_cnt_type 2                 ue(2)  = 011
//! max_num_ref_frames 1                 ue(1)  = 010
//! gaps_in_frame_num_allowed 0          0
//! pic_width_in_mbs_minus1 39 (640/16)  ue(39) = 00000 101000   (40 = 101000)
//! pic_height_in_map_units_minus1 22    ue(22) = 0000 10111     (23 = 10111, 368 = 23 * 16)
//! frame_mbs_only_flag 1                1
//! direct_8x8_inference_flag 1          1
//! frame_cropping_flag 1                1
//! crop left, right, top 0              1 1 1
//! crop bottom 4 (368 - 360 = 8 rows, units of 2)  ue(4) = 00101
//! vui_parameters_present_flag 0        0
//! rbsp_stop_one_bit                    1
//! ```
//! The bits after the three header bytes, in groups of eight:
//! `11011010 | 00000010 | 10000000 | 10111111 | 11100101 | 01000000` = `DA 02 80 BF E5 40`.
//! The whole payload is `42 C0 1F DA 02 80 BF E5 40`.
//!
//! 1280x720: width 80 MBs (`ue(79)`: 80 = 1010000 so `000000 1010000`), height 45 MBs
//! (`ue(44)`: 45 = 101101 so `00000 101101`), 720 = 45 * 16 so no cropping: `frame_cropping_flag` 0.
//! Payload `42 C0 1F DA 01 40 16 E4`.
//!
//! PPS (NAL header `0x68`): `pic_parameter_set_id` ue(0) = 1, `seq_parameter_set_id` ue(0) = 1,
//! `entropy_coding_mode_flag` 0 (CAVLC), `bottom_field_pic_order_in_frame_present_flag` 0,
//! `num_slice_groups_minus1` ue(0) = 1, `num_ref_idx_l0_default_active_minus1` ue(0) = 1,
//! `..._l1_...` ue(0) = 1, `weighted_pred_flag` 0, `weighted_bipred_idc` 00,
//! `pic_init_qp_minus26` se(0) = 1, `pic_init_qs_minus26` se(0) = 1,
//! `chroma_qp_index_offset` se(0) = 1, `deblocking_filter_control_present_flag` 1,
//! `constrained_intra_pred_flag` 0, `redundant_pic_cnt_present_flag` 0, stop bit 1:
//! `1100 1110 0011 1100 1` + padding = `CE 3C 80`, the PPS every Baseline x264 stream has.

use crate::bits::{BitWriter, annexb_nal, escape_rbsp};
use crate::error::Error;

pub const NAL_NON_IDR: u8 = 1;
pub const NAL_IDR: u8 = 5;
pub const NAL_SPS: u8 = 7;
pub const NAL_PPS: u8 = 8;

/// `log2_max_frame_num_minus4` (so `MaxFrameNum` is 16).
pub const LOG2_MAX_FRAME_NUM_MINUS4: u32 = 0;
pub const MAX_FRAME_NUM: u32 = 1 << (LOG2_MAX_FRAME_NUM_MINUS4 + 4);
/// `slice_type` values of a slice that is all I or all P.
pub const SLICE_P: u8 = 0;
pub const SLICE_I: u8 = 2;

/// The picture size in pixels and macroblocks. 4:2:0 cropping is in units of two pixels, so an
/// odd width or height loses its last column or row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    pub width: u32,
    pub height: u32,
    pub mb_width: u32,
    pub mb_height: u32,
}

impl Geometry {
    pub fn new(width: u32, height: u32) -> Result<Self, Error> {
        let (width, height) = (width & !1, height & !1);
        if !(16..=8192).contains(&width) || !(16..=8192).contains(&height) {
            return Err(Error::InvalidInput(format!(
                "size {width}x{height} is outside 16..=8192"
            )));
        }
        Ok(Self {
            width,
            height,
            mb_width: width.div_ceil(16),
            mb_height: height.div_ceil(16),
        })
    }

    /// Surface size: a multiple of 16 in both directions.
    pub fn coded_width(&self) -> u32 {
        self.mb_width * 16
    }

    pub fn coded_height(&self) -> u32 {
        self.mb_height * 16
    }

    pub fn mbs(&self) -> u32 {
        self.mb_width * self.mb_height
    }

    /// `frame_crop_right_offset`, in units of two pixels.
    pub fn crop_right(&self) -> u32 {
        (self.coded_width() - self.width) / 2
    }

    /// `frame_crop_bottom_offset`, in units of two pixels.
    pub fn crop_bottom(&self) -> u32 {
        (self.coded_height() - self.height) / 2
    }
}

/// The lowest level at or above 3.1 whose macroblock rate and frame size limits hold
/// (`MaxMBPS` and `MaxFS`, table A-1).
pub fn level_idc(mbs: u32, fps: u32) -> u8 {
    const LEVELS: [(u8, u32, u32); 7] = [
        (31, 108_000, 3_600),
        (32, 216_000, 5_120),
        (40, 245_760, 8_192),
        (42, 522_240, 8_704),
        (50, 589_824, 22_080),
        (51, 983_040, 36_864),
        (52, 2_073_600, 36_864),
    ];
    let rate = u64::from(mbs) * u64::from(fps);
    LEVELS
        .iter()
        .find(|&&(_, max_rate, max_fs)| rate <= u64::from(max_rate) && mbs <= max_fs)
        .map_or(52, |l| l.0)
}

/// The SPS payload (RBSP, not escaped).
pub fn sps_rbsp(geom: &Geometry, level_idc: u8) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.put_bits(66, 8); // profile_idc: Baseline
    w.put_bits(0b1100_0000, 8); // constraint_set0 and constraint_set1, the rest zero
    w.put_bits(u32::from(level_idc), 8);
    w.put_ue(0); // seq_parameter_set_id
    w.put_ue(LOG2_MAX_FRAME_NUM_MINUS4);
    w.put_ue(2); // pic_order_cnt_type
    w.put_ue(1); // max_num_ref_frames
    w.put_bit(false); // gaps_in_frame_num_value_allowed_flag
    w.put_ue(geom.mb_width - 1);
    w.put_ue(geom.mb_height - 1);
    w.put_bit(true); // frame_mbs_only_flag
    w.put_bit(true); // direct_8x8_inference_flag
    let (right, bottom) = (geom.crop_right(), geom.crop_bottom());
    if right > 0 || bottom > 0 {
        w.put_bit(true);
        w.put_ue(0);
        w.put_ue(right);
        w.put_ue(0);
        w.put_ue(bottom);
    } else {
        w.put_bit(false);
    }
    w.put_bit(false); // vui_parameters_present_flag
    w.put_trailing_bits();
    w.into_bytes()
}

/// The PPS payload (RBSP, not escaped).
pub fn pps_rbsp() -> Vec<u8> {
    let mut w = BitWriter::new();
    w.put_ue(0); // pic_parameter_set_id
    w.put_ue(0); // seq_parameter_set_id
    w.put_bit(false); // entropy_coding_mode_flag: CAVLC
    w.put_bit(false); // bottom_field_pic_order_in_frame_present_flag
    w.put_ue(0); // num_slice_groups_minus1
    w.put_ue(0); // num_ref_idx_l0_default_active_minus1
    w.put_ue(0); // num_ref_idx_l1_default_active_minus1
    w.put_bit(false); // weighted_pred_flag
    w.put_bits(0, 2); // weighted_bipred_idc
    w.put_se(0); // pic_init_qp_minus26
    w.put_se(0); // pic_init_qs_minus26
    w.put_se(0); // chroma_qp_index_offset
    w.put_bit(true); // deblocking_filter_control_present_flag
    w.put_bit(false); // constrained_intra_pred_flag
    w.put_bit(false); // redundant_pic_cnt_present_flag
    w.put_trailing_bits();
    w.into_bytes()
}

/// SPS as an Annex B NAL unit (start code, header `0x67`, escaped payload).
pub fn sps_nal(geom: &Geometry, level_idc: u8) -> Vec<u8> {
    annexb_nal(3, NAL_SPS, &sps_rbsp(geom, level_idc))
}

/// PPS as an Annex B NAL unit.
pub fn pps_nal() -> Vec<u8> {
    annexb_nal(3, NAL_PPS, &pps_rbsp())
}

/// What the slice header of our one slice per frame depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SliceHeader {
    pub idr: bool,
    pub idr_pic_id: u16,
    pub frame_num: u32,
    /// `slice_qp_delta` against `pic_init_qp` (26).
    pub slice_qp_delta: i32,
}

impl SliceHeader {
    pub fn slice_type(&self) -> u8 {
        if self.idr { SLICE_I } else { SLICE_P }
    }

    pub fn nal_ref_idc(&self) -> u8 {
        if self.idr { 3 } else { 2 }
    }
}

/// A packed header buffer: the bytes to hand to libva and their length in bits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedHeader {
    pub data: Vec<u8>,
    pub bit_length: u32,
}

impl PackedHeader {
    /// Whole NAL units (SPS, PPS): the bytes are the NAL as written, escaped.
    pub fn whole(nal: Vec<u8>) -> Self {
        Self {
            bit_length: (nal.len() * 8) as u32,
            data: nal,
        }
    }
}

/// The slice header as a packed header: start code, NAL header byte and the header bits. It
/// ends where the header ends, without trailing bits and without emulation prevention: the
/// driver appends the slice data and escapes the whole slice (`has_emulation_bytes` = 0).
pub fn slice_header_packed(h: &SliceHeader) -> PackedHeader {
    let mut w = BitWriter::new();
    w.put_bits(0, 8); // reserve the NAL header byte so the bit length covers it
    w.put_ue(0); // first_mb_in_slice
    w.put_ue(u32::from(h.slice_type()));
    w.put_ue(0); // pic_parameter_set_id
    w.put_bits(h.frame_num, LOG2_MAX_FRAME_NUM_MINUS4 + 4);
    if h.idr {
        w.put_ue(u32::from(h.idr_pic_id));
    }
    // pic_order_cnt_type 2: nothing here.
    if !h.idr {
        w.put_bit(false); // num_ref_idx_active_override_flag
        w.put_bit(false); // ref_pic_list_modification_flag_l0
    }
    // nal_ref_idc is never 0: dec_ref_pic_marking.
    if h.idr {
        w.put_bit(false); // no_output_of_prior_pics_flag
        w.put_bit(false); // long_term_reference_flag
    } else {
        w.put_bit(false); // adaptive_ref_pic_marking_mode_flag
    }
    // CAVLC: no cabac_init_idc.
    w.put_se(h.slice_qp_delta);
    // deblocking_filter_control_present_flag is 1.
    w.put_ue(0); // disable_deblocking_filter_idc: filter on
    w.put_se(0); // slice_alpha_c0_offset_div2
    w.put_se(0); // slice_beta_offset_div2
    let bits = w.bit_len();
    let mut body = w.into_bytes();
    let nal_type = if h.idr { NAL_IDR } else { NAL_NON_IDR };
    body[0] = (h.nal_ref_idc() << 5) | nal_type;
    let mut data = vec![0, 0, 0, 1];
    data.extend_from_slice(&body);
    PackedHeader {
        data,
        bit_length: (32 + bits) as u32,
    }
}

/// `escape_rbsp` of a payload, re-exported for callers that build their own NAL units.
pub fn escape(rbsp: &[u8]) -> Vec<u8> {
    escape_rbsp(rbsp)
}
