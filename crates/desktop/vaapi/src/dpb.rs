//! The decoded picture buffer: reference marking (8.2.5), reference list construction (8.2.4)
//! and output order (C.4), for frame pictures.
//!
//! Frames are kept by their VA surface. The buffer is bounded: at most `size` frames after every
//! [`Dpb::store`], which bumps (outputs the smallest POC first) whenever it would hold more or
//! more pictures wait for output than the stream's reordering allows.

use crate::error::Error;
use crate::ffi::VASurfaceID;
use crate::parse::slice::{Mmco, RefMod, SliceKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DpbParams {
    /// `MaxFrameNum`.
    pub max_frame_num: u32,
    pub max_num_ref_frames: u32,
    /// Frames the buffer may hold after a picture is stored.
    pub size: usize,
    /// Pictures that may wait for output before the smallest POC is bumped.
    pub num_reorder: usize,
}

/// A frame as a reference list or the picture parameters name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefPic {
    pub surface: VASurfaceID,
    /// `FrameNum` of a short-term frame, `LongTermFrameIdx` of a long-term one (what libva wants
    /// in `VAPictureH264.frame_idx`).
    pub frame_idx: u32,
    pub long_term: bool,
    pub top: i32,
    pub bottom: i32,
}

/// The picture just decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CurrentPic {
    pub surface: VASurfaceID,
    pub frame_num: u32,
    pub top: i32,
    pub bottom: i32,
}

/// What the slice header says about marking the picture.
#[derive(Clone, Copy, Debug)]
pub struct Marking<'a> {
    pub idr: bool,
    pub is_ref: bool,
    pub long_term_reference: bool,
    /// `Some` with `adaptive_ref_pic_marking_mode_flag`.
    pub mmco: Option<&'a [Mmco]>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Surfaces to output now, in order. Read them before reusing any of `freed`.
    pub output: Vec<VASurfaceID>,
    /// Surfaces nothing needs any more (not a reference, already output).
    pub freed: Vec<VASurfaceID>,
    /// The POC of the stored picture; it restarts at 0 after `memory_management_control_operation` 5.
    pub current_poc: (i32, i32),
    /// The picture had `memory_management_control_operation` 5.
    pub mmco5: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RefState {
    Unused,
    Short,
    Long(u32),
}

#[derive(Clone, Copy, Debug)]
struct Frame {
    surface: VASurfaceID,
    frame_num: u32,
    top: i32,
    bottom: i32,
    state: RefState,
    waiting: bool,
}

impl Frame {
    fn poc(&self) -> i32 {
        self.top.min(self.bottom)
    }

    fn as_ref_pic(&self) -> RefPic {
        let (frame_idx, long_term) = match self.state {
            RefState::Long(idx) => (idx, true),
            _ => (self.frame_num, false),
        };
        RefPic {
            surface: self.surface,
            frame_idx,
            long_term,
            top: self.top,
            bottom: self.bottom,
        }
    }
}

fn bad(msg: &str) -> Error {
    Error::Output(msg.to_string())
}

#[derive(Debug)]
pub struct Dpb {
    p: DpbParams,
    frames: Vec<Frame>,
    /// `MaxLongTermFrameIdx`; `None` is "no long-term frame indices".
    max_long_idx: Option<u32>,
}

impl Dpb {
    pub fn new(p: DpbParams) -> Self {
        Self {
            p,
            frames: Vec::new(),
            max_long_idx: None,
        }
    }

    /// Frames held (references and pictures waiting for output).
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Frames used for reference, short-term and long-term.
    pub fn refs(&self) -> Vec<RefPic> {
        self.frames
            .iter()
            .filter(|f| f.state != RefState::Unused)
            .map(Frame::as_ref_pic)
            .collect()
    }

    fn frame_num_wrap(&self, f: &Frame, cur_frame_num: u32) -> i32 {
        if f.frame_num > cur_frame_num {
            f.frame_num as i32 - self.p.max_frame_num as i32
        } else {
            f.frame_num as i32
        }
    }

    /// The reference picture lists of a slice, `active[x]` entries each (empty slots are `None`).
    /// `mods` are the slice's `ref_pic_list_modification` commands.
    pub fn build_lists(
        &self,
        kind: SliceKind,
        frame_num: u32,
        cur_poc: i32,
        active: [u32; 2],
        mods: [&[RefMod]; 2],
    ) -> Result<[Vec<Option<RefPic>>; 2], Error> {
        let mut shorts: Vec<(i32, &Frame)> = self
            .frames
            .iter()
            .filter(|f| f.state == RefState::Short)
            .map(|f| (self.frame_num_wrap(f, frame_num), f))
            .collect();
        let mut longs: Vec<(u32, &Frame)> = self
            .frames
            .iter()
            .filter_map(|f| match f.state {
                RefState::Long(idx) => Some((idx, f)),
                _ => None,
            })
            .collect();
        longs.sort_by_key(|&(idx, _)| idx);
        let long_pics: Vec<RefPic> = longs.iter().map(|(_, f)| f.as_ref_pic()).collect();
        let mut init: [Vec<RefPic>; 2] = Default::default();
        match kind {
            SliceKind::I => {}
            SliceKind::P => {
                shorts.sort_by_key(|&(wrap, _)| std::cmp::Reverse(wrap));
                init[0] = shorts
                    .iter()
                    .map(|(_, f)| f.as_ref_pic())
                    .chain(long_pics.iter().copied())
                    .collect();
            }
            SliceKind::B => {
                let mut before: Vec<&Frame> = shorts
                    .iter()
                    .map(|&(_, f)| f)
                    .filter(|f| f.poc() < cur_poc)
                    .collect();
                let mut after: Vec<&Frame> = shorts
                    .iter()
                    .map(|&(_, f)| f)
                    .filter(|f| f.poc() > cur_poc)
                    .collect();
                before.sort_by_key(|f| std::cmp::Reverse(f.poc()));
                after.sort_by_key(|f| f.poc());
                let pics = |v: &[&Frame]| v.iter().map(|f| f.as_ref_pic()).collect::<Vec<_>>();
                init[0] = [pics(&before), pics(&after), long_pics.clone()].concat();
                init[1] = [pics(&after), pics(&before), long_pics].concat();
                if init[1].len() > 1 && init[0] == init[1] {
                    init[1].swap(0, 1);
                }
            }
        }
        let mut out: [Vec<Option<RefPic>>; 2] = Default::default();
        for x in 0..2 {
            let n = active[x] as usize;
            let mut list: Vec<Option<RefPic>> = init[x].iter().take(n).copied().map(Some).collect();
            list.resize(n, None);
            if !mods[x].is_empty() {
                self.modify_list(&mut list, mods[x], frame_num, &shorts)?;
            }
            out[x] = list;
        }
        Ok(out)
    }

    /// 8.2.4.3: apply `ref_pic_list_modification` commands to a list of `n` entries.
    fn modify_list(
        &self,
        list: &mut Vec<Option<RefPic>>,
        mods: &[RefMod],
        cur_frame_num: u32,
        shorts: &[(i32, &Frame)],
    ) -> Result<(), Error> {
        let n = list.len();
        let max = self.p.max_frame_num as i32;
        let cur = cur_frame_num as i32;
        let mut pred = cur;
        for (idx, m) in mods.iter().enumerate() {
            if idx >= n {
                return Err(bad("more list modifications than reference entries"));
            }
            let pic = match *m {
                RefMod::Subtract(d) | RefMod::Add(d) => {
                    let step = d as i32 + 1;
                    if step > max {
                        return Err(bad("abs_diff_pic_num is out of range"));
                    }
                    let mut no_wrap = if matches!(m, RefMod::Subtract(_)) {
                        pred - step
                    } else {
                        pred + step
                    };
                    if no_wrap < 0 {
                        no_wrap += max;
                    } else if no_wrap >= max {
                        no_wrap -= max;
                    }
                    pred = no_wrap;
                    let pic_num = if no_wrap > cur {
                        no_wrap - max
                    } else {
                        no_wrap
                    };
                    shorts
                        .iter()
                        .find(|&&(wrap, _)| wrap == pic_num)
                        .map(|&(_, f)| f.as_ref_pic())
                        .ok_or_else(|| {
                            bad("list modification names a missing short-term picture")
                        })?
                }
                RefMod::LongTerm(num) => self
                    .frames
                    .iter()
                    .find(|f| f.state == RefState::Long(num))
                    .map(Frame::as_ref_pic)
                    .ok_or_else(|| bad("list modification names a missing long-term picture"))?,
            };
            list.insert(idx, Some(pic));
            let idx = idx + 1;
            // Drop the later copy of the picture, then cut back to `n` entries.
            let mut keep = idx;
            for c in idx..list.len() {
                if list[c].map(|e| e.surface) != Some(pic.surface) {
                    list[keep] = list[c];
                    keep += 1;
                }
            }
            list.truncate(keep.min(n));
            list.resize(n, None);
        }
        Ok(())
    }

    /// Output every picture still waiting, smallest POC first, and forget every reference.
    /// Used before an IDR picture.
    pub fn flush_all(&mut self) -> Outcome {
        let mut out = Outcome::default();
        self.bump_all(&mut out);
        out.freed.extend(self.frames.drain(..).map(|f| f.surface));
        self.max_long_idx = None;
        out
    }

    fn bump_all(&mut self, out: &mut Outcome) {
        while let Some(s) = self.bump_one() {
            out.output.push(s);
        }
    }

    /// Mark the smallest POC output and return its surface.
    fn bump_one(&mut self) -> Option<VASurfaceID> {
        let f = self
            .frames
            .iter_mut()
            .filter(|f| f.waiting)
            .min_by_key(|f| f.poc())?;
        f.waiting = false;
        Some(f.surface)
    }

    fn sweep(&mut self, out: &mut Outcome) {
        self.frames.retain(|f| {
            let keep = f.state != RefState::Unused || f.waiting;
            if !keep {
                out.freed.push(f.surface);
            }
            keep
        });
    }

    /// Mark the picture just decoded, store it and bump what has to go out.
    pub fn store(&mut self, cur: CurrentPic, m: &Marking<'_>) -> Result<Outcome, Error> {
        let mut out = Outcome::default();
        let mut cur = cur;
        let mut current_long = None;
        if m.idr {
            for f in &mut self.frames {
                f.state = RefState::Unused;
            }
            self.max_long_idx = m.long_term_reference.then_some(0);
            if m.long_term_reference {
                current_long = Some(0);
            }
        } else if m.is_ref {
            match m.mmco {
                None => self.sliding_window(cur.frame_num)?,
                Some(ops) => {
                    current_long = self.apply_mmco(ops, &mut cur, &mut out)?;
                }
            }
        }
        if m.is_ref {
            let others = self
                .frames
                .iter()
                .filter(|f| f.state != RefState::Unused)
                .count();
            if others + 1 > self.p.max_num_ref_frames.max(1) as usize {
                return Err(bad("more reference frames than max_num_ref_frames"));
            }
        }
        out.current_poc = (cur.top, cur.bottom);
        self.frames.push(Frame {
            surface: cur.surface,
            frame_num: cur.frame_num,
            top: cur.top,
            bottom: cur.bottom,
            state: match (m.is_ref, current_long) {
                (false, _) => RefState::Unused,
                (true, Some(idx)) => RefState::Long(idx),
                (true, None) => RefState::Short,
            },
            waiting: true,
        });
        loop {
            self.sweep(&mut out);
            let waiting = self.frames.iter().filter(|f| f.waiting).count();
            if waiting <= self.p.num_reorder && self.frames.len() <= self.p.size {
                break;
            }
            match self.bump_one() {
                Some(s) => out.output.push(s),
                None => return Err(bad("the decoded picture buffer overflows")),
            }
        }
        Ok(out)
    }

    /// 8.2.5.3: with the buffer full of references, the oldest short-term frame goes.
    fn sliding_window(&mut self, cur_frame_num: u32) -> Result<(), Error> {
        let used = self
            .frames
            .iter()
            .filter(|f| f.state != RefState::Unused)
            .count();
        if used < self.p.max_num_ref_frames.max(1) as usize {
            return Ok(());
        }
        let oldest = (0..self.frames.len())
            .filter(|&i| self.frames[i].state == RefState::Short)
            .min_by_key(|&i| self.frame_num_wrap(&self.frames[i], cur_frame_num))
            .ok_or_else(|| bad("no short-term frame to slide out"))?;
        self.frames[oldest].state = RefState::Unused;
        Ok(())
    }

    /// 8.2.5.4. Returns the long-term index of the current picture, when an operation gave it one.
    fn apply_mmco(
        &mut self,
        ops: &[Mmco],
        cur: &mut CurrentPic,
        out: &mut Outcome,
    ) -> Result<Option<u32>, Error> {
        let mut current_long = None;
        for op in ops {
            match *op {
                Mmco::UnmarkShort { diff_minus1 } => {
                    let i = self.find_short(cur.frame_num, diff_minus1)?;
                    self.frames[i].state = RefState::Unused;
                }
                Mmco::UnmarkLong { long_term_pic_num } => {
                    let i = self
                        .frames
                        .iter()
                        .position(|f| f.state == RefState::Long(long_term_pic_num))
                        .ok_or_else(|| bad("marking names a missing long-term picture"))?;
                    self.frames[i].state = RefState::Unused;
                }
                Mmco::ShortToLong { diff_minus1, idx } => {
                    self.check_long_idx(idx)?;
                    let i = self.find_short(cur.frame_num, diff_minus1)?;
                    self.free_long_idx(idx, Some(i));
                    self.frames[i].state = RefState::Long(idx);
                }
                Mmco::MaxLongTermIdx { plus1 } => {
                    self.max_long_idx = plus1.checked_sub(1);
                    for f in &mut self.frames {
                        if let RefState::Long(idx) = f.state
                            && self.max_long_idx.is_none_or(|m| idx > m)
                        {
                            f.state = RefState::Unused;
                        }
                    }
                }
                Mmco::ClearAll => {
                    // Like an IDR for output: everything before this picture goes out first.
                    self.bump_all(out);
                    for f in &mut self.frames {
                        f.state = RefState::Unused;
                    }
                    self.max_long_idx = None;
                    let t = cur.top.min(cur.bottom);
                    cur.top -= t;
                    cur.bottom -= t;
                    cur.frame_num = 0;
                    out.mmco5 = true;
                    current_long = None;
                }
                Mmco::CurrentToLong { idx } => {
                    self.check_long_idx(idx)?;
                    self.free_long_idx(idx, None);
                    current_long = Some(idx);
                }
            }
        }
        Ok(current_long)
    }

    fn check_long_idx(&self, idx: u32) -> Result<(), Error> {
        match self.max_long_idx {
            Some(max) if idx <= max => Ok(()),
            _ => Err(bad("long-term frame index above MaxLongTermFrameIdx")),
        }
    }

    /// Unmark the long-term frame that holds `idx`, unless it is `keep` itself.
    fn free_long_idx(&mut self, idx: u32, keep: Option<usize>) {
        for (i, f) in self.frames.iter_mut().enumerate() {
            if f.state == RefState::Long(idx) && Some(i) != keep {
                f.state = RefState::Unused;
            }
        }
    }

    fn find_short(&self, cur_frame_num: u32, diff_minus1: u32) -> Result<usize, Error> {
        let pic_num = cur_frame_num as i64 - (i64::from(diff_minus1) + 1);
        (0..self.frames.len())
            .find(|&i| {
                self.frames[i].state == RefState::Short
                    && i64::from(self.frame_num_wrap(&self.frames[i], cur_frame_num)) == pic_num
            })
            .ok_or_else(|| bad("marking names a missing short-term picture"))
    }
}
