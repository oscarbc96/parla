//! The decoder's sequencing, written against a small trait so it runs without a GPU.
//!
//! [`DecoderCore`] takes Annex B, keeps the parameter sets, the picture order count and the
//! decoded picture buffer, builds the VA picture, quantiser and slice buffers, drives
//! `begin / render / end / sync` through [`DecVa`] and turns the surfaces the DPB releases for
//! output into I420 frames. The real libva calls live behind [`DecVa`] in `real_dec.rs`; tests
//! use a fake that records every call.

use std::collections::VecDeque;
use std::sync::Arc;

use crate::dpb::{CurrentPic, Dpb, DpbParams, Marking, RefPic};
use crate::engine::PodBuf;
use crate::error::Error;
use crate::ffi::*;
use crate::parse::nal::{
    NAL_DATA_PARTITION_A, NAL_DATA_PARTITION_C, NAL_IDR, NAL_NON_IDR, NAL_PPS, NAL_SPS, NalHeader,
    split_annexb, unescape,
};
use crate::parse::pps::Pps;
use crate::parse::scaling::Scaling;
use crate::parse::slice::{SliceHeader, SliceKind};
use crate::parse::sps::Sps;
use crate::poc::{PocInput, PocState};

/// Decoded frames waiting to be handed out; the oldest is dropped beyond this.
pub const MAX_QUEUED_FRAMES: usize = 17;

/// Bit positions inside `VAPictureParameterBufferH264.seq_fields` and `.pic_fields`, checked
/// against libva's header (`tests/layout/bitfields.c`).
pub mod fields {
    pub const SEQ_CHROMA_FORMAT_IDC: u32 = 0;
    pub const SEQ_GAPS_IN_FRAME_NUM: u32 = 3;
    pub const SEQ_FRAME_MBS_ONLY: u32 = 4;
    pub const SEQ_MB_ADAPTIVE_FRAME_FIELD: u32 = 5;
    pub const SEQ_DIRECT_8X8_INFERENCE: u32 = 6;
    pub const SEQ_MIN_LUMA_BI_PRED_SIZE_8X8: u32 = 7;
    pub const SEQ_LOG2_MAX_FRAME_NUM_MINUS4: u32 = 8;
    pub const SEQ_PIC_ORDER_CNT_TYPE: u32 = 12;
    pub const SEQ_LOG2_MAX_POC_LSB_MINUS4: u32 = 14;
    pub const SEQ_DELTA_PIC_ORDER_ALWAYS_ZERO: u32 = 18;

    pub const PIC_ENTROPY_CODING_MODE: u32 = 0;
    pub const PIC_WEIGHTED_PRED: u32 = 1;
    pub const PIC_WEIGHTED_BIPRED_IDC: u32 = 2;
    pub const PIC_TRANSFORM_8X8_MODE: u32 = 4;
    pub const PIC_FIELD_PIC: u32 = 5;
    pub const PIC_CONSTRAINED_INTRA_PRED: u32 = 6;
    pub const PIC_ORDER_PRESENT: u32 = 7;
    pub const PIC_DEBLOCKING_FILTER_CONTROL_PRESENT: u32 = 8;
    pub const PIC_REDUNDANT_PIC_CNT_PRESENT: u32 = 9;
    pub const PIC_REFERENCE_PIC: u32 = 10;
}

/// A mapped NV12 surface: the luma plane and the interleaved Cb/Cr plane, each with its pitch.
#[derive(Clone, Copy, Debug)]
pub struct Nv12Planes<'a> {
    pub y: &'a [u8],
    pub uv: &'a [u8],
    pub pitch_y: usize,
    pub pitch_uv: usize,
}

/// One decoded frame, cropped, as three tightly packed planes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedI420 {
    pub width: u32,
    pub height: u32,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
}

/// The libva operations the decoder needs. Buffer and surface IDs are libva's.
pub trait DecVa {
    /// The driver has a `VLD` entrypoint with a YUV 4:2:0 render target for this profile.
    fn supports(&mut self, profile: VAProfile) -> bool;
    /// Replace the config, context and surfaces: `n_surfaces` NV12 surfaces of the coded size.
    /// The previous surfaces are gone afterwards.
    fn configure(
        &mut self,
        profile: VAProfile,
        width: u32,
        height: u32,
        n_surfaces: usize,
    ) -> Result<Vec<VASurfaceID>, Error>;
    /// `vaCreateBuffer` with a copy of `data`.
    fn create_buffer(&mut self, ty: VABufferType, data: &[u8]) -> Result<VABufferID, Error>;
    /// `vaDestroyBuffer`; failures are ignored.
    fn destroy_buffer(&mut self, id: VABufferID);
    fn begin_picture(&mut self, surface: VASurfaceID) -> Result<(), Error>;
    fn render_picture(&mut self, buffers: &[VABufferID]) -> Result<(), Error>;
    fn end_picture(&mut self) -> Result<(), Error>;
    fn sync_surface(&mut self, surface: VASurfaceID) -> Result<(), Error>;
    /// Map the surface (`width` x `height` is the coded size) and hand its planes to `f`.
    fn read_surface(
        &mut self,
        surface: VASurfaceID,
        width: u32,
        height: u32,
        f: &mut dyn FnMut(Nv12Planes<'_>),
    ) -> Result<(), Error>;
}

/// A bounded FIFO of decoded frames: when it is full the oldest frame is dropped.
#[derive(Debug, Default)]
pub struct OutputQueue {
    frames: VecDeque<DecodedI420>,
}

impl OutputQueue {
    pub fn push(&mut self, frame: DecodedI420) {
        if self.frames.len() == MAX_QUEUED_FRAMES {
            self.frames.pop_front();
        }
        self.frames.push_back(frame);
    }

    pub fn pop(&mut self) -> Option<DecodedI420> {
        self.frames.pop_front()
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn clear(&mut self) {
        self.frames.clear();
    }
}

fn unsupported(what: &str) -> Error {
    Error::Unsupported(what.to_string())
}

fn bad(what: &str) -> Error {
    Error::Output(what.to_string())
}

/// What this decoder cannot do whatever the driver offers.
fn check_supported(sps: &Sps) -> Result<(), Error> {
    if !sps.frame_mbs_only {
        return Err(unsupported("interlaced video"));
    }
    if sps.separate_colour_plane || sps.chroma_format_idc != 1 {
        return Err(unsupported("anything but 4:2:0 video"));
    }
    if sps.bit_depth_luma != 8 || sps.bit_depth_chroma != 8 {
        return Err(unsupported("more than 8 bits per sample"));
    }
    Ok(())
}

/// The VA profile for the stream: the first the driver offers of those that can decode it.
/// `supports` is asked in order and stops at the first yes.
pub fn choose_profile(
    sps: &Sps,
    mut supports: impl FnMut(VAProfile) -> bool,
) -> Result<VAProfile, Error> {
    check_supported(sps)?;
    let constraint_set1 = sps.constraint_flags & 0x40 != 0;
    let candidates: &[VAProfile] = match sps.profile_idc {
        66 => &[
            VAProfileH264ConstrainedBaseline,
            VAProfileH264Main,
            VAProfileH264High,
        ],
        _ if constraint_set1 && sps.profile_idc == 77 => &[
            VAProfileH264ConstrainedBaseline,
            VAProfileH264Main,
            VAProfileH264High,
        ],
        77 => &[VAProfileH264Main, VAProfileH264High],
        100 | 110 => &[VAProfileH264High],
        _ => return Err(unsupported("this H.264 profile")),
    };
    candidates
        .iter()
        .copied()
        .find(|&p| supports(p))
        .ok_or_else(|| unsupported("the driver has no decoder for this H.264 profile"))
}

/// `(dpb size in frames, pictures that may wait for output)`.
fn dpb_layout(sps: &Sps) -> (usize, usize) {
    let max_ref = sps.max_num_ref_frames as usize;
    let no_reorder = sps.poc_type == 2
        || sps.profile_idc == 66
        || (sps.profile_idc == 77 && sps.constraint_flags & 0x40 != 0);
    let (size, reorder) = match sps.vui {
        Some(v) => (
            (v.max_dec_frame_buffering as usize).max(max_ref).max(1),
            v.max_num_reorder_frames as usize,
        ),
        // Nothing reorders: references are all the buffer holds.
        None if no_reorder => (max_ref.max(1), 0),
        // The standard's output order: the whole buffer may wait.
        None => {
            let size = (sps.max_dpb_frames() as usize).max(max_ref).max(1);
            (size, size)
        }
    };
    let size = size.min(16);
    (size, reorder.min(size))
}

pub fn seq_fields(sps: &Sps) -> u32 {
    use fields::*;
    let b = |v: bool, shift: u32| u32::from(v) << shift;
    (sps.chroma_format_idc & 3) << SEQ_CHROMA_FORMAT_IDC
        | b(sps.gaps_in_frame_num_allowed, SEQ_GAPS_IN_FRAME_NUM)
        | b(sps.frame_mbs_only, SEQ_FRAME_MBS_ONLY)
        | b(sps.mb_adaptive_frame_field, SEQ_MB_ADAPTIVE_FRAME_FIELD)
        | b(sps.direct_8x8_inference, SEQ_DIRECT_8X8_INFERENCE)
        | b(sps.level_idc >= 31, SEQ_MIN_LUMA_BI_PRED_SIZE_8X8)
        | (sps.log2_max_frame_num.saturating_sub(4) & 15) << SEQ_LOG2_MAX_FRAME_NUM_MINUS4
        | (sps.poc_type & 3) << SEQ_PIC_ORDER_CNT_TYPE
        | (sps.log2_max_poc_lsb.saturating_sub(4) & 15) << SEQ_LOG2_MAX_POC_LSB_MINUS4
        | b(
            sps.delta_pic_order_always_zero,
            SEQ_DELTA_PIC_ORDER_ALWAYS_ZERO,
        )
}

pub fn pic_fields(pps: &Pps, is_ref: bool) -> u32 {
    use fields::*;
    let b = |v: bool, shift: u32| u32::from(v) << shift;
    b(pps.cabac, PIC_ENTROPY_CODING_MODE)
        | b(pps.weighted_pred, PIC_WEIGHTED_PRED)
        | (pps.weighted_bipred_idc & 3) << PIC_WEIGHTED_BIPRED_IDC
        | b(pps.transform_8x8_mode, PIC_TRANSFORM_8X8_MODE)
        | b(pps.constrained_intra_pred, PIC_CONSTRAINED_INTRA_PRED)
        | b(
            pps.bottom_field_pic_order_in_frame_present,
            PIC_ORDER_PRESENT,
        )
        | b(
            pps.deblocking_filter_control_present,
            PIC_DEBLOCKING_FILTER_CONTROL_PRESENT,
        )
        | b(pps.redundant_pic_cnt_present, PIC_REDUNDANT_PIC_CNT_PRESENT)
        | b(is_ref, PIC_REFERENCE_PIC)
}

fn invalid_pic() -> VAPictureH264 {
    VAPictureH264 {
        picture_id: VA_INVALID_SURFACE,
        flags: VA_PICTURE_H264_INVALID,
        ..Default::default()
    }
}

fn va_pic(r: &RefPic) -> VAPictureH264 {
    VAPictureH264 {
        picture_id: r.surface,
        frame_idx: r.frame_idx,
        flags: if r.long_term {
            VA_PICTURE_H264_LONG_TERM_REFERENCE
        } else {
            VA_PICTURE_H264_SHORT_TERM_REFERENCE
        },
        TopFieldOrderCnt: r.top,
        BottomFieldOrderCnt: r.bottom,
        va_reserved: [0; VA_PADDING_LOW],
    }
}

fn picture_params(
    sps: &Sps,
    pps: &Pps,
    cur: &CurrentPic,
    refs: &[RefPic],
    is_ref: bool,
) -> PodBuf<VAPictureParameterBufferH264> {
    let mut p = PodBuf::<VAPictureParameterBufferH264>::zeroed();
    p.CurrPic = VAPictureH264 {
        picture_id: cur.surface,
        frame_idx: cur.frame_num,
        flags: 0,
        TopFieldOrderCnt: cur.top,
        BottomFieldOrderCnt: cur.bottom,
        va_reserved: [0; VA_PADDING_LOW],
    };
    p.ReferenceFrames = [invalid_pic(); 16];
    for (slot, r) in p.ReferenceFrames.iter_mut().zip(refs) {
        *slot = va_pic(r);
    }
    p.picture_width_in_mbs_minus1 = (sps.mb_width - 1) as u16;
    p.picture_height_in_mbs_minus1 = (sps.mb_height() - 1) as u16;
    p.bit_depth_luma_minus8 = 0;
    p.bit_depth_chroma_minus8 = 0;
    p.num_ref_frames = sps.max_num_ref_frames as u8;
    p.seq_fields = seq_fields(sps);
    p.pic_init_qp_minus26 = pps.pic_init_qp_minus26 as i8;
    p.pic_init_qs_minus26 = pps.pic_init_qs_minus26 as i8;
    p.chroma_qp_index_offset = pps.chroma_qp_index_offset as i8;
    p.second_chroma_qp_index_offset = pps.second_chroma_qp_index_offset as i8;
    p.pic_fields = pic_fields(pps, is_ref);
    p.frame_num = cur.frame_num as u16;
    p
}

/// The scaling lists in raster order: the PPS's against the SPS's, else the SPS's, else flat.
fn iq_matrix(sps: &Sps, pps: &Pps) -> PodBuf<VAIQMatrixBufferH264> {
    let lists: Scaling = match &pps.scaling {
        Some(syntax) => syntax.resolve(sps.scaling.as_ref()),
        None => sps.scaling.clone().unwrap_or_else(Scaling::flat),
    };
    let raster = lists.raster();
    let mut m = PodBuf::<VAIQMatrixBufferH264>::zeroed();
    m.ScalingList4x4 = raster.l4;
    m.ScalingList8x8 = raster.l8;
    m
}

fn slice_params(
    h: &SliceHeader,
    nal_len: usize,
    lists: &[Vec<Option<RefPic>>; 2],
) -> PodBuf<VASliceParameterBufferH264> {
    let mut buf = PodBuf::<VASliceParameterBufferH264>::zeroed();
    // One plain borrow, so disjoint fields can be borrowed at once.
    let s: &mut VASliceParameterBufferH264 = &mut buf;
    s.slice_data_size = nal_len as u32;
    s.slice_data_offset = 0;
    s.slice_data_flag = VA_SLICE_DATA_FLAG_ALL;
    // The NAL header byte plus the header bits, counted without emulation prevention bytes.
    s.slice_data_bit_offset = (8 + h.header_bits) as u16;
    s.first_mb_in_slice = h.first_mb_in_slice as u16;
    s.slice_type = match h.kind {
        SliceKind::P => 0,
        SliceKind::B => 1,
        SliceKind::I => 2,
    };
    s.direct_spatial_mv_pred_flag = u8::from(h.direct_spatial_mv_pred);
    s.num_ref_idx_l0_active_minus1 = h.num_ref_idx_active[0].saturating_sub(1) as u8;
    s.num_ref_idx_l1_active_minus1 = h.num_ref_idx_active[1].saturating_sub(1) as u8;
    s.cabac_init_idc = h.cabac_init_idc as u8;
    s.slice_qp_delta = h.slice_qp_delta as i8;
    s.disable_deblocking_filter_idc = h.disable_deblocking_filter_idc as u8;
    s.slice_alpha_c0_offset_div2 = h.slice_alpha_c0_offset_div2 as i8;
    s.slice_beta_offset_div2 = h.slice_beta_offset_div2 as i8;
    s.RefPicList0 = [invalid_pic(); 32];
    s.RefPicList1 = [invalid_pic(); 32];
    for (slot, r) in s.RefPicList0.iter_mut().zip(&lists[0]) {
        if let Some(r) = r {
            *slot = va_pic(r);
        }
    }
    for (slot, r) in s.RefPicList1.iter_mut().zip(&lists[1]) {
        if let Some(r) = r {
            *slot = va_pic(r);
        }
    }
    if let Some(w) = &h.pred_weight {
        s.luma_log2_weight_denom = w.luma_log2_denom as u8;
        s.chroma_log2_weight_denom = w.chroma_log2_denom as u8;
        for (list, entries) in [&w.l0, &w.l1].into_iter().enumerate() {
            let (lf, cf);
            let (lw, lo, cw, co) = if list == 0 {
                (
                    &mut s.luma_weight_l0,
                    &mut s.luma_offset_l0,
                    &mut s.chroma_weight_l0,
                    &mut s.chroma_offset_l0,
                )
            } else {
                (
                    &mut s.luma_weight_l1,
                    &mut s.luma_offset_l1,
                    &mut s.chroma_weight_l1,
                    &mut s.chroma_offset_l1,
                )
            };
            lf = entries.iter().any(|e| e.luma_flag);
            cf = entries.iter().any(|e| e.chroma_flag);
            for (i, e) in entries.iter().take(32).enumerate() {
                lw[i] = e.luma_weight as i16;
                lo[i] = e.luma_offset as i16;
                cw[i] = [e.chroma_weight[0] as i16, e.chroma_weight[1] as i16];
                co[i] = [e.chroma_offset[0] as i16, e.chroma_offset[1] as i16];
            }
            if list == 0 {
                s.luma_weight_l0_flag = u8::from(lf);
                s.chroma_weight_l0_flag = u8::from(cf);
            } else {
                s.luma_weight_l1_flag = u8::from(lf);
                s.chroma_weight_l1_flag = u8::from(cf);
            }
        }
    }
    buf
}

/// Deinterleave a cropped region of an NV12 surface into I420. `rect` is `(x, y, width,
/// height)` in luma pixels; the offsets and sizes are even, as 4:2:0 crop units are.
pub fn nv12_to_i420(planes: &Nv12Planes<'_>, rect: (usize, usize, usize, usize)) -> DecodedI420 {
    let (x, y, w, h) = rect;
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    // Room for the chroma behind the luma, so packing the frame later does not move the luma again.
    let mut out_y = Vec::with_capacity(w * h + 2 * cw * ch);
    for row in 0..h {
        let start = (y + row) * planes.pitch_y + x;
        out_y.extend_from_slice(&planes.y[start..start + w]);
    }
    let mut out_u = Vec::with_capacity(cw * ch);
    let mut out_v = Vec::with_capacity(cw * ch);
    // The mapped image may be uncached memory, where byte reads are slow: each row is copied in
    // one go into this cached scratch row and deinterleaved from there.
    let mut scratch = vec![0u8; cw * 2];
    for row in 0..ch {
        let start = (y / 2 + row) * planes.pitch_uv + (x / 2) * 2;
        scratch.copy_from_slice(&planes.uv[start..start + cw * 2]);
        out_u.extend(scratch.iter().step_by(2));
        out_v.extend(scratch.iter().skip(1).step_by(2));
    }
    DecodedI420 {
        width: w as u32,
        height: h as u32,
        y: out_y,
        u: out_u,
        v: out_v,
    }
}

/// Do the planes hold the region `rect` of a `coded` sized surface?
fn planes_cover(
    planes: &Nv12Planes<'_>,
    coded: (usize, usize),
    rect: (usize, usize, usize, usize),
) -> bool {
    let (x, y, w, h) = rect;
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    x + w <= coded.0
        && y + h <= coded.1
        && w > 0
        && h > 0
        && planes.pitch_y >= coded.0
        && planes.pitch_uv >= coded.0
        && planes.y.len() >= (y + h - 1) * planes.pitch_y + x + w
        && planes.uv.len() >= (y / 2 + ch - 1) * planes.pitch_uv + (x / 2) * 2 + cw * 2
}

/// What the surfaces and the DPB were built for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PoolKey {
    profile: VAProfile,
    width: u32,
    height: u32,
    dpb_size: usize,
}

struct Active {
    key: PoolKey,
    sps: Arc<Sps>,
    pool: Vec<VASurfaceID>,
    free: Vec<VASurfaceID>,
    dpb: Dpb,
    /// The luma rectangle shown: `(x, y, width, height)`.
    crop: (usize, usize, usize, usize),
}

impl Active {
    fn crop_of(sps: &Sps) -> (usize, usize, usize, usize) {
        let unit_y = if sps.frame_mbs_only { 2 } else { 4 };
        let (w, h) = sps.cropped_size();
        (
            2 * sps.crop[0] as usize,
            unit_y * sps.crop[2] as usize,
            w as usize,
            h as usize,
        )
    }
}

/// One slice of the picture being collected.
struct SliceUnit<'a> {
    nal: &'a [u8],
    header: SliceHeader,
}

/// Does `b` start a new picture after `a` (7.4.1.2.4)?
fn starts_new_picture(a: &SliceHeader, b: &SliceHeader) -> bool {
    a.frame_num != b.frame_num
        || a.pps_id != b.pps_id
        || a.field_pic != b.field_pic
        || a.bottom_field != b.bottom_field
        || (a.nal_ref_idc != b.nal_ref_idc && (a.nal_ref_idc == 0 || b.nal_ref_idc == 0))
        || a.poc_lsb != b.poc_lsb
        || a.delta_poc_bottom != b.delta_poc_bottom
        || a.delta_poc != b.delta_poc
        || a.idr != b.idr
        || (a.idr && a.idr_pic_id != b.idr_pic_id)
}

pub struct DecoderCore<V: DecVa> {
    va: V,
    spss: [Option<Arc<Sps>>; 32],
    ppss: Vec<Option<Arc<Pps>>>,
    active: Option<Active>,
    poc: PocState,
    /// Nothing is decoded until an IDR picture arrives.
    waiting_idr: bool,
    /// `PrevRefFrameNum`.
    prev_ref_frame_num: u32,
    output: OutputQueue,
}

impl<V: DecVa> DecoderCore<V> {
    pub fn new(va: V) -> Self {
        Self {
            va,
            spss: Default::default(),
            ppss: vec![None; 256],
            active: None,
            poc: PocState::default(),
            waiting_idr: true,
            prev_ref_frame_num: 0,
            output: OutputQueue::default(),
        }
    }

    pub fn va(&self) -> &V {
        &self.va
    }

    pub fn va_mut(&mut self) -> &mut V {
        &mut self.va
    }

    /// The next decoded frame that was queued behind the one `decode` returned, if any.
    pub fn next_frame(&mut self) -> Option<DecodedI420> {
        self.output.pop()
    }

    /// Decode the NAL units of `annexb` (normally one access unit) and return the oldest frame
    /// ready for display. Any error resets the decoder, which then waits for the next IDR
    /// picture and drops everything before it.
    pub fn decode(&mut self, annexb: &[u8]) -> Result<Option<DecodedI420>, Error> {
        match self.decode_nals(annexb) {
            Ok(()) => Ok(self.output.pop()),
            Err(e) => {
                self.reset();
                Err(e)
            }
        }
    }

    /// Forget every picture and wait for an IDR. Parameter sets and the surface pool stay.
    fn reset(&mut self) {
        self.waiting_idr = true;
        self.poc = PocState::default();
        self.prev_ref_frame_num = 0;
        self.output.clear();
        if let Some(a) = &mut self.active {
            a.dpb = Dpb::new(dpb_params(&a.sps));
            a.free = a.pool.clone();
        }
    }

    fn decode_nals(&mut self, annexb: &[u8]) -> Result<(), Error> {
        let mut pending: Vec<SliceUnit<'_>> = Vec::new();
        for nal in split_annexb(annexb) {
            let header = NalHeader::parse(nal[0])?;
            match header.unit_type {
                NAL_SPS | NAL_PPS => {
                    self.finish_picture(&mut pending)?;
                    let rbsp = unescape(&nal[1..]);
                    if header.unit_type == NAL_SPS {
                        let sps = Sps::parse(&rbsp)?;
                        let id = sps.id as usize;
                        self.spss[id] = Some(Arc::new(sps));
                    } else {
                        let pps = Pps::parse(&rbsp)?;
                        let id = pps.id as usize;
                        self.ppss[id] = Some(Arc::new(pps));
                    }
                }
                NAL_NON_IDR | NAL_IDR => {
                    if header.unit_type == NAL_NON_IDR && self.waiting_idr {
                        continue;
                    }
                    let rbsp = unescape(&nal[1..]);
                    let slice = SliceHeader::parse(&rbsp, header, |id| self.find_sets(id))?;
                    if slice.redundant_pic_cnt > 0 {
                        continue;
                    }
                    if pending
                        .last()
                        .is_some_and(|last| starts_new_picture(&last.header, &slice))
                    {
                        self.finish_picture(&mut pending)?;
                    }
                    pending.push(SliceUnit { nal, header: slice });
                }
                NAL_DATA_PARTITION_A..=NAL_DATA_PARTITION_C => {
                    return Err(unsupported("data partitioning"));
                }
                _ => {}
            }
        }
        self.finish_picture(&mut pending)
    }

    fn find_sets(&self, pps_id: u32) -> Option<(&Pps, &Sps)> {
        let pps = self.ppss.get(pps_id as usize)?.as_deref()?;
        let sps = self.spss.get(pps.sps_id as usize)?.as_deref()?;
        Some((pps, sps))
    }

    fn arcs(&self, pps_id: u32) -> Result<(Arc<Pps>, Arc<Sps>), Error> {
        let pps = self
            .ppss
            .get(pps_id as usize)
            .and_then(Clone::clone)
            .ok_or_else(|| bad("slice refers to a missing PPS"))?;
        let sps = self
            .spss
            .get(pps.sps_id as usize)
            .and_then(Clone::clone)
            .ok_or_else(|| bad("PPS refers to a missing SPS"))?;
        Ok((pps, sps))
    }

    /// Decode the collected slices as one picture.
    fn finish_picture(&mut self, pending: &mut Vec<SliceUnit<'_>>) -> Result<(), Error> {
        if pending.is_empty() {
            return Ok(());
        }
        let slices = std::mem::take(pending);
        self.decode_picture(&slices)
    }

    fn decode_picture(&mut self, slices: &[SliceUnit<'_>]) -> Result<(), Error> {
        let first = &slices[0].header;
        let (pps, sps) = self.arcs(first.pps_id)?;
        if first.idr {
            self.activate(&sps)?;
            self.waiting_idr = false;
        } else {
            let same = self
                .active
                .as_ref()
                .is_some_and(|a| Arc::ptr_eq(&a.sps, &sps) || *a.sps == *sps);
            if !same {
                return Err(bad("the SPS changed without an IDR picture"));
            }
            let max = sps.max_frame_num();
            let f = first.frame_num;
            // With gaps_in_frame_num_value_allowed_flag a gap is legal (7.4.3): the spec slides
            // the window with "non-existing" frames. We accept it without inserting any (a call
            // stream from a sender that drops frames on purpose); a picture that then needs a
            // missing reference fails in the reference list build and the decoder waits for an IDR.
            if !sps.gaps_in_frame_num_allowed
                && f != self.prev_ref_frame_num
                && f != (self.prev_ref_frame_num + 1) % max
            {
                return Err(bad("frame_num gap"));
            }
        }
        let input = PocInput::from_slice(first);
        let poc = self.poc.compute(&sps, &input);
        let is_ref = first.nal_ref_idc != 0;
        let active = self.active.as_mut().ok_or_else(|| bad("no active SPS"))?;
        let surface = active
            .free
            .pop()
            .ok_or_else(|| bad("no free surface for the picture"))?;
        let cur = CurrentPic {
            surface,
            frame_num: first.frame_num,
            top: poc.top,
            bottom: poc.bottom,
        };
        let refs = active.dpb.refs();
        let cur_poc = poc.top.min(poc.bottom);

        let mut buffers: Vec<VABufferID> = Vec::with_capacity(2 + 2 * slices.len());
        let rendered = self.render(
            &sps,
            &pps,
            &cur,
            &refs,
            cur_poc,
            is_ref,
            slices,
            &mut buffers,
        );
        for id in buffers {
            self.va.destroy_buffer(id);
        }
        rendered?;

        let active = self.active.as_mut().ok_or_else(|| bad("no active SPS"))?;
        let marking = Marking {
            idr: first.idr,
            is_ref,
            long_term_reference: first.long_term_reference,
            mmco: first.mmco.as_deref(),
        };
        let outcome = active.dpb.store(cur, &marking)?;
        let freed = outcome.freed.clone();
        self.emit(&outcome.output)?;
        if let Some(a) = &mut self.active {
            a.free.extend(freed);
        }
        let mmco5_top = outcome.mmco5.then_some(outcome.current_poc.0);
        self.poc.commit(&input, &poc, mmco5_top);
        if first.idr {
            self.prev_ref_frame_num = 0;
        } else if is_ref {
            self.prev_ref_frame_num = if outcome.mmco5 { 0 } else { first.frame_num };
        }
        Ok(())
    }

    /// Make the buffers and run begin, render and end. The ids are pushed to `buffers` as they
    /// are made so the caller can destroy them whatever happens.
    #[allow(clippy::too_many_arguments)]
    fn render(
        &mut self,
        sps: &Sps,
        pps: &Pps,
        cur: &CurrentPic,
        refs: &[RefPic],
        cur_poc: i32,
        is_ref: bool,
        slices: &[SliceUnit<'_>],
        buffers: &mut Vec<VABufferID>,
    ) -> Result<(), Error> {
        let pic = picture_params(sps, pps, cur, refs, is_ref);
        buffers.push(
            self.va
                .create_buffer(VAPictureParameterBufferType, pic.bytes())?,
        );
        let iq = iq_matrix(sps, pps);
        buffers.push(self.va.create_buffer(VAIQMatrixBufferType, iq.bytes())?);
        let dpb = &self
            .active
            .as_ref()
            .ok_or_else(|| bad("no active SPS"))?
            .dpb;
        for unit in slices {
            let h = &unit.header;
            let active_refs = if h.kind == SliceKind::I {
                [0, 0]
            } else {
                h.num_ref_idx_active
            };
            let lists = dpb.build_lists(
                h.kind,
                h.frame_num,
                cur_poc,
                active_refs,
                [&h.ref_mods[0], &h.ref_mods[1]],
            )?;
            let params = slice_params(h, unit.nal.len(), &lists);
            let p = self
                .va
                .create_buffer(VASliceParameterBufferType, params.bytes())?;
            buffers.push(p);
            buffers.push(self.va.create_buffer(VASliceDataBufferType, unit.nal)?);
        }
        self.va.begin_picture(cur.surface)?;
        let rendered = self.va.render_picture(buffers);
        let ended = self.va.end_picture();
        rendered?;
        ended
    }

    /// Make the surface pool for an IDR picture's SPS, keeping it when nothing changed.
    fn activate(&mut self, sps: &Arc<Sps>) -> Result<(), Error> {
        check_supported(sps)?;
        let profile = choose_profile(sps, |p| self.va.supports(p))?;
        let (dpb_size, _) = dpb_layout(sps);
        let key = PoolKey {
            profile,
            width: sps.mb_width * 16,
            height: sps.mb_height() * 16,
            dpb_size,
        };
        // Frames still waiting for output come out before the surfaces go.
        if let Some(a) = &mut self.active {
            let out = a.dpb.flush_all();
            self.emit(&out.output)?;
        }
        let crop = Active::crop_of(sps);
        let (cw, ch) = sps.cropped_size();
        if cw == 0
            || ch == 0
            || crop.0 + crop.2 > key.width as usize
            || crop.1 + crop.3 > key.height as usize
        {
            return Err(bad("the crop rectangle is empty or outside the picture"));
        }
        let reusable = self.active.as_ref().is_some_and(|a| a.key == key);
        if reusable {
            let a = self.active.as_mut().ok_or_else(|| bad("no active SPS"))?;
            a.sps = sps.clone();
            a.crop = crop;
            a.dpb = Dpb::new(dpb_params(sps));
            a.free = a.pool.clone();
        } else {
            self.active = None;
            let pool = self
                .va
                .configure(key.profile, key.width, key.height, dpb_size + 1)?;
            if pool.len() < dpb_size + 1 {
                return Err(bad("the driver made fewer surfaces than asked"));
            }
            self.active = Some(Active {
                key,
                sps: sps.clone(),
                free: pool.clone(),
                pool,
                dpb: Dpb::new(dpb_params(sps)),
                crop,
            });
        }
        self.poc = PocState::default();
        self.prev_ref_frame_num = 0;
        Ok(())
    }

    /// Read the surfaces in order into the output queue.
    fn emit(&mut self, surfaces: &[VASurfaceID]) -> Result<(), Error> {
        let Some(a) = &self.active else {
            return Ok(());
        };
        let (cw, ch) = (a.key.width, a.key.height);
        let crop = a.crop;
        for &s in surfaces {
            self.va.sync_surface(s)?;
            let mut frame = None;
            self.va.read_surface(s, cw, ch, &mut |planes| {
                if planes_cover(&planes, (cw as usize, ch as usize), crop) {
                    frame = Some(nv12_to_i420(&planes, crop));
                }
            })?;
            let frame =
                frame.ok_or_else(|| bad("the surface image is smaller than the picture"))?;
            self.output.push(frame);
        }
        Ok(())
    }
}

fn dpb_params(sps: &Sps) -> DpbParams {
    let (size, num_reorder) = dpb_layout(sps);
    DpbParams {
        max_frame_num: sps.max_frame_num(),
        max_num_ref_frames: sps.max_num_ref_frames,
        size,
        num_reorder,
    }
}
