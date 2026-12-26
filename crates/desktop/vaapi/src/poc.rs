//! Picture order count (clause 8.2.1) for frame pictures, all three `pic_order_cnt_type`s.

use crate::parse::slice::SliceHeader;
use crate::parse::sps::Sps;

/// What the slice header says about the order of the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PocInput {
    pub idr: bool,
    /// `nal_ref_idc != 0`.
    pub is_ref: bool,
    pub frame_num: u32,
    pub poc_lsb: u32,
    pub delta_bottom: i32,
    pub delta: [i32; 2],
}

impl PocInput {
    pub fn from_slice(h: &SliceHeader) -> Self {
        Self {
            idr: h.idr,
            is_ref: h.nal_ref_idc != 0,
            frame_num: h.frame_num,
            poc_lsb: h.poc_lsb,
            delta_bottom: h.delta_poc_bottom,
            delta: h.delta_poc,
        }
    }
}

/// The order counts of one picture, with what the next picture needs from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Poc {
    pub top: i32,
    pub bottom: i32,
    /// `PicOrderCntMsb` (type 0).
    pub msb: i32,
    /// `FrameNumOffset` (types 1 and 2).
    pub frame_num_offset: i32,
}

/// The state carried from picture to picture.
#[derive(Clone, Debug, Default)]
pub struct PocState {
    prev_msb: i32,
    prev_lsb: u32,
    prev_frame_num: u32,
    prev_frame_num_offset: i32,
}

impl PocState {
    pub fn compute(&self, sps: &Sps, i: &PocInput) -> Poc {
        let max_frame_num = sps.max_frame_num() as i32;
        let frame_num_offset = if i.idr {
            0
        } else if self.prev_frame_num > i.frame_num {
            self.prev_frame_num_offset + max_frame_num
        } else {
            self.prev_frame_num_offset
        };
        match sps.poc_type {
            0 => {
                let (prev_msb, prev_lsb) = if i.idr {
                    (0, 0)
                } else {
                    (self.prev_msb, self.prev_lsb)
                };
                let max_lsb = 1i32 << sps.log2_max_poc_lsb;
                let (lsb, prev_lsb) = (i.poc_lsb as i32, prev_lsb as i32);
                let msb = if lsb < prev_lsb && prev_lsb - lsb >= max_lsb / 2 {
                    prev_msb + max_lsb
                } else if lsb > prev_lsb && lsb - prev_lsb > max_lsb / 2 {
                    prev_msb - max_lsb
                } else {
                    prev_msb
                };
                let top = msb + lsb;
                Poc {
                    top,
                    bottom: top + i.delta_bottom,
                    msb,
                    frame_num_offset,
                }
            }
            1 => {
                let cycle = sps.offset_for_ref_frame.len() as i32;
                let mut abs = if cycle != 0 {
                    frame_num_offset + i.frame_num as i32
                } else {
                    0
                };
                if !i.is_ref && abs > 0 {
                    abs -= 1;
                }
                let mut expected = 0;
                if abs > 0 {
                    let per_cycle: i32 = sps.offset_for_ref_frame.iter().sum();
                    let (cycle_cnt, in_cycle) = ((abs - 1) / cycle, ((abs - 1) % cycle) as usize);
                    expected = cycle_cnt * per_cycle
                        + sps.offset_for_ref_frame[..=in_cycle].iter().sum::<i32>();
                }
                if !i.is_ref {
                    expected += sps.offset_for_non_ref_pic;
                }
                let top = expected + i.delta[0];
                Poc {
                    top,
                    bottom: top + sps.offset_for_top_to_bottom_field + i.delta[1],
                    msb: 0,
                    frame_num_offset,
                }
            }
            _ => {
                let temp = if i.idr {
                    0
                } else if i.is_ref {
                    2 * (frame_num_offset + i.frame_num as i32)
                } else {
                    2 * (frame_num_offset + i.frame_num as i32) - 1
                };
                Poc {
                    top: temp,
                    bottom: temp,
                    msb: 0,
                    frame_num_offset,
                }
            }
        }
    }

    /// Remember the picture once it is decoded. `mmco5_top` is its `TopFieldOrderCnt` after
    /// `memory_management_control_operation` 5, when it had one.
    pub fn commit(&mut self, i: &PocInput, p: &Poc, mmco5_top: Option<i32>) {
        match mmco5_top {
            Some(top) => {
                self.prev_frame_num = 0;
                self.prev_frame_num_offset = 0;
                if i.is_ref {
                    self.prev_msb = 0;
                    self.prev_lsb = top.max(0) as u32;
                }
            }
            None => {
                self.prev_frame_num = i.frame_num;
                self.prev_frame_num_offset = p.frame_num_offset;
                if i.is_ref {
                    self.prev_msb = p.msb;
                    self.prev_lsb = i.poc_lsb;
                }
            }
        }
    }
}
