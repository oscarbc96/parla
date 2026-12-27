//! The sequence parameter set.

use super::reader::BitReader;
use super::scaling::{Scaling, ScalingSyntax};
use crate::error::Error;

/// The parts of the VUI the decoder uses (`bitstream_restriction`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VuiRestriction {
    pub max_num_reorder_frames: u32,
    pub max_dec_frame_buffering: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sps {
    pub profile_idc: u8,
    pub constraint_flags: u8,
    pub level_idc: u8,
    pub id: u32,
    pub chroma_format_idc: u32,
    pub separate_colour_plane: bool,
    pub bit_depth_luma: u32,
    pub bit_depth_chroma: u32,
    /// The sequence level scaling matrix (zig-zag order), `None` when the SPS has none (flat).
    pub scaling: Option<Scaling>,
    pub log2_max_frame_num: u32,
    pub poc_type: u32,
    pub log2_max_poc_lsb: u32,
    pub delta_pic_order_always_zero: bool,
    pub offset_for_non_ref_pic: i32,
    pub offset_for_top_to_bottom_field: i32,
    pub offset_for_ref_frame: Vec<i32>,
    pub max_num_ref_frames: u32,
    pub gaps_in_frame_num_allowed: bool,
    pub mb_width: u32,
    /// `pic_height_in_map_units`; the frame height in macroblocks when `frame_mbs_only`.
    pub map_height: u32,
    pub frame_mbs_only: bool,
    pub mb_adaptive_frame_field: bool,
    pub direct_8x8_inference: bool,
    /// `frame_crop_left/right/top/bottom_offset` in crop units (2 pixels for 4:2:0 frames).
    pub crop: [u32; 4],
    pub vui: Option<VuiRestriction>,
}

impl Sps {
    pub fn max_frame_num(&self) -> u32 {
        1 << self.log2_max_frame_num
    }

    /// Height in macroblocks of a frame.
    pub fn mb_height(&self) -> u32 {
        self.map_height * if self.frame_mbs_only { 1 } else { 2 }
    }

    /// Picture size in pixels after cropping.
    pub fn cropped_size(&self) -> (u32, u32) {
        let w = self.mb_width * 16;
        let h = self.mb_height() * 16;
        let unit_y = if self.frame_mbs_only { 2 } else { 4 };
        (
            w.saturating_sub(2 * (self.crop[0] + self.crop[1])),
            h.saturating_sub(unit_y * (self.crop[2] + self.crop[3])),
        )
    }

    /// `MaxDpbFrames` of table A-1 for the level and picture size (at most 16).
    pub fn max_dpb_frames(&self) -> u32 {
        let max_dpb_mbs: u32 = match self.level_idc {
            9 | 10 => 396,
            11 if self.constraint_flags & 0x10 != 0 && matches!(self.profile_idc, 66 | 77 | 88) => {
                396
            }
            11 => 900,
            12..=20 => 2376,
            21 => 4752,
            22 | 30 => 8100,
            31 => 18000,
            32 => 20480,
            40 | 41 => 32768,
            42 => 34816,
            50 => 110_400,
            51 | 52 => 184_320,
            _ => 696_320,
        };
        let frame_mbs = (self.mb_width * self.mb_height()).max(1);
        (max_dpb_mbs / frame_mbs).clamp(1, 16)
    }

    pub fn parse(rbsp: &[u8]) -> Result<Self, Error> {
        let mut r = BitReader::new(rbsp);
        let profile_idc = r.u(8)? as u8;
        let constraint_flags = r.u(8)? as u8;
        let level_idc = r.u(8)? as u8;
        let id = r.ue()?;
        if id > 31 {
            return Err(Error::Output("seq_parameter_set_id is out of range".into()));
        }
        let mut chroma_format_idc = 1;
        let mut separate_colour_plane = false;
        let (mut bit_depth_luma, mut bit_depth_chroma) = (8, 8);
        let mut scaling = None;
        if matches!(
            profile_idc,
            100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
        ) {
            chroma_format_idc = r.ue()?;
            if chroma_format_idc > 3 {
                return Err(Error::Output("chroma_format_idc is out of range".into()));
            }
            if chroma_format_idc == 3 {
                separate_colour_plane = r.flag()?;
            }
            bit_depth_luma = r.ue()? + 8;
            bit_depth_chroma = r.ue()? + 8;
            if bit_depth_luma > 14 || bit_depth_chroma > 14 {
                return Err(Error::Output("bit depth is out of range".into()));
            }
            let _qpprime_y_zero_transform_bypass = r.flag()?;
            if r.flag()? {
                let count = if chroma_format_idc == 3 { 12 } else { 8 };
                if count == 12 {
                    return Err(Error::Unsupported("4:4:4 video".into()));
                }
                scaling = Some(ScalingSyntax::parse(&mut r, count)?.resolve(None));
            }
        }
        let log2_max_frame_num = r.ue()? + 4;
        if log2_max_frame_num > 16 {
            return Err(Error::Output("log2_max_frame_num is out of range".into()));
        }
        let poc_type = r.ue()?;
        let (mut log2_max_poc_lsb, mut delta_pic_order_always_zero) = (4, false);
        let (mut offset_for_non_ref_pic, mut offset_for_top_to_bottom_field) = (0, 0);
        let mut offset_for_ref_frame = Vec::new();
        match poc_type {
            0 => {
                log2_max_poc_lsb = r.ue()? + 4;
                if log2_max_poc_lsb > 16 {
                    return Err(Error::Output("log2_max_poc_lsb is out of range".into()));
                }
            }
            1 => {
                delta_pic_order_always_zero = r.flag()?;
                offset_for_non_ref_pic = r.se()?;
                offset_for_top_to_bottom_field = r.se()?;
                let n = r.ue()?;
                if n > 255 {
                    return Err(Error::Output("poc cycle is too long".into()));
                }
                for _ in 0..n {
                    offset_for_ref_frame.push(r.se()?);
                }
            }
            2 => {}
            _ => return Err(Error::Output("pic_order_cnt_type is out of range".into())),
        }
        let max_num_ref_frames = r.ue()?;
        if max_num_ref_frames > 16 {
            return Err(Error::Output("max_num_ref_frames is out of range".into()));
        }
        let gaps_in_frame_num_allowed = r.flag()?;
        let mb_width = r.ue()? + 1;
        let map_height = r.ue()? + 1;
        if mb_width > 1024 || map_height > 1024 {
            return Err(Error::Output("picture size is out of range".into()));
        }
        let frame_mbs_only = r.flag()?;
        let mb_adaptive_frame_field = if frame_mbs_only { false } else { r.flag()? };
        let direct_8x8_inference = r.flag()?;
        let mut crop = [0; 4];
        if r.flag()? {
            for c in &mut crop {
                *c = r.ue()?;
            }
        }
        let vui = if r.flag()? {
            parse_vui(&mut r).unwrap_or(None)
        } else {
            None
        };
        Ok(Self {
            profile_idc,
            constraint_flags,
            level_idc,
            id,
            chroma_format_idc,
            separate_colour_plane,
            bit_depth_luma,
            bit_depth_chroma,
            scaling,
            log2_max_frame_num,
            poc_type,
            log2_max_poc_lsb,
            delta_pic_order_always_zero,
            offset_for_non_ref_pic,
            offset_for_top_to_bottom_field,
            offset_for_ref_frame,
            max_num_ref_frames,
            gaps_in_frame_num_allowed,
            mb_width,
            map_height,
            frame_mbs_only,
            mb_adaptive_frame_field,
            direct_8x8_inference,
            crop,
            vui,
        })
    }
}

/// Skip everything of the VUI up to `bitstream_restriction` and read that.
fn parse_vui(r: &mut BitReader<'_>) -> Result<Option<VuiRestriction>, Error> {
    if r.flag()? {
        // aspect_ratio_info_present_flag: Extended_SAR carries the sample aspect ratio.
        if r.u(8)? == 255 {
            r.skip(32)?;
        }
    }
    if r.flag()? {
        r.skip(1)?; // overscan_appropriate_flag
    }
    if r.flag()? {
        r.skip(4)?; // video_format and video_full_range_flag
        if r.flag()? {
            r.skip(24)?; // colour description
        }
    }
    if r.flag()? {
        r.ue()?;
        r.ue()?; // chroma sample location
    }
    if r.flag()? {
        r.skip(65)?; // num_units_in_tick, time_scale, fixed_frame_rate_flag
    }
    let nal_hrd = r.flag()?;
    if nal_hrd {
        skip_hrd(r)?;
    }
    let vcl_hrd = r.flag()?;
    if vcl_hrd {
        skip_hrd(r)?;
    }
    if nal_hrd || vcl_hrd {
        r.skip(1)?; // low_delay_hrd_flag
    }
    r.skip(1)?; // pic_struct_present_flag
    if !r.flag()? {
        return Ok(None);
    }
    r.skip(1)?; // motion_vectors_over_pic_boundaries_flag
    for _ in 0..4 {
        r.ue()?; // max_bytes_per_pic_denom .. log2_max_mv_length_vertical
    }
    let max_num_reorder_frames = r.ue()?;
    let max_dec_frame_buffering = r.ue()?;
    if max_dec_frame_buffering > 16 || max_num_reorder_frames > max_dec_frame_buffering {
        return Ok(None);
    }
    Ok(Some(VuiRestriction {
        max_num_reorder_frames,
        max_dec_frame_buffering,
    }))
}

fn skip_hrd(r: &mut BitReader<'_>) -> Result<(), Error> {
    let cpb_cnt = r.ue()? + 1;
    if cpb_cnt > 32 {
        return Err(Error::Output("cpb_cnt is out of range".into()));
    }
    r.skip(8)?; // bit_rate_scale and cpb_size_scale
    for _ in 0..cpb_cnt {
        r.ue()?;
        r.ue()?;
        r.skip(1)?;
    }
    r.skip(20)
}
