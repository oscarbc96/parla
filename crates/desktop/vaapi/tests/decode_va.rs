//! The decoder's sequencing against a fake libva that records every call: VA buffers, profile
//! choice, surface pool, error recovery and the NV12 to I420 conversion.
#![allow(non_snake_case)]

use std::collections::HashMap;

use vaapi::bits::{BitWriter, annexb_nal};
use vaapi::decode::{
    DecVa, DecodedI420, DecoderCore, MAX_QUEUED_FRAMES, Nv12Planes, OutputQueue, choose_profile,
    fields, nv12_to_i420,
};
use vaapi::engine::read_pod;
use vaapi::error::Error;
use vaapi::ffi::*;
use vaapi::headers::{self, Geometry, SliceHeader as EncSlice};
use vaapi::parse::sps::Sps;

// ---- the fake --------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Call {
    Supports(VAProfile),
    Configure(VAProfile, u32, u32, usize),
    Create(VABufferType, VABufferID),
    Destroy(VABufferID),
    Begin(VASurfaceID),
    Render(Vec<VABufferID>),
    End,
    Sync(VASurfaceID),
    Read(VASurfaceID, u32, u32),
}

#[derive(Clone, Default)]
struct Picture {
    surface: VASurfaceID,
    buffers: Vec<(VABufferType, Vec<u8>)>,
}

impl Picture {
    fn find(&self, ty: VABufferType) -> Vec<&Vec<u8>> {
        self.buffers
            .iter()
            .filter(|b| b.0 == ty)
            .map(|b| &b.1)
            .collect()
    }
    fn pic(&self) -> VAPictureParameterBufferH264 {
        read_pod(self.find(VAPictureParameterBufferType)[0])
    }
    fn iq(&self) -> VAIQMatrixBufferH264 {
        read_pod(self.find(VAIQMatrixBufferType)[0])
    }
    fn slices(&self) -> Vec<VASliceParameterBufferH264> {
        self.find(VASliceParameterBufferType)
            .into_iter()
            .map(|b| read_pod(b))
            .collect()
    }
}

struct Fake {
    calls: Vec<Call>,
    supported: Vec<VAProfile>,
    buffers: HashMap<VABufferID, (VABufferType, Vec<u8>)>,
    next_id: VABufferID,
    pictures: Vec<Picture>,
    fail: Option<&'static str>,
    generation: u32,
}

impl Fake {
    fn new() -> Self {
        Self::with_profiles(&[
            VAProfileH264ConstrainedBaseline,
            VAProfileH264Main,
            VAProfileH264High,
        ])
    }
    fn with_profiles(p: &[VAProfile]) -> Self {
        Self {
            calls: Vec::new(),
            supported: p.to_vec(),
            buffers: HashMap::new(),
            next_id: 500,
            pictures: Vec::new(),
            fail: None,
            generation: 0,
        }
    }
    fn err(call: &'static str) -> Error {
        Error::Va {
            call,
            status: -1,
            message: "injected".into(),
        }
    }
    fn check(&self, call: &'static str) -> Result<(), Error> {
        if self.fail == Some(call) {
            Err(Self::err(call))
        } else {
            Ok(())
        }
    }
    fn take_calls(&mut self) -> Vec<Call> {
        std::mem::take(&mut self.calls)
    }
}

impl DecVa for Fake {
    fn supports(&mut self, profile: VAProfile) -> bool {
        self.calls.push(Call::Supports(profile));
        self.supported.contains(&profile)
    }
    fn configure(
        &mut self,
        profile: VAProfile,
        width: u32,
        height: u32,
        n_surfaces: usize,
    ) -> Result<Vec<VASurfaceID>, Error> {
        self.check("configure")?;
        self.calls
            .push(Call::Configure(profile, width, height, n_surfaces));
        self.generation += 1;
        Ok((0..n_surfaces as u32)
            .map(|i| self.generation * 100 + i)
            .collect())
    }
    fn create_buffer(&mut self, ty: VABufferType, data: &[u8]) -> Result<VABufferID, Error> {
        self.check("vaCreateBuffer")?;
        let id = self.next_id;
        self.next_id += 1;
        self.buffers.insert(id, (ty, data.to_vec()));
        self.calls.push(Call::Create(ty, id));
        Ok(id)
    }
    fn destroy_buffer(&mut self, id: VABufferID) {
        self.calls.push(Call::Destroy(id));
    }
    fn begin_picture(&mut self, surface: VASurfaceID) -> Result<(), Error> {
        self.check("vaBeginPicture")?;
        self.calls.push(Call::Begin(surface));
        self.pictures.push(Picture {
            surface,
            buffers: Vec::new(),
        });
        Ok(())
    }
    fn render_picture(&mut self, ids: &[VABufferID]) -> Result<(), Error> {
        self.check("vaRenderPicture")?;
        self.calls.push(Call::Render(ids.to_vec()));
        let bufs: Vec<_> = ids.iter().map(|id| self.buffers[id].clone()).collect();
        self.pictures.last_mut().unwrap().buffers.extend(bufs);
        Ok(())
    }
    fn end_picture(&mut self) -> Result<(), Error> {
        self.check("vaEndPicture")?;
        self.calls.push(Call::End);
        Ok(())
    }
    fn sync_surface(&mut self, surface: VASurfaceID) -> Result<(), Error> {
        self.check("vaSyncSurface")?;
        self.calls.push(Call::Sync(surface));
        Ok(())
    }
    fn read_surface(
        &mut self,
        surface: VASurfaceID,
        w: u32,
        h: u32,
        f: &mut dyn FnMut(Nv12Planes<'_>),
    ) -> Result<(), Error> {
        self.check("read")?;
        self.calls.push(Call::Read(surface, w, h));
        let pitch = w as usize + 16; // a padded pitch, like drivers have
        let y = pattern_y(surface, w as usize, h as usize, pitch);
        let uv = pattern_uv(surface, w as usize, h as usize / 2, pitch);
        f(Nv12Planes {
            y: &y,
            uv: &uv,
            pitch_y: pitch,
            pitch_uv: pitch,
        });
        Ok(())
    }
}

fn pattern_y(surface: u32, w: usize, h: usize, pitch: usize) -> Vec<u8> {
    let mut v = vec![0xEE; pitch * h];
    for r in 0..h {
        for c in 0..w {
            v[r * pitch + c] = (surface as usize + c + r * 3) as u8;
        }
    }
    v
}

/// Interleaved U (even bytes) and V (odd bytes).
fn pattern_uv(surface: u32, w: usize, rows: usize, pitch: usize) -> Vec<u8> {
    let mut v = vec![0xEE; pitch * rows];
    for r in 0..rows {
        for c in 0..w / 2 {
            v[r * pitch + 2 * c] = (surface as usize + c + 100 + r) as u8;
            v[r * pitch + 2 * c + 1] = (surface as usize + c + 200 + r) as u8;
        }
    }
    v
}

// ---- stream builders ---------------------------------------------------------------------

#[derive(Clone)]
struct SpsOpts {
    profile: u8,
    constraint: u8,
    level: u8,
    chroma: u32,
    bit_depth: u32,
    poc_type: u32,
    log2_fn_minus4: u32,
    log2_lsb_minus4: u32,
    delta_zero: bool,
    max_ref: u32,
    gaps: bool,
    mbw: u32,
    mbh: u32,
    frame_mbs_only: bool,
    direct8x8: bool,
    crop: [u32; 4],
    vui: Option<(u32, u32)>,
}

impl SpsOpts {
    /// Main profile, 64x48, POC type 0, two reference frames, a VUI with no reordering and room
    /// for four frames.
    fn main() -> Self {
        Self {
            profile: 77,
            constraint: 0,
            level: 30,
            chroma: 1,
            bit_depth: 8,
            poc_type: 0,
            log2_fn_minus4: 0,
            log2_lsb_minus4: 2,
            delta_zero: false,
            max_ref: 2,
            gaps: false,
            mbw: 4,
            mbh: 3,
            frame_mbs_only: true,
            direct8x8: true,
            crop: [0; 4],
            vui: Some((0, 4)),
        }
    }
    fn nal(&self) -> Vec<u8> {
        let mut w = BitWriter::new();
        w.put_bits(u32::from(self.profile), 8);
        w.put_bits(u32::from(self.constraint), 8);
        w.put_bits(u32::from(self.level), 8);
        w.put_ue(0);
        if matches!(self.profile, 100 | 110 | 122 | 244) {
            w.put_ue(self.chroma);
            if self.chroma == 3 {
                w.put_bit(false);
            }
            w.put_ue(self.bit_depth - 8);
            w.put_ue(self.bit_depth - 8);
            w.put_bit(false); // qpprime_y_zero_transform_bypass
            w.put_bit(false); // seq_scaling_matrix_present_flag
        }
        w.put_ue(self.log2_fn_minus4);
        w.put_ue(self.poc_type);
        match self.poc_type {
            0 => w.put_ue(self.log2_lsb_minus4),
            1 => {
                w.put_bit(self.delta_zero);
                w.put_se(0);
                w.put_se(0);
                w.put_ue(1);
                w.put_se(2);
            }
            _ => {}
        }
        w.put_ue(self.max_ref);
        w.put_bit(self.gaps);
        w.put_ue(self.mbw - 1);
        w.put_ue(self.mbh - 1);
        w.put_bit(self.frame_mbs_only);
        if !self.frame_mbs_only {
            w.put_bit(false);
        }
        w.put_bit(self.direct8x8);
        if self.crop == [0; 4] {
            w.put_bit(false);
        } else {
            w.put_bit(true);
            for c in self.crop {
                w.put_ue(c);
            }
        }
        match self.vui {
            None => w.put_bit(false),
            Some((reorder, max_dec)) => {
                w.put_bit(true);
                for _ in 0..7 {
                    w.put_bit(false); // aspect, overscan, video signal, chroma loc, timing, 2 hrd
                }
                w.put_bit(false); // pic_struct_present
                w.put_bit(true); // bitstream_restriction_flag
                w.put_bit(true); // motion_vectors_over_pic_boundaries
                for _ in 0..4 {
                    w.put_ue(0);
                }
                w.put_ue(reorder);
                w.put_ue(max_dec);
            }
        }
        w.put_trailing_bits();
        annexb_nal(3, 7, &w.into_bytes())
    }
}

#[derive(Clone, Default)]
struct PpsOpts {
    cabac: bool,
    pic_order_present: bool,
    weighted_pred: bool,
    weighted_bipred_idc: u32,
    constrained_intra: bool,
    redundant: bool,
    /// Some(transform_8x8): the High profile tail.
    high: Option<bool>,
    qp: i32,
    chroma_qp: i32,
    second_chroma_qp: i32,
    slice_groups: u32,
}

impl PpsOpts {
    fn nal(&self) -> Vec<u8> {
        let mut w = BitWriter::new();
        w.put_ue(0);
        w.put_ue(0);
        w.put_bit(self.cabac);
        w.put_bit(self.pic_order_present);
        w.put_ue(self.slice_groups);
        w.put_ue(0);
        w.put_ue(0);
        w.put_bit(self.weighted_pred);
        w.put_bits(self.weighted_bipred_idc, 2);
        w.put_se(self.qp);
        w.put_se(0);
        w.put_se(self.chroma_qp);
        w.put_bit(true); // deblocking_filter_control_present_flag
        w.put_bit(self.constrained_intra);
        w.put_bit(self.redundant);
        if let Some(t8) = self.high {
            w.put_bit(t8);
            w.put_bit(false);
            w.put_se(self.second_chroma_qp);
        }
        w.put_trailing_bits();
        annexb_nal(3, 8, &w.into_bytes())
    }
}

#[derive(Clone)]
struct Slice {
    kind: u32, // 0 P, 1 B, 2 I
    idr: bool,
    ref_idc: u8,
    first_mb: u32,
    frame_num: u32,
    log2_fn: u32,
    poc_lsb: Option<(u32, u32)>, // (value, bits) for POC type 0
    long_term_ref: bool,
    mmco: Option<Vec<(u32, u32, u32)>>, // (op, a, b)
    qp_delta: i32,
    data: Vec<u8>,
}

impl Slice {
    fn idr() -> Self {
        Self {
            kind: 2,
            idr: true,
            ref_idc: 3,
            first_mb: 0,
            frame_num: 0,
            log2_fn: 4,
            poc_lsb: Some((0, 6)),
            long_term_ref: false,
            mmco: None,
            qp_delta: 0,
            data: vec![0xA5, 0x5A, 0xC3],
        }
    }
    fn p(frame_num: u32, poc_lsb: u32) -> Self {
        Self {
            kind: 0,
            idr: false,
            frame_num,
            poc_lsb: Some((poc_lsb, 6)),
            ..Self::idr()
        }
    }
    fn b(frame_num: u32, poc_lsb: u32, ref_idc: u8) -> Self {
        Self {
            kind: 1,
            ref_idc,
            ..Self::p(frame_num, poc_lsb)
        }
    }
    /// The NAL unit (Annex B) and the number of header bits (after the NAL header byte).
    fn nal(&self) -> (Vec<u8>, usize) {
        let mut w = BitWriter::new();
        w.put_ue(self.first_mb);
        w.put_ue(self.kind);
        w.put_ue(0);
        w.put_bits(self.frame_num, self.log2_fn);
        if self.idr {
            w.put_ue(0);
        }
        if let Some((v, bits)) = self.poc_lsb {
            w.put_bits(v, bits);
        }
        if self.kind == 1 {
            w.put_bit(true); // direct_spatial_mv_pred_flag
        }
        if self.kind != 2 {
            w.put_bit(false); // num_ref_idx_active_override_flag
            w.put_bit(false); // ref_pic_list_modification_flag_l0
            if self.kind == 1 {
                w.put_bit(false);
            }
        }
        if self.ref_idc != 0 {
            if self.idr {
                w.put_bit(false);
                w.put_bit(self.long_term_ref);
            } else if let Some(ops) = &self.mmco {
                w.put_bit(true);
                for &(op, a, b) in ops {
                    w.put_ue(op);
                    match op {
                        1 | 2 | 6 | 4 => w.put_ue(a),
                        3 => {
                            w.put_ue(a);
                            w.put_ue(b);
                        }
                        _ => {}
                    }
                }
                w.put_ue(0);
            } else {
                w.put_bit(false);
            }
        }
        w.put_se(self.qp_delta);
        w.put_ue(0);
        w.put_se(0);
        w.put_se(0);
        let bits = w.bit_len();
        for b in &self.data {
            w.put_bits(u32::from(*b), 8);
        }
        w.put_trailing_bits();
        let nal_type = if self.idr { 5 } else { 1 };
        (annexb_nal(self.ref_idc, nal_type, &w.into_bytes()), bits)
    }
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.iter().flat_map(|p| p.iter().copied()).collect()
}

fn nal_bytes(annexb: &[u8]) -> Vec<u8> {
    vaapi::parse::nal::split_annexb(annexb)[0].to_vec()
}

/// Decode one access unit; the frame is the one returned.
fn dec(core: &mut DecoderCore<Fake>, s: &[u8]) -> Result<Option<DecodedI420>, Error> {
    core.decode(s)
}

fn stream_main_idr() -> (Vec<u8>, usize) {
    let (slice, bits) = Slice::idr().nal();
    (
        cat(&[&SpsOpts::main().nal(), &PpsOpts::default().nal(), &slice]),
        bits,
    )
}

// ---- tests -----------------------------------------------------------------------------------

/// The numbers come from `tests/layout/bitfields.c` compiled against libva 2.22: each is the
/// union value with every bit of the named field set.
#[test]
fn bitfield_positions_match_the_va_header() {
    let seq = [
        (fields::SEQ_CHROMA_FORMAT_IDC, 3, 3),
        (fields::SEQ_GAPS_IN_FRAME_NUM, 1, 8),
        (fields::SEQ_FRAME_MBS_ONLY, 1, 16),
        (fields::SEQ_MB_ADAPTIVE_FRAME_FIELD, 1, 32),
        (fields::SEQ_DIRECT_8X8_INFERENCE, 1, 64),
        (fields::SEQ_MIN_LUMA_BI_PRED_SIZE_8X8, 1, 128),
        (fields::SEQ_LOG2_MAX_FRAME_NUM_MINUS4, 15, 3840),
        (fields::SEQ_PIC_ORDER_CNT_TYPE, 3, 12288),
        (fields::SEQ_LOG2_MAX_POC_LSB_MINUS4, 15, 245_760),
        (fields::SEQ_DELTA_PIC_ORDER_ALWAYS_ZERO, 1, 262_144),
    ];
    for (shift, mask, expected) in seq {
        assert_eq!(mask << shift, expected, "seq field at shift {shift}");
    }
    let pic = [
        (fields::PIC_ENTROPY_CODING_MODE, 1, 1),
        (fields::PIC_WEIGHTED_PRED, 1, 2),
        (fields::PIC_WEIGHTED_BIPRED_IDC, 3, 12),
        (fields::PIC_TRANSFORM_8X8_MODE, 1, 16),
        (fields::PIC_FIELD_PIC, 1, 32),
        (fields::PIC_CONSTRAINED_INTRA_PRED, 1, 64),
        (fields::PIC_ORDER_PRESENT, 1, 128),
        (fields::PIC_DEBLOCKING_FILTER_CONTROL_PRESENT, 1, 256),
        (fields::PIC_REDUNDANT_PIC_CNT_PRESENT, 1, 512),
        (fields::PIC_REFERENCE_PIC, 1, 1024),
    ];
    for (shift, mask, expected) in pic {
        assert_eq!(mask << shift, expected, "pic field at shift {shift}");
    }
}

#[test]
fn the_idr_call_sequence_and_buffers() {
    let (stream, header_bits) = stream_main_idr();
    let mut core = DecoderCore::new(Fake::new());
    let frame = dec(&mut core, &stream).unwrap().expect("a frame");
    assert_eq!((frame.width, frame.height), (64, 48));
    let va = core.va();
    // Main profile: ConstrainedBaseline is not tried (profile_idc 77), Main is supported.
    let calls = va.calls.clone();
    // The VUI says four frames and no reordering: five surfaces, every frame out at once.
    assert_eq!(calls[0], Call::Supports(VAProfileH264Main));
    assert_eq!(calls[1], Call::Configure(VAProfileH264Main, 64, 48, 5));
    let creates: Vec<_> = calls
        .iter()
        .filter_map(|c| match c {
            Call::Create(t, id) => Some((*t, *id)),
            _ => None,
        })
        .collect();
    assert_eq!(
        creates.iter().map(|c| c.0).collect::<Vec<_>>(),
        [
            VAPictureParameterBufferType,
            VAIQMatrixBufferType,
            VASliceParameterBufferType,
            VASliceDataBufferType
        ]
    );
    let ids: Vec<_> = creates.iter().map(|c| c.1).collect();
    let pos = |c: &Call| calls.iter().position(|x| x == c).unwrap();
    let surface = va.pictures[0].surface;
    // Create x4, Begin, Render(all four, in order), End, then the buffers go.
    assert!(pos(&Call::Create(creates[3].0, ids[3])) < pos(&Call::Begin(surface)));
    assert!(pos(&Call::Begin(surface)) < pos(&Call::Render(ids.clone())));
    assert!(pos(&Call::Render(ids.clone())) < pos(&Call::End));
    assert!(pos(&Call::End) < pos(&Call::Destroy(ids[0])));
    // The frame was read after a sync, from the picture's own surface.
    let sync = pos(&Call::Sync(surface));
    let read = pos(&Call::Read(surface, 64, 48));
    assert!(pos(&Call::End) < sync && sync < read);
    assert_eq!(
        calls
            .iter()
            .filter(|c| matches!(c, Call::Destroy(_)))
            .count(),
        4
    );

    let pic = va.pictures[0].pic();
    let picture_id = pic.CurrPic.picture_id;
    assert_eq!(picture_id, surface);
    assert_eq!(pic.CurrPic.frame_idx, 0);
    assert_eq!(
        (
            pic.CurrPic.TopFieldOrderCnt,
            pic.CurrPic.BottomFieldOrderCnt
        ),
        (0, 0)
    );
    for r in pic.ReferenceFrames {
        assert_eq!(r.picture_id, VA_INVALID_SURFACE);
        assert_eq!(r.flags, VA_PICTURE_H264_INVALID);
    }
    assert_eq!(pic.picture_width_in_mbs_minus1, 3);
    assert_eq!(pic.picture_height_in_mbs_minus1, 2);
    assert_eq!(
        (pic.bit_depth_luma_minus8, pic.bit_depth_chroma_minus8),
        (0, 0)
    );
    assert_eq!(pic.num_ref_frames, 2);
    // chroma 1, frame_mbs_only 16, direct_8x8 64, level 30 < 31 so no MinLumaBiPredSize8x8,
    // log2_max_frame_num_minus4 0, poc type 0 (0), log2_max_poc_lsb_minus4 2 << 14.
    assert_eq!(pic.seq_fields, 1 | 16 | 64 | (2 << 14));
    // deblocking control present (256) and reference (1024).
    assert_eq!(pic.pic_fields, 256 | 1024);
    assert_eq!(pic.frame_num, 0);
    assert_eq!(pic.num_slice_groups_minus1, 0);

    let iq = va.pictures[0].iq();
    assert!(iq.ScalingList4x4.iter().flatten().all(|&v| v == 16));
    assert!(iq.ScalingList8x8.iter().flatten().all(|&v| v == 16));

    let slices = va.pictures[0].slices();
    assert_eq!(slices.len(), 1);
    let s = slices[0];
    let nal = nal_bytes(&last_nal(&stream));
    assert_eq!(s.slice_data_size as usize, nal.len());
    assert_eq!(s.slice_data_offset, 0);
    assert_eq!(s.slice_data_flag, VA_SLICE_DATA_FLAG_ALL);
    assert_eq!(s.slice_data_bit_offset as usize, 8 + header_bits);
    assert_eq!(s.slice_type, 2);
    assert_eq!(s.first_mb_in_slice, 0);
    assert_eq!(*va.pictures[0].find(VASliceDataBufferType)[0], nal);
    assert_eq!(s.RefPicList0[0].picture_id, VA_INVALID_SURFACE);
}

/// The last NAL unit of the stream with a start code in front.
fn last_nal(stream: &[u8]) -> Vec<u8> {
    let nals = vaapi::parse::nal::split_annexb(stream);
    cat(&[&[0, 0, 0, 1], nals.last().unwrap()])
}

#[test]
fn a_p_frame_references_the_idr_and_the_encoder_stream_decodes() {
    let geom = Geometry::new(64, 48).unwrap();
    let sps = headers::sps_nal(&geom, 31);
    let pps = headers::pps_nal();
    let slice = |idr, frame_num| {
        let h = EncSlice {
            idr,
            idr_pic_id: 0,
            frame_num,
            slice_qp_delta: -2,
        };
        let packed = headers::slice_header_packed(&h);
        // The packed header is start code + NAL byte + header bits; append data and trailing bits.
        let mut w = BitWriter::new();
        let body = &packed.data[5..];
        for i in 0..(packed.bit_length as usize - 40) {
            w.put_bit(body[i / 8] >> (7 - i % 8) & 1 == 1);
        }
        for b in [0x12u8, 0x34] {
            w.put_bits(u32::from(b), 8);
        }
        w.put_trailing_bits();
        annexb_nal(h.nal_ref_idc(), if idr { 5 } else { 1 }, &w.into_bytes())
    };
    let mut core = DecoderCore::new(Fake::new());
    let f0 = dec(&mut core, &cat(&[&sps, &pps, &slice(true, 0)]))
        .unwrap()
        .expect("idr frame");
    assert_eq!((f0.width, f0.height), (64, 48));
    // Baseline with POC type 2 needs no reordering: the DPB holds one reference, the pool is 2.
    assert_eq!(
        core.va().calls[1],
        Call::Configure(VAProfileH264ConstrainedBaseline, 64, 48, 2)
    );
    let idr_surface = core.va().pictures[0].surface;
    let f1 = dec(&mut core, &slice(false, 1)).unwrap().expect("p frame");
    assert_eq!((f1.width, f1.height), (64, 48));
    let p = &core.va().pictures[1];
    assert_ne!(p.surface, idr_surface);
    let pic = p.pic();
    assert_eq!(pic.CurrPic.frame_idx, 1);
    assert_eq!(pic.CurrPic.TopFieldOrderCnt, 2);
    assert_eq!(pic.ReferenceFrames[0].picture_id, idr_surface);
    assert_eq!(
        pic.ReferenceFrames[0].flags,
        VA_PICTURE_H264_SHORT_TERM_REFERENCE
    );
    assert_eq!(pic.ReferenceFrames[0].frame_idx, 0);
    assert_eq!(pic.ReferenceFrames[1].picture_id, VA_INVALID_SURFACE);
    assert_eq!(pic.ReferenceFrames[1].flags, VA_PICTURE_H264_INVALID);
    let s = p.slices()[0];
    assert_eq!(s.slice_type, 0);
    assert_eq!(s.num_ref_idx_l0_active_minus1, 0);
    assert_eq!(s.slice_qp_delta, -2);
    assert_eq!(s.RefPicList0[0].picture_id, idr_surface);
    assert_eq!(s.RefPicList0[0].flags, VA_PICTURE_H264_SHORT_TERM_REFERENCE);
    assert_eq!(s.RefPicList0[1].picture_id, VA_INVALID_SURFACE);
    assert_eq!(s.RefPicList0[1].flags, VA_PICTURE_H264_INVALID);
    assert_eq!(s.RefPicList1[0].picture_id, VA_INVALID_SURFACE);
    // No new configure for the second picture, and the IDR surface is not reused while it is
    // the reference.
    assert_eq!(
        core.va()
            .calls
            .iter()
            .filter(|c| matches!(c, Call::Configure(..)))
            .count(),
        1
    );
}

#[test]
fn a_long_term_reference_carries_the_long_term_index() {
    let mut idr = Slice::idr();
    idr.long_term_ref = true;
    let (idr_nal, _) = idr.nal();
    let (p_nal, _) = Slice::p(1, 2).nal();
    let mut core = DecoderCore::new(Fake::new());
    dec(
        &mut core,
        &cat(&[&SpsOpts::main().nal(), &PpsOpts::default().nal(), &idr_nal]),
    )
    .unwrap();
    let idr_surface = core.va().pictures[0].surface;
    dec(&mut core, &p_nal).unwrap();
    let pic = core.va().pictures[1].pic();
    assert_eq!(pic.ReferenceFrames[0].picture_id, idr_surface);
    assert_eq!(
        pic.ReferenceFrames[0].flags,
        VA_PICTURE_H264_LONG_TERM_REFERENCE
    );
    assert_eq!(pic.ReferenceFrames[0].frame_idx, 0);
    let s = core.va().pictures[1].slices()[0];
    assert_eq!(s.RefPicList0[0].flags, VA_PICTURE_H264_LONG_TERM_REFERENCE);
}

#[test]
fn several_slices_make_one_picture_with_one_render() {
    let mut s0 = Slice::idr();
    let mut s1 = Slice::idr();
    s1.first_mb = 4;
    s0.data = vec![1, 2, 3];
    s1.data = vec![9, 8, 7, 6, 5];
    let (n0, b0) = s0.nal();
    let (n1, b1) = s1.nal();
    let mut core = DecoderCore::new(Fake::new());
    dec(
        &mut core,
        &cat(&[&SpsOpts::main().nal(), &PpsOpts::default().nal(), &n0, &n1]),
    )
    .unwrap()
    .expect("one frame");
    let va = core.va();
    assert_eq!(va.pictures.len(), 1);
    let renders: Vec<_> = va
        .calls
        .iter()
        .filter(|c| matches!(c, Call::Render(_)))
        .collect();
    assert_eq!(renders.len(), 1);
    // pic, iq, then (param, data) per slice.
    let types: Vec<_> = va.pictures[0].buffers.iter().map(|b| b.0).collect();
    assert_eq!(
        types,
        [
            VAPictureParameterBufferType,
            VAIQMatrixBufferType,
            VASliceParameterBufferType,
            VASliceDataBufferType,
            VASliceParameterBufferType,
            VASliceDataBufferType
        ]
    );
    let slices = va.pictures[0].slices();
    assert_eq!(slices[0].first_mb_in_slice, 0);
    assert_eq!(slices[1].first_mb_in_slice, 4);
    assert_eq!(slices[0].slice_data_bit_offset as usize, 8 + b0);
    assert_eq!(slices[1].slice_data_bit_offset as usize, 8 + b1);
    assert_eq!(slices[1].slice_data_size as usize, nal_bytes(&n1).len());
}

#[test]
fn the_bit_offset_counts_the_unescaped_header_and_the_data_is_the_escaped_nal() {
    // A header whose payload needs an emulation prevention byte in the slice data.
    let mut s = Slice::idr();
    s.data = vec![0; 6];
    let (nal, bits) = s.nal();
    let escaped = nal_bytes(&nal);
    assert!(escaped.windows(3).any(|w| w == [0, 0, 3]), "has an escape");
    let mut core = DecoderCore::new(Fake::new());
    dec(
        &mut core,
        &cat(&[&SpsOpts::main().nal(), &PpsOpts::default().nal(), &nal]),
    )
    .unwrap();
    let va = core.va();
    assert_eq!(*va.pictures[0].find(VASliceDataBufferType)[0], escaped);
    assert_eq!(
        va.pictures[0].slices()[0].slice_data_bit_offset as usize,
        8 + bits
    );
}

#[test]
fn sps_and_pps_flags_reach_the_picture_buffer() {
    let mut sps = SpsOpts::main();
    sps.profile = 100;
    sps.level = 40;
    sps.gaps = true;
    sps.poc_type = 1;
    sps.delta_zero = true;
    sps.log2_fn_minus4 = 12;
    let pps = PpsOpts {
        cabac: true,
        pic_order_present: true,
        weighted_pred: true,
        weighted_bipred_idc: 2,
        constrained_intra: true,
        redundant: true,
        high: Some(true),
        qp: -3,
        chroma_qp: 2,
        second_chroma_qp: -4,
        ..Default::default()
    };
    // Slice header: first_mb, type, pps, frame_num (16 bits), idr_pic_id, redundant_pic_cnt (the
    // PPS has it), marking, slice_qp_delta, deblocking.
    let mut w = BitWriter::new();
    w.put_ue(0);
    w.put_ue(2);
    w.put_ue(0);
    w.put_bits(0, 16);
    w.put_ue(0); // idr_pic_id
    w.put_ue(0); // redundant_pic_cnt
    w.put_bit(false);
    w.put_bit(false); // dec_ref_pic_marking
    w.put_se(0);
    w.put_ue(0);
    w.put_se(0);
    w.put_se(0);
    w.put_bits(0xAB, 8);
    w.put_trailing_bits();
    let nal = annexb_nal(3, 5, &w.into_bytes());
    let mut core = DecoderCore::new(Fake::new());
    let r = dec(&mut core, &cat(&[&sps.nal(), &pps.nal(), &nal]));
    r.unwrap();
    let pic = core.va().pictures[0].pic();
    // chroma 1, gaps 8, frame_mbs_only 16, direct8x8 64, level 40 >= 31: 128, frame num 12 << 8,
    // poc type 1 << 12, delta zero 262144.
    assert_eq!(
        pic.seq_fields,
        1 | 8 | 16 | 64 | 128 | (12 << 8) | (1 << 12) | 262_144
    );
    // entropy 1, weighted_pred 2, bipred idc 2 << 2, transform_8x8 16, constrained intra 64,
    // pic_order_present 128, deblocking control 256, redundant 512, reference 1024.
    assert_eq!(pic.pic_fields, 1 | 2 | 8 | 16 | 64 | 128 | 256 | 512 | 1024);
    assert_eq!(pic.pic_init_qp_minus26, -3);
    assert_eq!(pic.chroma_qp_index_offset, 2);
    assert_eq!(pic.second_chroma_qp_index_offset, -4);
}

#[test]
fn profile_choice_follows_the_sps_and_the_driver() {
    let sps = |profile: u8, constraint: u8, chroma: u32, depth: u32| {
        let mut o = SpsOpts::main();
        o.profile = profile;
        o.constraint = constraint;
        o.chroma = chroma;
        o.bit_depth = depth;
        let nal = o.nal();
        Sps::parse(&vaapi::parse::nal::unescape(&nal_bytes(&nal)[1..])).unwrap()
    };
    let all = |_: VAProfile| true;
    let cb = VAProfileH264ConstrainedBaseline;
    let (main, high) = (VAProfileH264Main, VAProfileH264High);
    assert_eq!(choose_profile(&sps(66, 0, 1, 8), all).unwrap(), cb);
    assert_eq!(choose_profile(&sps(77, 0x40, 1, 8), all).unwrap(), cb);
    assert_eq!(choose_profile(&sps(77, 0, 1, 8), all).unwrap(), main);
    assert_eq!(choose_profile(&sps(100, 0, 1, 8), all).unwrap(), high);
    assert_eq!(choose_profile(&sps(110, 0, 1, 8), all).unwrap(), high);
    // A driver without ConstrainedBaseline falls up to Main, then High.
    assert_eq!(
        choose_profile(&sps(66, 0, 1, 8), |p| p != cb).unwrap(),
        main
    );
    assert_eq!(
        choose_profile(&sps(66, 0, 1, 8), |p| p == high).unwrap(),
        high
    );
    assert_eq!(
        choose_profile(&sps(77, 0, 1, 8), |p| p != main).unwrap(),
        high
    );
    // Main never falls down to ConstrainedBaseline.
    assert!(matches!(
        choose_profile(&sps(77, 0, 1, 8), |p| p == cb),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        choose_profile(&sps(100, 0, 1, 8), |p| p != high),
        Err(Error::Unsupported(_))
    ));
    // Extended and the high bit depth, 4:2:2 and monochrome profiles are refused.
    assert!(matches!(
        choose_profile(&sps(88, 0, 1, 8), all),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        choose_profile(&sps(122, 0, 1, 8), all),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        choose_profile(&sps(110, 0, 1, 10), all),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        choose_profile(&sps(100, 0, 2, 8), all),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        choose_profile(&sps(100, 0, 3, 8), all),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        choose_profile(&sps(100, 0, 0, 8), all),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn the_driver_decides_which_profiles_are_tried() {
    // Constrained Baseline stream, driver with High only: ConstrainedBaseline, Main, High asked.
    let mut sps = SpsOpts::main();
    sps.profile = 66;
    sps.poc_type = 2;
    sps.vui = None;
    let (slice, _) = Slice {
        poc_lsb: None,
        ..Slice::idr()
    }
    .nal();
    let stream = cat(&[&sps.nal(), &PpsOpts::default().nal(), &slice]);
    let mut core = DecoderCore::new(Fake::with_profiles(&[VAProfileH264High]));
    dec(&mut core, &stream).unwrap().expect("a frame");
    let calls = &core.va().calls;
    assert_eq!(
        calls[..4],
        [
            Call::Supports(VAProfileH264ConstrainedBaseline),
            Call::Supports(VAProfileH264Main),
            Call::Supports(VAProfileH264High),
            Call::Configure(VAProfileH264High, 64, 48, 3),
        ]
    );
    // No profile at all.
    let mut core = DecoderCore::new(Fake::with_profiles(&[]));
    assert!(matches!(
        dec(&mut core, &stream),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn streams_the_decoder_refuses_are_unsupported() {
    let idr = Slice::idr().nal().0;
    let pps = PpsOpts::default().nal();
    let run = |sps: Vec<u8>, pps: &[u8]| {
        let mut core = DecoderCore::new(Fake::new());
        let r = dec(&mut core, &cat(&[&sps, pps, &idr]));
        assert!(core.va().pictures.is_empty(), "nothing was decoded");
        r
    };
    let mut interlaced = SpsOpts::main();
    interlaced.frame_mbs_only = false;
    assert!(matches!(
        run(interlaced.nal(), &pps),
        Err(Error::Unsupported(_))
    ));
    let mut y422 = SpsOpts::main();
    y422.profile = 122;
    y422.chroma = 2;
    assert!(matches!(run(y422.nal(), &pps), Err(Error::Unsupported(_))));
    let mut ten = SpsOpts::main();
    ten.profile = 110;
    ten.bit_depth = 10;
    assert!(matches!(run(ten.nal(), &pps), Err(Error::Unsupported(_))));
    let fmo = PpsOpts {
        slice_groups: 1,
        ..Default::default()
    };
    assert!(matches!(
        run(SpsOpts::main().nal(), &fmo.nal()),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn the_pool_follows_the_dpb_and_is_rebuilt_only_when_something_changes() {
    let pps = PpsOpts::default().nal();
    let idr = Slice::idr().nal().0;
    let mut core = DecoderCore::new(Fake::new());
    let stream = |sps: &SpsOpts| cat(&[&sps.nal(), &pps, &idr]);
    let configures = |core: &DecoderCore<Fake>| -> Vec<Call> {
        core.va()
            .calls
            .iter()
            .filter(|c| matches!(c, Call::Configure(..)))
            .cloned()
            .collect()
    };
    // The VUI's four frames: five surfaces.
    let a = SpsOpts::main();
    dec(&mut core, &stream(&a)).unwrap();
    assert_eq!(
        configures(&core),
        [Call::Configure(VAProfileH264Main, 64, 48, 5)]
    );
    // The same SPS and another IDR: no new configuration.
    dec(&mut core, &stream(&a)).unwrap();
    assert_eq!(configures(&core).len(), 1);
    // A new size.
    let mut b = a.clone();
    b.mbw = 5;
    dec(&mut core, &stream(&b)).unwrap();
    assert_eq!(configures(&core).len(), 2);
    assert_eq!(
        configures(&core)[1],
        Call::Configure(VAProfileH264Main, 80, 48, 5)
    );
    // A new DPB size.
    let mut c = b.clone();
    c.vui = Some((0, 6));
    dec(&mut core, &stream(&c)).unwrap();
    assert_eq!(
        configures(&core)[2],
        Call::Configure(VAProfileH264Main, 80, 48, 7)
    );
    // A new profile, same size.
    let mut d = c.clone();
    d.profile = 100;
    dec(&mut core, &stream(&d)).unwrap();
    assert_eq!(
        configures(&core)[3],
        Call::Configure(VAProfileH264High, 80, 48, 7)
    );
    assert_eq!(configures(&core).len(), 4);
}

#[test]
fn nothing_is_shown_before_the_first_idr() {
    let mut core = DecoderCore::new(Fake::new());
    let p = Slice::p(1, 2).nal().0;
    let sets = cat(&[&SpsOpts::main().nal(), &PpsOpts::default().nal()]);
    assert_eq!(dec(&mut core, &cat(&[&sets, &p])).unwrap(), None);
    assert!(core.va().pictures.is_empty());
    assert!(
        !core.va().calls.iter().any(|c| matches!(c, Call::Begin(_))),
        "no picture was decoded"
    );
    // The IDR starts the stream, and the P after it decodes.
    let idr = Slice::idr().nal().0;
    assert!(dec(&mut core, &idr).unwrap().is_some());
    assert!(dec(&mut core, &p).unwrap().is_some());
}

#[test]
fn an_error_resets_and_waits_for_the_next_idr() {
    let (stream, _) = stream_main_idr();
    let mut core = DecoderCore::new(Fake::new());
    dec(&mut core, &stream).unwrap().expect("first frame");
    let p1 = Slice::p(1, 2).nal().0;
    let p2 = Slice::p(2, 4).nal().0;
    core.va_mut().fail = Some("vaRenderPicture");
    assert!(dec(&mut core, &p1).is_err());
    // The buffers made for the failed picture are destroyed.
    let calls = core.va_mut().take_calls();
    let created = calls
        .iter()
        .filter(|c| matches!(c, Call::Create(..)))
        .count();
    let destroyed = calls
        .iter()
        .filter(|c| matches!(c, Call::Destroy(_)))
        .count();
    assert_eq!(created, destroyed);
    core.va_mut().fail = None;
    // Still waiting: P frames are dropped without error and without a decode.
    assert_eq!(dec(&mut core, &p2).unwrap(), None);
    assert!(
        !core
            .va_mut()
            .take_calls()
            .iter()
            .any(|c| matches!(c, Call::Begin(_)))
    );
    // An IDR recovers, with the pool kept.
    let idr = Slice::idr().nal().0;
    assert!(dec(&mut core, &idr).unwrap().is_some());
    assert!(
        !core
            .va_mut()
            .take_calls()
            .iter()
            .any(|c| matches!(c, Call::Configure(..)))
    );
    // And P frames reference it again.
    assert!(dec(&mut core, &Slice::p(1, 2).nal().0).unwrap().is_some());
}

#[test]
fn a_frame_num_gap_is_an_error() {
    let (stream, _) = stream_main_idr();
    let mut core = DecoderCore::new(Fake::new());
    dec(&mut core, &stream).unwrap();
    dec(&mut core, &Slice::p(1, 2).nal().0).unwrap();
    // frame_num 3 after 1: frame 2 is missing.
    let r = dec(&mut core, &Slice::p(3, 6).nal().0);
    assert!(matches!(r, Err(Error::Output(_))), "{r:?}");
    assert_eq!(dec(&mut core, &Slice::p(4, 8).nal().0).unwrap(), None);
}

#[test]
fn a_frame_num_gap_is_accepted_when_the_stream_allows_gaps() {
    let mut sps = SpsOpts::main();
    sps.gaps = true;
    let (idr, _) = Slice::idr().nal();
    let stream = cat(&[&sps.nal(), &PpsOpts::default().nal(), &idr]);
    let mut core = DecoderCore::new(Fake::new());
    dec(&mut core, &stream).unwrap();
    dec(&mut core, &Slice::p(1, 2).nal().0).unwrap();
    // frame_num 3 after 1: allowed, no non-existing frames are inserted.
    let r = dec(&mut core, &Slice::p(3, 6).nal().0);
    assert!(r.is_ok(), "{r:?}");
}

#[test]
fn frame_num_wraps_and_a_non_reference_repeats_it() {
    let (stream, _) = stream_main_idr();
    let mut core = DecoderCore::new(Fake::new());
    dec(&mut core, &stream).unwrap();
    // log2_max_frame_num is 4: 16 values.
    let mut poc = 0;
    for n in 1..=17u32 {
        poc += 2;
        let s = Slice::p(n % 16, poc % 64);
        dec(&mut core, &s.nal().0).unwrap().expect("frame");
    }
    // A non-reference P after frame_num 1 (the last reference) carries frame_num 2, and the next
    // reference carries 2 again.
    let mut nonref = Slice::p(2, 40);
    nonref.ref_idc = 0;
    dec(&mut core, &nonref.nal().0).unwrap().expect("frame");
    dec(&mut core, &Slice::p(2, 42).nal().0)
        .unwrap()
        .expect("frame");
}

#[test]
fn the_vui_reorder_count_delays_output() {
    let mut sps = SpsOpts::main();
    sps.vui = Some((1, 2));
    let sets = cat(&[&sps.nal(), &PpsOpts::default().nal()]);
    let mut core = DecoderCore::new(Fake::new());
    let idr = Slice::idr().nal().0;
    // The VUI's max_dec_frame_buffering (2) sizes the DPB: 3 surfaces.
    assert_eq!(dec(&mut core, &cat(&[&sets, &idr])).unwrap(), None);
    assert_eq!(
        core.va().calls[1],
        Call::Configure(VAProfileH264Main, 64, 48, 3)
    );
    let idr_surface = core.va().pictures[0].surface;
    // P with POC 8: the IDR (POC 0) is bumped.
    let f = dec(&mut core, &Slice::p(1, 8).nal().0).unwrap();
    assert!(f.is_some());
    assert!(core.va().calls.contains(&Call::Read(idr_surface, 64, 48)));
    let p_surface = core.va().pictures[1].surface;
    assert!(!core.va().calls.contains(&Call::Read(p_surface, 64, 48)));
    // A non-reference B with POC 4 comes out before the P (POC 8).
    let b = dec(&mut core, &Slice::b(2, 4, 0).nal().0).unwrap();
    assert!(b.is_some());
    let b_surface = core.va().pictures[2].surface;
    assert!(core.va().calls.contains(&Call::Read(b_surface, 64, 48)));
    assert!(!core.va().calls.contains(&Call::Read(p_surface, 64, 48)));
    let s = core.va().pictures[2].slices()[0];
    assert_eq!(s.slice_type, 1);
    assert_eq!(s.direct_spatial_mv_pred_flag, 1);
    // Both lists of the B slice are built: the IDR (POC 0) and P (POC 8) around POC 4.
    assert_eq!(s.RefPicList0[0].picture_id, idr_surface);
    assert_eq!(s.RefPicList1[0].picture_id, p_surface);
}

#[test]
fn crop_and_deinterleave_to_i420() {
    // 64x48 coded; crop 2 units (4 px) left, 1 unit (2 px) top, 3 units right, 2 bottom.
    let (w, h, pitch) = (64usize, 48usize, 80usize);
    let y = pattern_y(7, w, h, pitch);
    let uv = pattern_uv(7, w, h / 2, pitch);
    let planes = Nv12Planes {
        y: &y,
        uv: &uv,
        pitch_y: pitch,
        pitch_uv: pitch,
    };
    let out = nv12_to_i420(&planes, (4, 2, 54, 42));
    assert_eq!((out.width, out.height), (54, 42));
    assert_eq!(out.y.len(), 54 * 42);
    // Room for the chroma behind the luma, so packing the frame does not move the luma again.
    assert!(out.y.capacity() >= 54 * 42 + 2 * 27 * 21);
    assert_eq!(out.u.len(), 27 * 21);
    assert_eq!(out.v.len(), 27 * 21);
    assert_eq!(out.y[0], (7 + 4 + 2 * 3) as u8);
    assert_eq!(out.y[54 * 41 + 53], (7 + 57 + 43 * 3) as u8);
    assert_eq!(out.y[54 + 1], (7 + 5 + 3 * 3) as u8);
    // Chroma sample (0, 0) of the output is chroma column 2, row 1 of the surface.
    assert_eq!(out.u[0], (7 + 2 + 100 + 1) as u8);
    assert_eq!(out.v[0], (7 + 2 + 200 + 1) as u8);
    assert_eq!(out.u[27 * 20 + 26], (7 + 28 + 100 + 21) as u8);
    assert_eq!(out.v[27 * 20 + 26], (7 + 28 + 200 + 21) as u8);
}

#[test]
fn the_decoder_applies_the_sps_crop() {
    let mut sps = SpsOpts::main();
    sps.crop = [2, 3, 1, 2]; // left 4, right 6, top 2, bottom 4 pixels
    let idr = Slice::idr().nal().0;
    let mut core = DecoderCore::new(Fake::new());
    let f = dec(
        &mut core,
        &cat(&[&sps.nal(), &PpsOpts::default().nal(), &idr]),
    )
    .unwrap()
    .unwrap();
    assert_eq!((f.width, f.height), (64 - 10, 48 - 6));
    let surface = core.va().pictures[0].surface;
    assert_eq!(f.y[0], (surface as usize + 4 + 2 * 3) as u8);
    assert_eq!(f.u[0], (surface as usize + 2 + 100 + 1) as u8);
    assert_eq!(f.v[0], (surface as usize + 2 + 200 + 1) as u8);
}

#[test]
fn the_output_queue_is_bounded() {
    assert_eq!(MAX_QUEUED_FRAMES, 17);
    let frame = |n: u8| DecodedI420 {
        width: 2,
        height: 2,
        y: vec![n; 4],
        u: vec![n],
        v: vec![n],
    };
    let mut q = OutputQueue::default();
    for n in 0..30u8 {
        q.push(frame(n));
        assert!(q.len() <= MAX_QUEUED_FRAMES);
    }
    // The oldest frames were dropped.
    assert_eq!(q.pop().unwrap().y[0], 30 - 17);
    assert_eq!(q.len(), 16);
    q.clear();
    assert!(q.pop().is_none());
}
