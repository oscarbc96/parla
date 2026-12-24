//! The slice header, up to where the slice data starts.

use super::nal::{NAL_IDR, NalHeader};
use super::pps::Pps;
use super::reader::BitReader;
use super::sps::Sps;
use crate::error::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceKind {
    P,
    B,
    I,
}

/// One `modification_of_pic_nums_idc` command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefMod {
    /// idc 0: subtract `abs_diff_pic_num_minus1 + 1` from the predicted picture number.
    Subtract(u32),
    /// idc 1: add it.
    Add(u32),
    /// idc 2: the picture with this `long_term_pic_num`.
    LongTerm(u32),
}

/// One `memory_management_control_operation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mmco {
    /// 1: a short-term picture is no longer used for reference.
    UnmarkShort { diff_minus1: u32 },
    /// 2: a long-term picture is no longer used.
    UnmarkLong { long_term_pic_num: u32 },
    /// 3: a short-term picture becomes long-term with this index.
    ShortToLong { diff_minus1: u32, idx: u32 },
    /// 4: `MaxLongTermFrameIdx` is `plus1 - 1` (none when 0).
    MaxLongTermIdx { plus1: u32 },
    /// 5: nothing is a reference any more.
    ClearAll,
    /// 6: the current picture becomes long-term with this index.
    CurrentToLong { idx: u32 },
}

/// A `pred_weight_table` entry; absent weights are the defaults (`1 << denom`, offset 0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WeightEntry {
    pub luma_flag: bool,
    pub luma_weight: i32,
    pub luma_offset: i32,
    pub chroma_flag: bool,
    pub chroma_weight: [i32; 2],
    pub chroma_offset: [i32; 2],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PredWeight {
    pub luma_log2_denom: u32,
    pub chroma_log2_denom: u32,
    pub l0: Vec<WeightEntry>,
    pub l1: Vec<WeightEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SliceHeader {
    pub nal_ref_idc: u8,
    pub idr: bool,
    pub first_mb_in_slice: u32,
    pub kind: SliceKind,
    pub pps_id: u32,
    pub frame_num: u32,
    pub field_pic: bool,
    pub bottom_field: bool,
    pub idr_pic_id: u32,
    pub poc_lsb: u32,
    pub delta_poc_bottom: i32,
    pub delta_poc: [i32; 2],
    pub redundant_pic_cnt: u32,
    pub direct_spatial_mv_pred: bool,
    /// Active reference counts of list 0 and list 1 (after `num_ref_idx_active_override`).
    pub num_ref_idx_active: [u32; 2],
    pub ref_mods: [Vec<RefMod>; 2],
    pub pred_weight: Option<PredWeight>,
    pub no_output_of_prior_pics: bool,
    pub long_term_reference: bool,
    /// `Some` when `adaptive_ref_pic_marking_mode_flag` is set.
    pub mmco: Option<Vec<Mmco>>,
    pub cabac_init_idc: u32,
    pub slice_qp_delta: i32,
    pub disable_deblocking_filter_idc: u32,
    pub slice_alpha_c0_offset_div2: i32,
    pub slice_beta_offset_div2: i32,
    /// Bits of the (unescaped) NAL payload after the one byte NAL header that the header takes;
    /// the slice data starts right behind them.
    pub header_bits: usize,
}

impl SliceHeader {
    /// Parse the header of the slice NAL unit whose unescaped payload (without the NAL header
    /// byte) is `rbsp`. `find` gives the PPS and its SPS for a `pic_parameter_set_id`.
    pub fn parse<'a>(
        rbsp: &[u8],
        nal: NalHeader,
        find: impl Fn(u32) -> Option<(&'a Pps, &'a Sps)>,
    ) -> Result<Self, Error> {
        let mut r = BitReader::new(rbsp);
        let idr = nal.unit_type == NAL_IDR;
        let first_mb_in_slice = r.ue()?;
        let kind = match r.ue()? {
            0 | 5 => SliceKind::P,
            1 | 6 => SliceKind::B,
            2 | 7 => SliceKind::I,
            3 | 4 | 8 | 9 => {
                return Err(Error::Unsupported("SP and SI slices".into()));
            }
            _ => return Err(Error::Output("slice_type is out of range".into())),
        };
        let pps_id = r.ue()?;
        let (pps, sps) = find(pps_id)
            .ok_or_else(|| Error::Output(format!("slice refers to a missing PPS {pps_id}")))?;
        if sps.separate_colour_plane {
            r.skip(2)?; // colour_plane_id
        }
        let frame_num = r.u(sps.log2_max_frame_num)?;
        let (mut field_pic, mut bottom_field) = (false, false);
        if !sps.frame_mbs_only {
            field_pic = r.flag()?;
            if field_pic {
                bottom_field = r.flag()?;
            }
        }
        let idr_pic_id = if idr { r.ue()? } else { 0 };
        let (mut poc_lsb, mut delta_poc_bottom, mut delta_poc) = (0, 0, [0, 0]);
        if sps.poc_type == 0 {
            poc_lsb = r.u(sps.log2_max_poc_lsb)?;
            if pps.bottom_field_pic_order_in_frame_present && !field_pic {
                delta_poc_bottom = r.se()?;
            }
        }
        if sps.poc_type == 1 && !sps.delta_pic_order_always_zero {
            delta_poc[0] = r.se()?;
            if pps.bottom_field_pic_order_in_frame_present && !field_pic {
                delta_poc[1] = r.se()?;
            }
        }
        let redundant_pic_cnt = if pps.redundant_pic_cnt_present {
            r.ue()?
        } else {
            0
        };
        let direct_spatial_mv_pred = if kind == SliceKind::B {
            r.flag()?
        } else {
            false
        };
        let mut num_ref_idx_active = [0, 0];
        if kind != SliceKind::I {
            num_ref_idx_active[0] = pps.num_ref_idx_default[0];
            if kind == SliceKind::B {
                num_ref_idx_active[1] = pps.num_ref_idx_default[1];
            }
            if r.flag()? {
                num_ref_idx_active[0] = r.ue()? + 1;
                if kind == SliceKind::B {
                    num_ref_idx_active[1] = r.ue()? + 1;
                }
            }
            let max = if field_pic { 32 } else { 16 };
            if num_ref_idx_active.iter().any(|&n| n > max) {
                return Err(Error::Output("num_ref_idx_active is out of range".into()));
            }
        }
        let mut ref_mods: [Vec<RefMod>; 2] = Default::default();
        if kind != SliceKind::I {
            let lists = if kind == SliceKind::B { 2 } else { 1 };
            for mods in ref_mods.iter_mut().take(lists) {
                if r.flag()? {
                    loop {
                        match r.ue()? {
                            0 => mods.push(RefMod::Subtract(r.ue()?)),
                            1 => mods.push(RefMod::Add(r.ue()?)),
                            2 => mods.push(RefMod::LongTerm(r.ue()?)),
                            3 => break,
                            _ => {
                                return Err(Error::Output(
                                    "modification_of_pic_nums_idc is out of range".into(),
                                ));
                            }
                        }
                        if mods.len() > 33 {
                            return Err(Error::Output("too many list modifications".into()));
                        }
                    }
                }
            }
        }
        let chroma = !sps.separate_colour_plane && sps.chroma_format_idc != 0;
        let pred_weight = if (pps.weighted_pred && kind == SliceKind::P)
            || (pps.weighted_bipred_idc == 1 && kind == SliceKind::B)
        {
            Some(parse_pred_weight(&mut r, kind, num_ref_idx_active, chroma)?)
        } else {
            None
        };
        let (mut no_output_of_prior_pics, mut long_term_reference) = (false, false);
        let mut mmco = None;
        if nal.ref_idc != 0 {
            if idr {
                no_output_of_prior_pics = r.flag()?;
                long_term_reference = r.flag()?;
            } else if r.flag()? {
                mmco = Some(parse_mmco(&mut r)?);
            }
        }
        let cabac_init_idc = if pps.cabac && kind != SliceKind::I {
            let v = r.ue()?;
            if v > 2 {
                return Err(Error::Output("cabac_init_idc is out of range".into()));
            }
            v
        } else {
            0
        };
        let slice_qp_delta = r.se()?;
        let (mut disable_deblocking_filter_idc, mut alpha, mut beta) = (0, 0, 0);
        if pps.deblocking_filter_control_present {
            disable_deblocking_filter_idc = r.ue()?;
            if disable_deblocking_filter_idc > 2 {
                return Err(Error::Output(
                    "disable_deblocking_filter_idc is out of range".into(),
                ));
            }
            if disable_deblocking_filter_idc != 1 {
                alpha = r.se()?;
                beta = r.se()?;
            }
        }
        Ok(Self {
            nal_ref_idc: nal.ref_idc,
            idr,
            first_mb_in_slice,
            kind,
            pps_id,
            frame_num,
            field_pic,
            bottom_field,
            idr_pic_id,
            poc_lsb,
            delta_poc_bottom,
            delta_poc,
            redundant_pic_cnt,
            direct_spatial_mv_pred,
            num_ref_idx_active,
            ref_mods,
            pred_weight,
            no_output_of_prior_pics,
            long_term_reference,
            mmco,
            cabac_init_idc,
            slice_qp_delta,
            disable_deblocking_filter_idc,
            slice_alpha_c0_offset_div2: alpha,
            slice_beta_offset_div2: beta,
            header_bits: r.pos(),
        })
    }
}

fn parse_pred_weight(
    r: &mut BitReader<'_>,
    kind: SliceKind,
    active: [u32; 2],
    chroma: bool,
) -> Result<PredWeight, Error> {
    let luma_log2_denom = r.ue()?;
    let chroma_log2_denom = if chroma { r.ue()? } else { 0 };
    if luma_log2_denom > 7 || chroma_log2_denom > 7 {
        return Err(Error::Output("weight denominator is out of range".into()));
    }
    let mut table = |count: u32| -> Result<Vec<WeightEntry>, Error> {
        let mut out = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let mut e = WeightEntry {
                luma_flag: false,
                luma_weight: 1 << luma_log2_denom,
                luma_offset: 0,
                chroma_flag: false,
                chroma_weight: [1 << chroma_log2_denom; 2],
                chroma_offset: [0; 2],
            };
            if r.flag()? {
                e.luma_flag = true;
                e.luma_weight = r.se()?;
                e.luma_offset = r.se()?;
            }
            if chroma && r.flag()? {
                e.chroma_flag = true;
                for j in 0..2 {
                    e.chroma_weight[j] = r.se()?;
                    e.chroma_offset[j] = r.se()?;
                }
            }
            out.push(e);
        }
        Ok(out)
    };
    let l0 = table(active[0])?;
    let l1 = if kind == SliceKind::B {
        table(active[1])?
    } else {
        Vec::new()
    };
    Ok(PredWeight {
        luma_log2_denom,
        chroma_log2_denom,
        l0,
        l1,
    })
}

fn parse_mmco(r: &mut BitReader<'_>) -> Result<Vec<Mmco>, Error> {
    let mut ops = Vec::new();
    loop {
        let op = match r.ue()? {
            0 => break,
            1 => Mmco::UnmarkShort {
                diff_minus1: r.ue()?,
            },
            2 => Mmco::UnmarkLong {
                long_term_pic_num: r.ue()?,
            },
            3 => Mmco::ShortToLong {
                diff_minus1: r.ue()?,
                idx: r.ue()?,
            },
            4 => Mmco::MaxLongTermIdx { plus1: r.ue()? },
            5 => Mmco::ClearAll,
            6 => Mmco::CurrentToLong { idx: r.ue()? },
            _ => {
                return Err(Error::Output(
                    "memory_management_control_operation is out of range".into(),
                ));
            }
        };
        ops.push(op);
        if ops.len() > 66 {
            return Err(Error::Output("too many marking operations".into()));
        }
    }
    Ok(ops)
}
