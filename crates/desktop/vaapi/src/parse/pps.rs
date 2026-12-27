//! The picture parameter set.

use super::reader::BitReader;
use super::scaling::ScalingSyntax;
use crate::error::Error;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pps {
    pub id: u32,
    pub sps_id: u32,
    pub cabac: bool,
    pub bottom_field_pic_order_in_frame_present: bool,
    /// `num_ref_idx_l0/l1_default_active_minus1` plus one.
    pub num_ref_idx_default: [u32; 2],
    pub weighted_pred: bool,
    pub weighted_bipred_idc: u32,
    pub pic_init_qp_minus26: i32,
    pub pic_init_qs_minus26: i32,
    pub chroma_qp_index_offset: i32,
    pub deblocking_filter_control_present: bool,
    pub constrained_intra_pred: bool,
    pub redundant_pic_cnt_present: bool,
    pub transform_8x8_mode: bool,
    /// The picture level matrix as coded, resolved against the SPS when a slice uses it.
    pub scaling: Option<ScalingSyntax>,
    pub second_chroma_qp_index_offset: i32,
}

impl Pps {
    pub fn parse(rbsp: &[u8]) -> Result<Self, Error> {
        let mut r = BitReader::new(rbsp);
        let id = r.ue()?;
        let sps_id = r.ue()?;
        if id > 255 || sps_id > 31 {
            return Err(Error::Output("parameter set id is out of range".into()));
        }
        let cabac = r.flag()?;
        let bottom_field_pic_order_in_frame_present = r.flag()?;
        if r.ue()? > 0 {
            return Err(Error::Unsupported(
                "slice groups (FMO) are not supported".into(),
            ));
        }
        let l0 = r.ue()? + 1;
        let l1 = r.ue()? + 1;
        if l0 > 32 || l1 > 32 {
            return Err(Error::Output("num_ref_idx_default is out of range".into()));
        }
        let weighted_pred = r.flag()?;
        let weighted_bipred_idc = r.u(2)?;
        let pic_init_qp_minus26 = r.se()?;
        let pic_init_qs_minus26 = r.se()?;
        let chroma_qp_index_offset = r.se()?;
        let deblocking_filter_control_present = r.flag()?;
        let constrained_intra_pred = r.flag()?;
        let redundant_pic_cnt_present = r.flag()?;
        let mut transform_8x8_mode = false;
        let mut scaling = None;
        let mut second_chroma_qp_index_offset = chroma_qp_index_offset;
        if r.more_rbsp_data() {
            transform_8x8_mode = r.flag()?;
            if r.flag()? {
                // 4:2:0 only: six 4x4 lists and, with the 8x8 transform, two 8x8 lists.
                let count = 6 + if transform_8x8_mode { 2 } else { 0 };
                scaling = Some(ScalingSyntax::parse(&mut r, count)?);
            }
            second_chroma_qp_index_offset = r.se()?;
        }
        Ok(Self {
            id,
            sps_id,
            cabac,
            bottom_field_pic_order_in_frame_present,
            num_ref_idx_default: [l0, l1],
            weighted_pred,
            weighted_bipred_idc,
            pic_init_qp_minus26,
            pic_init_qs_minus26,
            chroma_qp_index_offset,
            deblocking_filter_control_present,
            constrained_intra_pred,
            redundant_pic_cnt_present,
            transform_8x8_mode,
            scaling,
            second_chroma_qp_index_offset,
        })
    }
}
