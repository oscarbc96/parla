//! Picture order count, reference lists, reference marking and output order.

use vaapi::bits::BitWriter;
use vaapi::dpb::{CurrentPic, Dpb, DpbParams, Marking, RefPic};
use vaapi::parse::slice::{Mmco, RefMod, SliceKind};
use vaapi::parse::sps::Sps;
use vaapi::poc::{PocInput, PocState};

// ---- picture order count ---------------------------------------------------------------

/// An SPS with the given POC type, 16 values of frame_num and 16 of POC lsb.
fn sps(poc_type: u32) -> Sps {
    let mut w = BitWriter::new();
    w.put_bits(77, 8);
    w.put_bits(0, 8);
    w.put_bits(31, 8);
    w.put_ue(0);
    w.put_ue(0); // log2_max_frame_num_minus4: 16
    w.put_ue(poc_type);
    match poc_type {
        0 => w.put_ue(0), // log2_max_poc_lsb: 16
        1 => {
            w.put_bit(false); // delta_pic_order_always_zero
            w.put_se(-1); // offset_for_non_ref_pic
            w.put_se(0);
            w.put_ue(2); // two entries in the cycle
            w.put_se(4);
            w.put_se(6);
        }
        _ => {}
    }
    w.put_ue(2);
    w.put_bit(false);
    w.put_ue(1);
    w.put_ue(1);
    w.put_bit(true);
    w.put_bit(true);
    w.put_bit(false);
    w.put_bit(false);
    w.put_trailing_bits();
    Sps::parse(&w.into_bytes()).unwrap()
}

fn input(idr: bool, is_ref: bool, frame_num: u32, poc_lsb: u32) -> PocInput {
    PocInput {
        idr,
        is_ref,
        frame_num,
        poc_lsb,
        delta_bottom: 0,
        delta: [0, 0],
    }
}

fn poc(state: &mut PocState, sps: &Sps, i: &PocInput) -> (i32, i32) {
    let p = state.compute(sps, i);
    state.commit(i, &p, None);
    (p.top, p.bottom)
}

#[test]
fn poc_type_0_counts_lsb_and_wraps_the_msb() {
    let sps = sps(0);
    let mut st = PocState::default();
    assert_eq!(poc(&mut st, &sps, &input(true, true, 0, 0)), (0, 0));
    assert_eq!(poc(&mut st, &sps, &input(false, true, 1, 8)), (8, 8));
    assert_eq!(poc(&mut st, &sps, &input(false, true, 2, 14)), (14, 14));
    // lsb wraps from 14 to 2: the msb grows by 16.
    assert_eq!(poc(&mut st, &sps, &input(false, true, 3, 2)), (18, 18));
    // A non-reference picture does not move the previous msb/lsb.
    assert_eq!(poc(&mut st, &sps, &input(false, false, 4, 6)), (22, 22));
    assert_eq!(poc(&mut st, &sps, &input(false, true, 4, 4)), (20, 20));
    // Going backwards across the wrap: a B picture just before the reference.
    assert_eq!(poc(&mut st, &sps, &input(false, false, 5, 15)), (15, 15));
}

#[test]
fn poc_type_0_bottom_follows_the_delta() {
    let sps = sps(0);
    let mut st = PocState::default();
    let mut i = input(true, true, 0, 6);
    i.delta_bottom = 1;
    assert_eq!(poc(&mut st, &sps, &i), (6, 7));
}

#[test]
fn poc_type_2_follows_decode_order() {
    let sps = sps(2);
    let mut st = PocState::default();
    assert_eq!(poc(&mut st, &sps, &input(true, true, 0, 0)), (0, 0));
    assert_eq!(poc(&mut st, &sps, &input(false, true, 1, 0)), (2, 2));
    // A non-reference picture is one before the next reference picture.
    assert_eq!(poc(&mut st, &sps, &input(false, false, 2, 0)), (3, 3));
    assert_eq!(poc(&mut st, &sps, &input(false, true, 2, 0)), (4, 4));
    // frame_num wraps (16 values): the offset grows by 16.
    for n in 3..16 {
        poc(&mut st, &sps, &input(false, true, n, 0));
    }
    assert_eq!(poc(&mut st, &sps, &input(false, true, 0, 0)), (32, 32));
}

#[test]
fn poc_type_1_walks_the_expected_cycle() {
    let sps = sps(1);
    let mut st = PocState::default();
    assert_eq!(poc(&mut st, &sps, &input(true, true, 0, 0)), (0, 0));
    // abs 1: cycle 0 index 0 -> 4; abs 2: index 1 -> 4 + 6; abs 3: next cycle (10) + 4.
    assert_eq!(poc(&mut st, &sps, &input(false, true, 1, 0)), (4, 4));
    assert_eq!(poc(&mut st, &sps, &input(false, true, 2, 0)), (10, 10));
    assert_eq!(poc(&mut st, &sps, &input(false, true, 3, 0)), (14, 14));
    // A non-reference picture: abs - 1, plus offset_for_non_ref_pic (-1).
    assert_eq!(poc(&mut st, &sps, &input(false, false, 4, 0)), (13, 13));
    // The delta_pic_order_cnt[0] of the slice adds on top.
    let mut i = input(false, true, 4, 0);
    i.delta = [2, 0];
    assert_eq!(poc(&mut st, &sps, &i), (22, 22));
}

#[test]
fn mmco5_restarts_the_counts() {
    let sps = sps(0);
    let mut st = PocState::default();
    poc(&mut st, &sps, &input(true, true, 0, 0));
    let i = input(false, true, 1, 6);
    let p = st.compute(&sps, &i);
    assert_eq!(p.top, 6);
    // After mmco5 the picture's own POC is 0 and the next picture counts from there.
    st.commit(&i, &p, Some(0));
    assert_eq!(poc(&mut st, &sps, &input(false, true, 1, 4)), (4, 4));
}

// ---- reference lists and marking ---------------------------------------------------------

const MAX_FN: u32 = 16;

fn params(refs: u32, size: usize, reorder: usize) -> DpbParams {
    DpbParams {
        max_frame_num: MAX_FN,
        max_num_ref_frames: refs,
        size,
        num_reorder: reorder,
    }
}

fn cur(surface: u32, frame_num: u32, poc: i32) -> CurrentPic {
    CurrentPic {
        surface,
        frame_num,
        top: poc,
        bottom: poc,
    }
}

fn marking_ref() -> Marking<'static> {
    Marking {
        idr: false,
        is_ref: true,
        long_term_reference: false,
        mmco: None,
    }
}

fn marking_idr() -> Marking<'static> {
    Marking {
        idr: true,
        ..marking_ref()
    }
}

fn marking_non_ref() -> Marking<'static> {
    Marking {
        is_ref: false,
        ..marking_ref()
    }
}

/// Surfaces (ids) of a list, `None` for an empty slot.
fn ids(list: &[Option<RefPic>]) -> Vec<Option<u32>> {
    list.iter().map(|e| e.map(|r| r.surface)).collect()
}

fn lists(
    d: &Dpb,
    kind: SliceKind,
    frame_num: u32,
    poc: i32,
    active: [u32; 2],
    mods: [&[RefMod]; 2],
) -> [Vec<Option<RefPic>>; 2] {
    d.build_lists(kind, frame_num, poc, active, mods).unwrap()
}

/// A DPB after an IDR (surface 1, frame 0) and reference pictures with the given frame_nums.
fn dpb_with(refs: &[(u32, u32, i32)], max_refs: u32) -> Dpb {
    let mut d = Dpb::new(params(max_refs, 16, 0));
    let mut first = true;
    for &(surface, frame_num, poc) in refs {
        let m = if first { marking_idr() } else { marking_ref() };
        first = false;
        d.store(cur(surface, frame_num, poc), &m).unwrap();
    }
    d
}

#[test]
fn p_list_is_by_descending_frame_num_wrap() {
    // Frame numbers 14, 15, 0, 1 are in decode order; the current picture is 2.
    let d = dpb_with(&[(1, 14, 0), (2, 15, 2), (3, 0, 4), (4, 1, 6)], 4);
    let l = lists(&d, SliceKind::P, 2, 8, [4, 0], [&[], &[]]);
    assert_eq!(ids(&l[0]), [Some(4), Some(3), Some(2), Some(1)]);
    // Fewer active entries than references: truncated.
    let l = lists(&d, SliceKind::P, 2, 8, [2, 0], [&[], &[]]);
    assert_eq!(ids(&l[0]), [Some(4), Some(3)]);
    // More active entries than references: the rest is empty.
    let l = lists(&d, SliceKind::P, 2, 8, [6, 0], [&[], &[]]);
    assert_eq!(ids(&l[0]), [Some(4), Some(3), Some(2), Some(1), None, None]);
}

#[test]
fn modification_moves_pictures_to_the_front() {
    let d = dpb_with(&[(1, 0, 0), (2, 1, 2), (3, 2, 4)], 3);
    // Current frame_num 3: initial list is 3 (fn 2), 2 (fn 1), 1 (fn 0).
    // Subtract(1) from pred 3: picNum 3 - 2 = 1 -> surface 2 first.
    let l = lists(
        &d,
        SliceKind::P,
        3,
        6,
        [3, 0],
        [&[RefMod::Subtract(1)], &[]],
    );
    assert_eq!(ids(&l[0]), [Some(2), Some(3), Some(1)]);
    // Subtract(2): picNum 0 -> surface 1; Add(0): 1 -> surface 2; Add(0): 2 -> surface 3.
    let mods = [RefMod::Subtract(2), RefMod::Add(0), RefMod::Add(0)];
    let l = lists(&d, SliceKind::P, 3, 6, [3, 0], [&mods, &[]]);
    assert_eq!(ids(&l[0]), [Some(1), Some(2), Some(3)]);
}

#[test]
fn modification_wraps_around_max_pic_num() {
    // Current frame_num 1, references with frame_num 15 and 0: picNums -1 and 0.
    let d = dpb_with(&[(1, 15, 0), (2, 0, 2)], 2);
    // pred = 1; Subtract(2) -> 1 - 3 = -2 -> +16 = 14 -> not > CurrPicNum so picNum 14... which
    // is FrameNumWrap -2? No: 15 is -1. Subtract(1): 1 - 2 = -1 -> 15 > 1 -> 15 - 16 = -1.
    let l = lists(
        &d,
        SliceKind::P,
        1,
        4,
        [2, 0],
        [&[RefMod::Subtract(1)], &[]],
    );
    assert_eq!(ids(&l[0]), [Some(1), Some(2)]);
}

#[test]
fn long_term_pictures_follow_the_short_term_ones() {
    let mut d2 = Dpb::new(params(4, 16, 0));
    d2.store(cur(1, 0, 0), &marking_idr()).unwrap();
    d2.store(cur(2, 1, 2), &marking_ref()).unwrap();
    d2.store(cur(3, 2, 4), &marking_ref()).unwrap();
    // The next picture (fn 3) turns fn 2 (picNum 2 = 3 - 1) into long-term 0; MaxLongTermFrameIdx
    // must allow it first.
    let ops = [
        Mmco::MaxLongTermIdx { plus1: 1 },
        Mmco::ShortToLong {
            diff_minus1: 0,
            idx: 0,
        },
    ];
    let mut m = marking_ref();
    m.mmco = Some(&ops);
    d2.store(cur(4, 3, 6), &m).unwrap();
    let l = lists(&d2, SliceKind::P, 4, 8, [4, 0], [&[], &[]]);
    // Short-term by descending picNum: surface 4 (fn 3), 2 (fn 1), 1 (fn 0); then long-term 3.
    assert_eq!(ids(&l[0]), [Some(4), Some(2), Some(1), Some(3)]);
    assert!(l[0][3].unwrap().long_term);
    assert_eq!(l[0][3].unwrap().frame_idx, 0);
    // LongTerm(0) modification puts it first.
    let l = lists(
        &d2,
        SliceKind::P,
        4,
        8,
        [4, 0],
        [&[RefMod::LongTerm(0)], &[]],
    );
    assert_eq!(ids(&l[0]), [Some(3), Some(4), Some(2), Some(1)]);
}

#[test]
fn b_lists_are_ordered_by_poc_around_the_current_picture() {
    // POCs 0, 8 (past and future of the B at 4), 12, and -4? Store in decode order.
    let d = dpb_with(&[(1, 0, 0), (2, 1, 8), (3, 2, 16), (4, 3, -4)], 4);
    let l = lists(&d, SliceKind::B, 4, 10, [4, 4], [&[], &[]]);
    // List 0: POC below 10 descending (8, 0, -4), then above ascending (16).
    assert_eq!(ids(&l[0]), [Some(2), Some(1), Some(4), Some(3)]);
    // List 1: above ascending (16), then below descending (8, 0, -4).
    assert_eq!(ids(&l[1]), [Some(3), Some(2), Some(1), Some(4)]);
}

#[test]
fn b_list_1_swaps_its_first_two_entries_when_it_equals_list_0() {
    // Only past pictures: both lists start identical, so list 1 swaps.
    let d = dpb_with(&[(1, 0, 0), (2, 1, 4)], 2);
    let l = lists(&d, SliceKind::B, 2, 8, [2, 2], [&[], &[]]);
    assert_eq!(ids(&l[0]), [Some(2), Some(1)]);
    assert_eq!(ids(&l[1]), [Some(1), Some(2)]);
    // One reference: no swap.
    let d = dpb_with(&[(1, 0, 0)], 1);
    let l = lists(&d, SliceKind::B, 1, 8, [1, 1], [&[], &[]]);
    assert_eq!(ids(&l[0]), ids(&l[1]));
}

#[test]
fn sliding_window_drops_the_oldest_short_term_picture() {
    let mut d = Dpb::new(params(2, 16, 0));
    d.store(cur(1, 0, 0), &marking_idr()).unwrap();
    d.store(cur(2, 1, 2), &marking_ref()).unwrap();
    assert_eq!(d.refs().len(), 2);
    let out = d.store(cur(3, 2, 4), &marking_ref()).unwrap();
    let mut refs: Vec<u32> = d.refs().iter().map(|r| r.surface).collect();
    refs.sort_unstable();
    assert_eq!(refs, [2, 3]);
    // Surface 1 was already output (no reordering) and is now free.
    assert_eq!(out.freed, [1]);
    assert_eq!(out.output, [3]);
}

#[test]
fn sliding_window_wraps_frame_num() {
    let mut d = Dpb::new(params(2, 16, 0));
    d.store(cur(1, 14, 0), &marking_idr()).unwrap();
    d.store(cur(2, 15, 2), &marking_ref()).unwrap();
    // fn 0 follows 15: FrameNumWrap of 14 is -2, the smallest, so it goes.
    d.store(cur(3, 0, 4), &marking_ref()).unwrap();
    let mut refs: Vec<u32> = d.refs().iter().map(|r| r.surface).collect();
    refs.sort_unstable();
    assert_eq!(refs, [2, 3]);
}

#[test]
fn non_reference_pictures_are_never_references() {
    let mut d = Dpb::new(params(2, 16, 0));
    d.store(cur(1, 0, 0), &marking_idr()).unwrap();
    let out = d.store(cur(2, 1, 2), &marking_non_ref()).unwrap();
    assert_eq!(d.refs().len(), 1);
    assert_eq!(out.output, [2]);
    assert_eq!(out.freed, [2]);
}

#[test]
fn idr_with_long_term_reference_flag() {
    let mut d = Dpb::new(params(2, 16, 0));
    let mut m = marking_idr();
    m.long_term_reference = true;
    d.store(cur(1, 0, 0), &m).unwrap();
    let r = d.refs();
    assert_eq!(r.len(), 1);
    assert!(r[0].long_term);
    assert_eq!(r[0].frame_idx, 0);
}

fn adaptive(d: &mut Dpb, c: CurrentPic, ops: &[Mmco]) -> Result<vaapi::dpb::Outcome, vaapi::Error> {
    let mut m = marking_ref();
    m.mmco = Some(ops);
    d.store(c, &m)
}

fn surfaces(d: &Dpb) -> Vec<(u32, bool)> {
    let mut v: Vec<_> = d.refs().iter().map(|r| (r.surface, r.long_term)).collect();
    v.sort_unstable();
    v
}

#[test]
fn mmco_1_unmarks_a_short_term_picture() {
    let mut d = Dpb::new(params(4, 16, 0));
    d.store(cur(1, 0, 0), &marking_idr()).unwrap();
    d.store(cur(2, 1, 2), &marking_ref()).unwrap();
    d.store(cur(3, 2, 4), &marking_ref()).unwrap();
    // Current fn 3: picNumX = 3 - (1 + 1) = 1 -> surface 2.
    let out = adaptive(
        &mut d,
        cur(4, 3, 6),
        &[Mmco::UnmarkShort { diff_minus1: 1 }],
    )
    .unwrap();
    assert_eq!(surfaces(&d), [(1, false), (3, false), (4, false)]);
    assert!(out.freed.contains(&2));
}

#[test]
fn mmco_2_3_4_6_manage_long_term_pictures() {
    let mut d = Dpb::new(params(4, 16, 0));
    d.store(cur(1, 0, 0), &marking_idr()).unwrap();
    d.store(cur(2, 1, 2), &marking_ref()).unwrap();
    // fn 2: allow idx 0..1, turn fn 1 (picNum 2 - 1) into long idx 1.
    adaptive(
        &mut d,
        cur(3, 2, 4),
        &[
            Mmco::MaxLongTermIdx { plus1: 2 },
            Mmco::ShortToLong {
                diff_minus1: 0,
                idx: 1,
            },
        ],
    )
    .unwrap();
    assert_eq!(surfaces(&d), [(1, false), (2, true), (3, false)]);
    // Current becomes long idx 0 (mmco 6); the short-term 1 stays.
    adaptive(&mut d, cur(4, 3, 6), &[Mmco::CurrentToLong { idx: 0 }]).unwrap();
    assert_eq!(surfaces(&d), [(1, false), (2, true), (3, false), (4, true)]);
    // Unmark long-term picNum 1 (surface 2).
    adaptive(
        &mut d,
        cur(5, 4, 8),
        &[Mmco::UnmarkLong {
            long_term_pic_num: 1,
        }],
    )
    .unwrap();
    assert_eq!(
        surfaces(&d),
        [(1, false), (3, false), (4, true), (5, false)]
    );
    let mut d = Dpb::new(params(4, 16, 0));
    d.store(cur(1, 0, 0), &marking_idr()).unwrap();
    adaptive(
        &mut d,
        cur(2, 1, 2),
        &[
            Mmco::MaxLongTermIdx { plus1: 2 },
            Mmco::CurrentToLong { idx: 1 },
        ],
    )
    .unwrap();
    adaptive(
        &mut d,
        cur(3, 2, 4),
        &[Mmco::UnmarkLong {
            long_term_pic_num: 1,
        }],
    )
    .unwrap();
    assert_eq!(surfaces(&d), [(1, false), (3, false)]);
    // Lowering the maximum index drops long-term pictures above it.
    adaptive(
        &mut d,
        cur(4, 3, 6),
        &[
            Mmco::MaxLongTermIdx { plus1: 3 },
            Mmco::CurrentToLong { idx: 2 },
        ],
    )
    .unwrap();
    adaptive(&mut d, cur(5, 4, 8), &[Mmco::MaxLongTermIdx { plus1: 1 }]).unwrap();
    assert_eq!(surfaces(&d), [(1, false), (3, false), (5, false)]);
}

#[test]
fn mmco_3_replaces_a_long_term_picture_with_the_same_index() {
    let mut d = Dpb::new(params(4, 16, 0));
    d.store(cur(1, 0, 0), &marking_idr()).unwrap();
    adaptive(
        &mut d,
        cur(2, 1, 2),
        &[
            Mmco::MaxLongTermIdx { plus1: 1 },
            Mmco::CurrentToLong { idx: 0 },
        ],
    )
    .unwrap();
    // fn 2 turns the short-term fn 0 into long-term idx 0: the old holder (surface 2) goes.
    adaptive(
        &mut d,
        cur(3, 2, 4),
        &[Mmco::ShortToLong {
            diff_minus1: 1,
            idx: 0,
        }],
    )
    .unwrap();
    assert_eq!(surfaces(&d), [(1, true), (3, false)]);
}

#[test]
fn mmco_5_clears_everything_and_restarts_the_order() {
    let mut d = Dpb::new(params(4, 16, 4));
    d.store(cur(1, 0, 20), &marking_idr()).unwrap();
    d.store(cur(2, 1, 24), &marking_ref()).unwrap();
    let out = adaptive(&mut d, cur(3, 2, 28), &[Mmco::ClearAll]).unwrap();
    // Everything before the picture is output, in POC order.
    assert_eq!(out.output, [1, 2]);
    assert_eq!(surfaces(&d), [(3, false)]);
    // The picture's own POC restarts at 0.
    assert_eq!(out.current_poc, (0, 0));
    // Its frame_num counts as 0 from here on: the next P list uses FrameNumWrap 0.
    let l = lists(&d, SliceKind::P, 1, 4, [1, 0], [&[], &[]]);
    assert_eq!(l[0][0].unwrap().frame_idx, 0);
}

#[test]
fn too_many_references_is_a_stream_error() {
    let mut d = Dpb::new(params(1, 16, 0));
    d.store(cur(1, 0, 0), &marking_idr()).unwrap();
    // Adaptive marking that unmarks nothing with one slot used.
    assert!(adaptive(&mut d, cur(2, 1, 2), &[Mmco::MaxLongTermIdx { plus1: 0 }]).is_err());
}

#[test]
fn unknown_pictures_in_marking_are_errors() {
    let mut d = Dpb::new(params(2, 16, 0));
    d.store(cur(1, 0, 0), &marking_idr()).unwrap();
    assert!(
        adaptive(
            &mut d,
            cur(2, 1, 2),
            &[Mmco::UnmarkShort { diff_minus1: 7 }]
        )
        .is_err()
    );
}

// ---- output order -----------------------------------------------------------------------

#[test]
fn without_reordering_every_picture_is_output_at_once() {
    let mut d = Dpb::new(params(1, 4, 0));
    for n in 0..6u32 {
        let m = if n == 0 { marking_idr() } else { marking_ref() };
        let out = d.store(cur(n + 1, n % MAX_FN, n as i32 * 2), &m).unwrap();
        assert_eq!(out.output, [n + 1]);
    }
}

#[test]
fn b_pictures_are_output_in_poc_order() {
    // Decode order I0 P8 B4 (reference) b2 b6, reordering 2.
    let mut d = Dpb::new(params(3, 4, 2));
    let mut order = Vec::new();
    let steps: [(u32, u32, i32, bool); 5] = [
        (1, 0, 0, true),
        (2, 1, 8, true),
        (3, 2, 4, true),
        (4, 3, 2, false),
        (5, 3, 6, false),
    ];
    for (i, &(s, fnum, poc, is_ref)) in steps.iter().enumerate() {
        let m = if i == 0 {
            marking_idr()
        } else if is_ref {
            marking_ref()
        } else {
            marking_non_ref()
        };
        order.extend(d.store(cur(s, fnum, poc), &m).unwrap().output);
    }
    order.extend(d.flush_all().output);
    // POC order: I0 (1), b2 (4), B4 (3), b6 (5), P8 (2).
    assert_eq!(order, [1, 4, 3, 5, 2]);
}

#[test]
fn a_full_dpb_outputs_the_smallest_poc() {
    // DPB of 2 frames, reordering allowed up to the DPB size: the third picture forces output.
    let mut d = Dpb::new(params(2, 2, 2));
    assert!(
        d.store(cur(1, 0, 0), &marking_idr())
            .unwrap()
            .output
            .is_empty()
    );
    assert!(
        d.store(cur(2, 1, 8), &marking_ref())
            .unwrap()
            .output
            .is_empty()
    );
    let out = d.store(cur(3, 2, 4), &marking_ref()).unwrap();
    assert_eq!(out.output, [1]);
}

#[test]
fn the_dpb_never_holds_more_than_its_size_plus_the_current_picture() {
    let mut d = Dpb::new(params(3, 3, 3));
    let mut worst = 0;
    for n in 0..40u32 {
        let m = if n == 0 { marking_idr() } else { marking_ref() };
        let out = d
            .store(cur(100 + n, n % MAX_FN, (n as i32) * 2), &m)
            .unwrap();
        worst = worst.max(d.len());
        assert!(out.output.len() <= 1);
    }
    assert!(worst <= 3, "{worst}");
}

#[test]
fn flush_all_outputs_in_poc_order_and_frees_everything() {
    let mut d = Dpb::new(params(3, 4, 3));
    d.store(cur(1, 0, 0), &marking_idr()).unwrap();
    d.store(cur(2, 1, 12), &marking_ref()).unwrap();
    d.store(cur(3, 2, 6), &marking_ref()).unwrap();
    let out = d.flush_all();
    assert_eq!(out.output, [1, 3, 2]);
    let mut freed = out.freed.clone();
    freed.sort_unstable();
    assert_eq!(freed, [1, 2, 3]);
    assert!(d.refs().is_empty());
    assert_eq!(d.len(), 0);
}
