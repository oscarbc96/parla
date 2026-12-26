//! The encoder's sequencing against a fake libva that records every call.
#![allow(non_snake_case)]

use std::collections::HashMap;
use std::ffi::c_void;

use vaapi::engine::{Core, EncoderConfig, I420, Setup, Va, pod_bytes, read_pod, read_segments};
use vaapi::error::Error;
use vaapi::ffi::*;
use vaapi::headers::{self, Geometry};

use crate::h264_parse::*;

const SURFACES: [VASurfaceID; 3] = [10, 11, 12];
const ALL_PACKED: u32 =
    VA_ENC_PACKED_HEADER_SEQUENCE | VA_ENC_PACKED_HEADER_PICTURE | VA_ENC_PACKED_HEADER_SLICE;

#[derive(Clone, Debug, PartialEq)]
enum Call {
    Create(VABufferType, VABufferID),
    CreateCoded(usize, VABufferID),
    Destroy(VABufferID),
    Upload(VASurfaceID),
    Begin(VASurfaceID),
    Render(Vec<VABufferID>),
    End,
    Sync(VASurfaceID),
    Map(VABufferID),
    Unmap(VABufferID),
}

/// What one picture was given: the render groups, each a list of (type, bytes).
#[derive(Default, Clone)]
struct Picture {
    surface: VASurfaceID,
    groups: Vec<Vec<(VABufferType, Vec<u8>)>>,
}

impl Picture {
    fn types(&self) -> Vec<Vec<VABufferType>> {
        self.groups
            .iter()
            .map(|g| g.iter().map(|b| b.0).collect())
            .collect()
    }
    fn all(&self) -> impl Iterator<Item = &(VABufferType, Vec<u8>)> {
        self.groups.iter().flatten()
    }
    fn find(&self, ty: VABufferType) -> Vec<&Vec<u8>> {
        self.all().filter(|b| b.0 == ty).map(|b| &b.1).collect()
    }
    fn seq(&self) -> Option<VAEncSequenceParameterBufferH264> {
        self.find(VAEncSequenceParameterBufferType)
            .first()
            .map(|b| read_pod(b))
    }
    fn pic(&self) -> VAEncPictureParameterBufferH264 {
        read_pod(self.find(VAEncPictureParameterBufferType)[0])
    }
    fn slice(&self) -> VAEncSliceParameterBufferH264 {
        read_pod(self.find(VAEncSliceParameterBufferType)[0])
    }
    fn misc(&self, kind: u32) -> Option<Vec<u8>> {
        self.find(VAEncMiscParameterBufferType)
            .into_iter()
            .find(|b| u32::from_le_bytes(b[..4].try_into().unwrap()) == kind)
            .map(|b| b[4..].to_vec())
    }
    fn rc(&self) -> Option<VAEncMiscParameterRateControl> {
        self.misc(VAEncMiscParameterTypeRateControl)
            .map(|b| read_pod(&b))
    }
}

#[derive(Default)]
struct Fake {
    calls: Vec<Call>,
    buffers: HashMap<VABufferID, (VABufferType, Vec<u8>)>,
    next_id: VABufferID,
    pictures: Vec<Picture>,
    fail: Option<&'static str>,
    /// Segments the next map returns instead of the simulated driver output.
    output: Option<Vec<Vec<u8>>>,
    /// The simulated driver writes its own SPS and PPS (driver-generated headers) or not.
    driver_writes_parameter_sets: bool,
    // Boxed so segment addresses stay stable while the chain grows.
    #[allow(clippy::vec_box)]
    chain: Vec<Box<VACodedBufferSegment>>,
    payloads: Vec<Vec<u8>>,
}

impl Fake {
    fn new() -> Self {
        Self {
            next_id: 100,
            ..Default::default()
        }
    }

    fn check(&self, call: &'static str) -> Result<(), Error> {
        if self.fail == Some(call) {
            Err(Error::Va {
                call,
                status: -1,
                message: "injected".into(),
            })
        } else {
            Ok(())
        }
    }

    fn simulated_output(&self) -> Vec<Vec<u8>> {
        let pic = self.pictures.last().expect("a picture");
        let idr = pic.pic().pic_fields & 1 == 1;
        let mut out = Vec::new();
        let packed_data: Vec<&Vec<u8>> = pic.find(VAEncPackedHeaderDataBufferType);
        // Packed sequence and picture headers come back in the stream, the slice header does not
        // stand alone (it is part of the slice NAL).
        let (seq_pic, _) = packed_data.split_at(packed_data.len().min(if idr { 2 } else { 0 }));
        for p in seq_pic {
            out.push((*p).clone());
        }
        if self.driver_writes_parameter_sets && seq_pic.is_empty() && idr {
            let g = Geometry::new(pic.seq().map_or(640, |_| 640), 360).unwrap();
            out.push(headers::sps_nal(&g, 31));
            out.push(headers::pps_nal());
        }
        out.push(vec![
            0,
            0,
            0,
            1,
            if idr { 0x65 } else { 0x41 },
            0x88,
            0x84,
            0x21,
            0xA0,
        ]);
        out
    }
}

impl Va for Fake {
    fn create_buffer(&mut self, ty: VABufferType, data: &[u8]) -> Result<VABufferID, Error> {
        self.check("vaCreateBuffer")?;
        let id = self.next_id;
        self.next_id += 1;
        self.buffers.insert(id, (ty, data.to_vec()));
        self.calls.push(Call::Create(ty, id));
        Ok(id)
    }
    fn create_coded_buffer(&mut self, size: usize) -> Result<VABufferID, Error> {
        let id = self.next_id;
        self.next_id += 1;
        self.buffers.insert(id, (VAEncCodedBufferType, Vec::new()));
        self.calls.push(Call::CreateCoded(size, id));
        Ok(id)
    }
    fn destroy_buffer(&mut self, id: VABufferID) {
        self.calls.push(Call::Destroy(id));
    }
    fn upload(&mut self, surface: VASurfaceID, _frame: &I420<'_>) -> Result<(), Error> {
        self.check("upload")?;
        self.calls.push(Call::Upload(surface));
        Ok(())
    }
    fn begin_picture(&mut self, surface: VASurfaceID) -> Result<(), Error> {
        self.check("vaBeginPicture")?;
        self.calls.push(Call::Begin(surface));
        self.pictures.push(Picture {
            surface,
            groups: Vec::new(),
        });
        Ok(())
    }
    fn render_picture(&mut self, ids: &[VABufferID]) -> Result<(), Error> {
        self.check("vaRenderPicture")?;
        self.calls.push(Call::Render(ids.to_vec()));
        let group = ids.iter().map(|id| self.buffers[id].clone()).collect();
        self.pictures.last_mut().unwrap().groups.push(group);
        Ok(())
    }
    fn end_picture(&mut self) -> Result<(), Error> {
        self.calls.push(Call::End);
        self.check("vaEndPicture")
    }
    fn sync_surface(&mut self, surface: VASurfaceID) -> Result<(), Error> {
        self.check("vaSyncSurface")?;
        self.calls.push(Call::Sync(surface));
        Ok(())
    }
    fn map_buffer(&mut self, id: VABufferID) -> Result<*mut c_void, Error> {
        self.check("vaMapBuffer")?;
        self.calls.push(Call::Map(id));
        let segments = self
            .output
            .take()
            .unwrap_or_else(|| self.simulated_output());
        self.payloads = segments;
        self.chain.clear();
        for p in &self.payloads {
            let mut seg = Box::new(VACodedBufferSegment::zeroed());
            seg.size = p.len() as u32;
            seg.buf = p.as_ptr() as *mut c_void;
            self.chain.push(seg);
        }
        for i in 0..self.chain.len().saturating_sub(1) {
            let next = &*self.chain[i + 1] as *const VACodedBufferSegment as *mut c_void;
            self.chain[i].next = next;
        }
        Ok(self.chain.first().map_or(std::ptr::null_mut(), |s| {
            &**s as *const VACodedBufferSegment as *mut c_void
        }))
    }
    fn unmap_buffer(&mut self, id: VABufferID) -> Result<(), Error> {
        self.calls.push(Call::Unmap(id));
        self.check("vaUnmapBuffer")
    }
}

fn cfg() -> EncoderConfig {
    EncoderConfig {
        width: 640,
        height: 360,
        fps: 30,
        bitrate_kbps: 800,
    }
}

fn core_with(cfg: EncoderConfig, packed: u32, fake: Fake) -> Core<Fake> {
    Core::new(
        fake,
        Setup {
            surfaces: SURFACES,
            packed_headers: packed,
        },
        cfg,
    )
    .unwrap()
}

fn core() -> Core<Fake> {
    core_with(cfg(), ALL_PACKED, Fake::new())
}

struct Planes {
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    w: usize,
}

fn planes(w: usize, h: usize) -> Planes {
    Planes {
        y: vec![90; w * h],
        u: vec![128; w * h / 4],
        v: vec![128; w * h / 4],
        w,
    }
}

fn enc(c: &mut Core<Fake>, p: &Planes, force: bool) -> Result<vaapi::engine::Encoded, Error> {
    c.encode(&p.y, &p.u, &p.v, (p.w, p.w / 2, p.w / 2), force)
}

fn p640() -> Planes {
    planes(640, 360)
}

fn pic_of(c: &Core<Fake>) -> Picture {
    c.backend().pictures.last().unwrap().clone()
}

// ---------------------------------------------------------------- construction

#[test]
fn the_coded_buffer_is_created_once_up_front_and_reused() {
    let mut c = core();
    let created: Vec<_> = c
        .backend()
        .calls
        .iter()
        .filter(|x| matches!(x, Call::CreateCoded(..)))
        .cloned()
        .collect();
    assert_eq!(created.len(), 1);
    let Call::CreateCoded(size, id) = created[0] else {
        unreachable!()
    };
    assert!(size >= 640 * 368, "room for a worst case frame, got {size}");
    let p = p640();
    for _ in 0..3 {
        enc(&mut c, &p, false).unwrap();
    }
    let maps: Vec<_> = c
        .backend()
        .calls
        .iter()
        .filter_map(|x| if let Call::Map(i) = x { Some(*i) } else { None })
        .collect();
    assert_eq!(maps, vec![id; 3]);
    assert_eq!(
        c.backend()
            .calls
            .iter()
            .filter(|x| matches!(x, Call::CreateCoded(..)))
            .count(),
        1
    );
}

#[test]
fn zero_fps_or_bitrate_or_a_bad_size_is_rejected() {
    for bad in [
        EncoderConfig { fps: 0, ..cfg() },
        EncoderConfig {
            bitrate_kbps: 0,
            ..cfg()
        },
        EncoderConfig { width: 4, ..cfg() },
    ] {
        let r = Core::new(
            Fake::new(),
            Setup {
                surfaces: SURFACES,
                packed_headers: 0,
            },
            bad,
        );
        assert!(matches!(r, Err(Error::InvalidInput(_))), "{bad:?}");
    }
}

// ---------------------------------------------------------------- the first frame

#[test]
fn first_frame_call_sequence_and_buffer_order() {
    let mut c = core();
    let out = enc(&mut c, &p640(), false).unwrap();
    assert!(out.keyframe);
    let calls = &c.backend().calls;
    let kinds: Vec<&str> = calls
        .iter()
        .skip(1) // the coded buffer
        .map(|x| match x {
            Call::Create(..) => "create",
            Call::Upload(_) => "upload",
            Call::Begin(_) => "begin",
            Call::Render(_) => "render",
            Call::End => "end",
            Call::Sync(_) => "sync",
            Call::Map(_) => "map",
            Call::Unmap(_) => "unmap",
            Call::Destroy(_) => "destroy",
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    // All buffers are created, then the picture is uploaded and rendered in four groups.
    let first_upload = kinds.iter().position(|k| *k == "upload").unwrap();
    assert!(
        kinds[..first_upload].iter().all(|k| *k == "create")
            || kinds[..first_upload]
                .iter()
                .all(|k| *k == "create" || *k == "upload")
    );
    let tail: Vec<&str> = kinds
        .iter()
        .copied()
        .filter(|k| *k != "create" && *k != "destroy")
        .collect();
    // The parameter buffers go after the picture was read, not at vaEndPicture.
    let first_destroy = kinds.iter().position(|k| *k == "destroy").unwrap();
    let end = kinds.iter().position(|k| *k == "end").unwrap();
    assert!(first_destroy > end);
    assert_eq!(
        tail,
        [
            "upload", "begin", "render", "render", "render", "render", "end", "sync", "map",
            "unmap"
        ]
    );
    assert_eq!(
        calls.iter().find_map(|x| if let Call::Upload(s) = x {
            Some(*s)
        } else {
            None
        }),
        Some(SURFACES[0])
    );
    assert_eq!(
        calls.iter().find_map(|x| if let Call::Begin(s) = x {
            Some(*s)
        } else {
            None
        }),
        Some(SURFACES[0]),
        "the input surface is the source"
    );
    assert!(calls.iter().any(|x| *x == Call::Sync(SURFACES[0])));
    assert_buffers_balanced(&c.backend().calls[1..], "IDR");

    let pic = pic_of(&c);
    use vaapi::ffi::{
        VAEncMiscParameterBufferType as M, VAEncPackedHeaderDataBufferType as PD,
        VAEncPackedHeaderParameterBufferType as PP, VAEncPictureParameterBufferType as P,
        VAEncSequenceParameterBufferType as S, VAEncSliceParameterBufferType as SL,
    };
    assert_eq!(
        pic.types(),
        vec![
            vec![S, PP, PD],
            vec![M, M, M],
            vec![P, PP, PD],
            vec![SL, PP, PD]
        ]
    );
}

#[test]
fn sequence_parameters_match_the_stream() {
    let mut c = core();
    enc(&mut c, &p640(), false).unwrap();
    let seq = pic_of(&c).seq().expect("sequence buffer on the IDR");
    assert_eq!(seq.seq_parameter_set_id, 0);
    assert_eq!(seq.level_idc, 31);
    assert_eq!(seq.intra_period, 300);
    assert_eq!(seq.intra_idr_period, 300);
    assert_eq!(seq.ip_period, 1, "no B frames");
    assert_eq!(seq.bits_per_second, 800_000);
    assert_eq!(seq.max_num_ref_frames, 1);
    assert_eq!(
        (seq.picture_width_in_mbs, seq.picture_height_in_mbs),
        (40, 23)
    );
    let f = seq.seq_fields;
    assert_eq!(f & 3, 1, "chroma_format_idc 4:2:0");
    assert_eq!((f >> 2) & 1, 1, "frame_mbs_only");
    assert_eq!((f >> 3) & 1, 0);
    assert_eq!((f >> 5) & 1, 1, "direct_8x8_inference");
    assert_eq!((f >> 6) & 0xF, headers::LOG2_MAX_FRAME_NUM_MINUS4);
    assert_eq!((f >> 10) & 3, 2, "pic_order_cnt_type");
    assert_eq!(seq.frame_cropping_flag, 1);
    assert_eq!(
        (
            seq.frame_crop_left_offset,
            seq.frame_crop_right_offset,
            seq.frame_crop_top_offset,
            seq.frame_crop_bottom_offset
        ),
        (0, 0, 0, 4)
    );
    assert_eq!(seq.vui_parameters_present_flag, 0);
}

#[test]
fn rate_control_and_frame_rate_are_set_on_the_first_frame() {
    let mut c = core();
    enc(&mut c, &p640(), false).unwrap();
    let pic = pic_of(&c);
    let rc = pic.rc().expect("rate control buffer");
    assert_eq!(rc.bits_per_second, 800_000);
    assert_eq!(rc.target_percentage, 100, "CBR");
    let fr: VAEncMiscParameterFrameRate = read_pod(
        &pic.misc(VAEncMiscParameterTypeFrameRate)
            .expect("frame rate buffer"),
    );
    assert_eq!(fr.framerate, 30);
    let hrd: VAEncMiscParameterHRD =
        read_pod(&pic.misc(VAEncMiscParameterTypeHRD).expect("hrd buffer"));
    assert!(hrd.buffer_size > 0 && hrd.initial_buffer_fullness <= hrd.buffer_size);
}

#[test]
fn picture_and_slice_parameters_of_the_idr() {
    let mut c = core();
    enc(&mut c, &p640(), false).unwrap();
    let pic = pic_of(&c);
    let p = pic.pic();
    let coded = c
        .backend()
        .calls
        .iter()
        .find_map(|x| {
            if let Call::CreateCoded(_, id) = x {
                Some(*id)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(p.coded_buf, coded);
    assert_eq!(p.CurrPic.picture_id, SURFACES[1]);
    assert_eq!(
        (p.CurrPic.TopFieldOrderCnt, p.CurrPic.BottomFieldOrderCnt),
        (0, 0)
    );
    assert_eq!(p.frame_num, 0);
    assert_eq!(p.pic_init_qp, 26);
    assert_eq!(p.pic_fields & 1, 1, "idr_pic_flag");
    assert_eq!((p.pic_fields >> 1) & 3, 1, "reference_pic_flag");
    assert_eq!((p.pic_fields >> 3) & 1, 0, "CAVLC");
    assert_eq!(
        (p.pic_fields >> 9) & 1,
        1,
        "deblocking_filter_control_present_flag"
    );
    assert!(
        p.ReferenceFrames
            .iter()
            .all(|r| r.flags == VA_PICTURE_H264_INVALID && r.picture_id == VA_INVALID_SURFACE)
    );
    let s = pic.slice();
    assert_eq!(s.slice_type, 2);
    assert_eq!((s.macroblock_address, s.num_macroblocks), (0, 40 * 23));
    assert_eq!(s.idr_pic_id, 0);
    assert_eq!(s.slice_qp_delta, 0);
    assert!(
        s.RefPicList0
            .iter()
            .all(|r| r.flags == VA_PICTURE_H264_INVALID)
    );
}

// ---------------------------------------------------------------- progression

#[test]
fn p_frames_reference_the_previous_reconstruction_and_count_frame_num_and_poc() {
    let mut c = core();
    let p = p640();
    enc(&mut c, &p, false).unwrap();
    let mut prev = SURFACES[1];
    for n in 1u32..=5 {
        let out = enc(&mut c, &p, false).unwrap();
        assert!(!out.keyframe);
        let pic = pic_of(&c);
        assert!(pic.seq().is_none(), "no sequence buffer on a P frame");
        assert_eq!(
            pic.types().len(),
            2,
            "picture and slice only: {:?}",
            pic.types()
        );
        let pp = pic.pic();
        assert_eq!(pp.pic_fields & 1, 0);
        assert_eq!(pp.frame_num as u32, n);
        assert_eq!(pp.CurrPic.TopFieldOrderCnt, 2 * n as i32);
        assert_eq!(pp.ReferenceFrames[0].picture_id, prev);
        assert_eq!(pp.ReferenceFrames[0].frame_idx, n - 1);
        assert_eq!(
            pp.ReferenceFrames[0].flags & VA_PICTURE_H264_SHORT_TERM_REFERENCE,
            VA_PICTURE_H264_SHORT_TERM_REFERENCE
        );
        assert_eq!(pp.ReferenceFrames[1].flags, VA_PICTURE_H264_INVALID);
        let cur = pp.CurrPic.picture_id;
        assert_ne!(cur, prev, "ping-pong");
        assert!(SURFACES[1..].contains(&cur));
        let s = pic.slice();
        assert_eq!(s.slice_type, 0);
        assert_eq!(s.RefPicList0[0].picture_id, prev);
        assert_eq!(s.RefPicList1[0].flags, VA_PICTURE_H264_INVALID);
        assert_eq!(s.num_ref_idx_l0_active_minus1, 0);
        assert_eq!(pic.surface, SURFACES[0]);
        prev = cur;
    }
}

#[test]
fn frame_num_wraps_at_max_frame_num() {
    let mut c = core();
    let p = p640();
    let mut seen = Vec::new();
    for _ in 0..40 {
        enc(&mut c, &p, false).unwrap();
        seen.push(pic_of(&c).pic().frame_num as u32);
    }
    let want: Vec<u32> = (0..40).map(|n| n % headers::MAX_FRAME_NUM).collect();
    assert_eq!(seen, want);
    // POC keeps counting (type 2: 2 * (FrameNumOffset + frame_num)).
    assert_eq!(pic_of(&c).pic().CurrPic.TopFieldOrderCnt, 2 * 39);
}

#[test]
fn forced_keyframe_restarts_frame_num_and_poc_and_bumps_idr_pic_id() {
    let mut c = core();
    let p = p640();
    enc(&mut c, &p, false).unwrap();
    enc(&mut c, &p, false).unwrap();
    enc(&mut c, &p, false).unwrap();
    let out = enc(&mut c, &p, true).unwrap();
    assert!(out.keyframe);
    let pic = pic_of(&c);
    let pp = pic.pic();
    assert_eq!(pp.pic_fields & 1, 1);
    assert_eq!((pp.frame_num, pp.CurrPic.TopFieldOrderCnt), (0, 0));
    assert!(
        pp.ReferenceFrames
            .iter()
            .all(|r| r.flags == VA_PICTURE_H264_INVALID)
    );
    assert_eq!(pic.slice().idr_pic_id, 1);
    assert!(pic.seq().is_some(), "SPS buffers with every IDR");
    // The next frame is a P frame again, counting from the new IDR.
    let out = enc(&mut c, &p, false).unwrap();
    assert!(!out.keyframe);
    assert_eq!(pic_of(&c).pic().frame_num, 1);
    // Two forced IDRs in a row differ in idr_pic_id.
    enc(&mut c, &p, true).unwrap();
    enc(&mut c, &p, true).unwrap();
    assert_eq!(pic_of(&c).slice().idr_pic_id, 3);
}

#[test]
fn an_idr_comes_every_fps_times_ten_frames() {
    let mut c = core_with(EncoderConfig { fps: 2, ..cfg() }, ALL_PACKED, Fake::new());
    let p = p640();
    let mut keys = Vec::new();
    for n in 0..45 {
        if enc(&mut c, &p, false).unwrap().keyframe {
            keys.push(n);
        }
    }
    assert_eq!(keys, vec![0, 20, 40]);
    assert_eq!(pic_of(&c).slice().idr_pic_id, 2);
}

#[test]
fn recon_surfaces_restart_at_the_first_after_an_idr() {
    let mut c = core();
    let p = p640();
    enc(&mut c, &p, false).unwrap();
    enc(&mut c, &p, false).unwrap();
    enc(&mut c, &p, true).unwrap();
    assert_eq!(pic_of(&c).pic().CurrPic.picture_id, SURFACES[1]);
}

// ---------------------------------------------------------------- packed headers

#[test]
fn packed_sps_pps_and_slice_headers_are_ours_and_parse_back() {
    let mut c = core();
    let p = p640();
    enc(&mut c, &p, false).unwrap();
    enc(&mut c, &p, false).unwrap();
    enc(&mut c, &p, true).unwrap();
    let pic = pic_of(&c);
    let params: Vec<VAEncPackedHeaderParameterBuffer> = pic
        .find(VAEncPackedHeaderParameterBufferType)
        .into_iter()
        .map(|b| read_pod(b))
        .collect();
    let datas = pic.find(VAEncPackedHeaderDataBufferType);
    assert_eq!(params.len(), 3);
    assert_eq!(
        params.iter().map(|p| p.type_).collect::<Vec<_>>(),
        vec![
            VAEncPackedHeaderSequence,
            VAEncPackedHeaderPicture,
            VAEncPackedHeaderSlice
        ]
    );
    // SPS and PPS: whole NAL units with start code and emulation prevention, flagged as such.
    let g = Geometry::new(640, 360).unwrap();
    assert_eq!(*datas[0], headers::sps_nal(&g, 31));
    assert_eq!(*datas[1], headers::pps_nal());
    for i in 0..2 {
        assert_eq!(params[i].bit_length as usize, datas[i].len() * 8);
        assert_eq!(params[i].has_emulation_bytes, 1);
    }
    // The slice header: start code, NAL header, header bits only.
    let sh = headers::slice_header_packed(&headers::SliceHeader {
        idr: true,
        idr_pic_id: 1,
        frame_num: 0,
        slice_qp_delta: 0,
    });
    assert_eq!(*datas[2], sh.data);
    assert_eq!(params[2].bit_length, sh.bit_length);
    assert_eq!(params[2].has_emulation_bytes, 0);
    let parsed = parse_slice(datas[2][4], &datas[2][5..], 4);
    assert_eq!((parsed.frame_num, parsed.idr_pic_id), (0, Some(1)));
}

#[test]
fn packed_slice_header_follows_frame_num_of_p_frames() {
    let mut c = core();
    let p = p640();
    for _ in 0..4 {
        enc(&mut c, &p, false).unwrap();
    }
    let pic = pic_of(&c);
    let datas = pic.find(VAEncPackedHeaderDataBufferType);
    assert_eq!(datas.len(), 1, "only the slice header on a P frame");
    let s = parse_slice(datas[0][4], &datas[0][5..], 4);
    assert_eq!((s.slice_type, s.frame_num, s.idr_pic_id), (0, 3, None));
}

#[test]
fn headers_the_driver_does_not_pack_are_left_to_it_per_kind() {
    // Only the slice header is supported: no SPS/PPS packed buffers.
    let mut c = core_with(cfg(), VA_ENC_PACKED_HEADER_SLICE, Fake::new());
    enc(&mut c, &p640(), false).unwrap();
    let pic = pic_of(&c);
    let kinds: Vec<u32> = pic
        .find(VAEncPackedHeaderParameterBufferType)
        .into_iter()
        .map(|b| read_pod::<VAEncPackedHeaderParameterBuffer>(b).type_)
        .collect();
    assert_eq!(kinds, vec![VAEncPackedHeaderSlice]);
}

#[test]
fn without_packed_header_support_no_packed_buffers_are_sent() {
    let mut c = core_with(cfg(), 0, Fake::new());
    enc(&mut c, &p640(), false).unwrap();
    let pic = pic_of(&c);
    assert!(pic.find(VAEncPackedHeaderParameterBufferType).is_empty());
    assert!(pic.find(VAEncPackedHeaderDataBufferType).is_empty());
    assert!(pic.seq().is_some() && !pic.find(VAEncSliceParameterBufferType).is_empty());
}

#[test]
fn driver_generated_headers_get_our_sps_and_pps_when_missing_before_the_idr() {
    let mut c = core_with(cfg(), 0, Fake::new());
    let out = enc(&mut c, &p640(), false).unwrap();
    assert!(out.keyframe);
    let types: Vec<u8> = nal_units(&out.annexb).iter().map(|n| nal_type(n)).collect();
    assert_eq!(types, vec![7, 8, 5]);
    let g = Geometry::new(640, 360).unwrap();
    assert!(out.annexb.starts_with(&headers::sps_nal(&g, 31)));
    // P frames are untouched.
    let out = enc(&mut c, &p640(), false).unwrap();
    assert!(!out.keyframe);
    let types: Vec<u8> = nal_units(&out.annexb).iter().map(|n| nal_type(n)).collect();
    assert_eq!(types, vec![1]);
}

#[test]
fn driver_headers_are_kept_and_not_duplicated() {
    let mut fake = Fake::new();
    fake.driver_writes_parameter_sets = true;
    let mut c = core_with(cfg(), 0, fake);
    let out = enc(&mut c, &p640(), false).unwrap();
    let types: Vec<u8> = nal_units(&out.annexb).iter().map(|n| nal_type(n)).collect();
    assert_eq!(types, vec![7, 8, 5]);
}

#[test]
fn a_missing_pps_alone_is_added_after_the_drivers_sps() {
    let g = Geometry::new(640, 360).unwrap();
    let mut fake = Fake::new();
    fake.output = Some(vec![
        headers::sps_nal(&g, 31),
        vec![0, 0, 0, 1, 0x65, 1, 2, 3],
    ]);
    let mut c = core_with(cfg(), 0, fake);
    let out = enc(&mut c, &p640(), false).unwrap();
    let types: Vec<u8> = nal_units(&out.annexb).iter().map(|n| nal_type(n)).collect();
    assert_eq!(types, vec![7, 8, 5]);
}

#[test]
fn packed_mode_output_is_returned_as_the_driver_wrote_it() {
    let mut c = core();
    let out = enc(&mut c, &p640(), false).unwrap();
    let g = Geometry::new(640, 360).unwrap();
    let mut want = headers::sps_nal(&g, 31);
    want.extend(headers::pps_nal());
    want.extend([0, 0, 0, 1, 0x65, 0x88, 0x84, 0x21, 0xA0]);
    assert_eq!(out.annexb, want);
}

// ---------------------------------------------------------------- bitrate

#[test]
fn a_bitrate_change_sends_a_new_rate_control_buffer_once() {
    let mut c = core();
    let p = p640();
    enc(&mut c, &p, false).unwrap();
    enc(&mut c, &p, false).unwrap();
    assert!(
        pic_of(&c).rc().is_none(),
        "no misc buffers while nothing changes"
    );
    c.set_bitrate_kbps(300).unwrap();
    enc(&mut c, &p, false).unwrap();
    let pic = pic_of(&c);
    assert_eq!(pic.rc().expect("new rate control").bits_per_second, 300_000);
    let hrd: VAEncMiscParameterHRD = read_pod(&pic.misc(VAEncMiscParameterTypeHRD).unwrap());
    assert!(hrd.buffer_size <= 300_000);
    assert!(!pic.find(VAEncMiscParameterBufferType).is_empty());
    enc(&mut c, &p, false).unwrap();
    assert!(pic_of(&c).rc().is_none(), "sent once");
    // The next IDR carries the new rate in the sequence parameters.
    enc(&mut c, &p, true).unwrap();
    let pic = pic_of(&c);
    assert_eq!(pic.seq().unwrap().bits_per_second, 300_000);
    assert_eq!(pic.rc().unwrap().bits_per_second, 300_000);
}

#[test]
fn setting_the_same_bitrate_sends_nothing() {
    let mut c = core();
    let p = p640();
    enc(&mut c, &p, false).unwrap();
    c.set_bitrate_kbps(800).unwrap();
    enc(&mut c, &p, false).unwrap();
    assert!(pic_of(&c).rc().is_none());
}

#[test]
fn zero_bitrate_is_rejected_and_changes_nothing() {
    let mut c = core();
    assert!(matches!(c.set_bitrate_kbps(0), Err(Error::InvalidInput(_))));
    enc(&mut c, &p640(), false).unwrap();
    assert_eq!(pic_of(&c).rc().unwrap().bits_per_second, 800_000);
}

// ---------------------------------------------------------------- output

#[test]
fn a_segment_chain_is_concatenated_in_order() {
    let mut fake = Fake::new();
    fake.output = Some(vec![vec![0, 0, 0, 1, 0x65, 1], vec![2, 3], vec![], vec![4]]);
    let mut c = core_with(cfg(), ALL_PACKED, fake);
    let out = enc(&mut c, &p640(), false).unwrap();
    // headers were not written by the fake driver here, so ours are prepended
    assert!(out.annexb.ends_with(&[0, 0, 0, 1, 0x65, 1, 2, 3, 4]));
}

#[test]
fn read_segments_walks_next_pointers_and_handles_null() {
    let mut a = VACodedBufferSegment::zeroed();
    let mut b = VACodedBufferSegment::zeroed();
    let (pa, pb) = (vec![1u8, 2, 3], vec![4u8, 5]);
    a.size = 3;
    a.buf = pa.as_ptr() as *mut c_void;
    b.size = 2;
    b.buf = pb.as_ptr() as *mut c_void;
    a.next = &mut b as *mut _ as *mut c_void;
    // SAFETY: both segments and payloads outlive the call.
    let got = unsafe { read_segments(&a as *const _ as *const c_void) }.unwrap();
    assert_eq!(got, vec![1, 2, 3, 4, 5]);
    // SAFETY: null is allowed.
    assert_eq!(
        unsafe { read_segments(std::ptr::null()) }.unwrap(),
        Vec::<u8>::new()
    );
    let pb = &raw mut b;
    // SAFETY: `pb` points to `b`, which is alive; closing the chain makes a cycle that must not hang.
    unsafe { (*pb).next = &raw mut a as *mut c_void };
    // SAFETY: as above.
    assert!(unsafe { read_segments(&a as *const _ as *const c_void) }.is_err());
}

#[test]
fn an_empty_coded_buffer_is_an_error_and_the_next_frame_is_an_idr() {
    let mut fake = Fake::new();
    fake.output = Some(vec![]);
    let mut c = core_with(cfg(), ALL_PACKED, fake);
    let p = p640();
    assert!(matches!(enc(&mut c, &p, false), Err(Error::Output(_))));
    let out = enc(&mut c, &p, false).unwrap();
    assert!(out.keyframe);
    assert_eq!(pic_of(&c).slice().idr_pic_id, 1);
}

// ---------------------------------------------------------------- errors

/// Every parameter buffer created for a picture is destroyed, in the same slice of calls
/// (libva does not free them at vaEndPicture).
fn assert_buffers_balanced(calls: &[Call], what: &str) {
    let created: Vec<VABufferID> = calls
        .iter()
        .filter_map(|x| {
            if let Call::Create(_, id) = x {
                Some(*id)
            } else {
                None
            }
        })
        .collect();
    let mut destroyed: Vec<VABufferID> = calls
        .iter()
        .filter_map(|x| {
            if let Call::Destroy(id) = x {
                Some(*id)
            } else {
                None
            }
        })
        .collect();
    assert!(!created.is_empty(), "{what}: no buffers created");
    let mut want = created.clone();
    want.sort_unstable();
    destroyed.sort_unstable();
    assert_eq!(want, destroyed, "{what}: created vs destroyed");
}

#[test]
fn p_frame_buffers_are_destroyed_after_end_picture() {
    let mut c = core();
    let p = p640();
    enc(&mut c, &p, false).unwrap();
    let before = c.backend().calls.len();
    enc(&mut c, &p, false).unwrap();
    assert_buffers_balanced(&c.backend().calls[before..], "P");
}

#[test]
fn buffers_are_destroyed_when_a_step_after_end_picture_fails() {
    for name in ["vaSyncSurface", "vaMapBuffer", "vaUnmapBuffer"] {
        let mut c = core();
        let before = c.backend().calls.len();
        c.backend_mut().fail = Some(name);
        assert!(enc(&mut c, &p640(), false).is_err(), "{name}");
        assert_buffers_balanced(&c.backend().calls[before..], name);
    }
}

#[test]
fn a_failing_begin_names_the_call_destroys_the_buffers_and_forces_an_idr() {
    let mut c = core();
    let p = p640();
    enc(&mut c, &p, false).unwrap();
    enc(&mut c, &p, false).unwrap();
    let before = c.backend().calls.len();
    c.backend_mut().fail = Some("vaBeginPicture");
    let err = enc(&mut c, &p, false).unwrap_err();
    match &err {
        Error::Va { call, .. } => assert_eq!(*call, "vaBeginPicture"),
        other => panic!("{other:?}"),
    }
    let after = &c.backend().calls[before..];
    let created = after
        .iter()
        .filter(|x| matches!(x, Call::Create(..)))
        .count();
    let destroyed = after
        .iter()
        .filter(|x| matches!(x, Call::Destroy(_)))
        .count();
    assert!(
        created > 0 && created == destroyed,
        "created {created}, destroyed {destroyed}"
    );
    c.backend_mut().fail = None;
    let out = enc(&mut c, &p, false).unwrap();
    assert!(out.keyframe, "recover on an IDR");
}

#[test]
fn a_failing_render_ends_the_picture_and_destroys_the_buffers() {
    let mut c = core();
    let before = c.backend().calls.len();
    c.backend_mut().fail = Some("vaRenderPicture");
    assert!(matches!(
        enc(&mut c, &p640(), false),
        Err(Error::Va {
            call: "vaRenderPicture",
            ..
        })
    ));
    let after = &c.backend().calls[before..];
    assert!(after.contains(&Call::End), "the begun picture is ended");
    assert!(after.iter().any(|x| matches!(x, Call::Destroy(_))));
}

#[test]
fn failures_in_upload_end_sync_and_map_are_reported_by_name() {
    for (name, want) in [
        ("upload", "upload"),
        ("vaEndPicture", "vaEndPicture"),
        ("vaSyncSurface", "vaSyncSurface"),
        ("vaMapBuffer", "vaMapBuffer"),
        ("vaCreateBuffer", "vaCreateBuffer"),
    ] {
        let mut c = core();
        c.backend_mut().fail = Some(name);
        match enc(&mut c, &p640(), false) {
            Err(Error::Va { call, .. }) => assert_eq!(call, want),
            other => panic!("{name}: {other:?}"),
        }
    }
}

#[test]
fn an_unmap_failure_after_a_good_frame_is_an_error_too() {
    let mut c = core();
    c.backend_mut().fail = Some("vaUnmapBuffer");
    assert!(matches!(
        enc(&mut c, &p640(), false),
        Err(Error::Va {
            call: "vaUnmapBuffer",
            ..
        })
    ));
}

#[test]
fn input_planes_that_are_too_small_are_invalid_input_and_touch_nothing() {
    let mut c = core();
    let calls = c.backend().calls.len();
    let p = p640();
    let r = c.encode(&p.y[..1000], &p.u, &p.v, (640, 320, 320), false);
    assert!(matches!(r, Err(Error::InvalidInput(_))));
    let r = c.encode(&p.y, &p.u[..10], &p.v, (640, 320, 320), false);
    assert!(matches!(r, Err(Error::InvalidInput(_))));
    let r = c.encode(&p.y, &p.u, &p.v, (100, 320, 320), false);
    assert!(
        matches!(r, Err(Error::InvalidInput(_))),
        "stride below the width"
    );
    assert_eq!(c.backend().calls.len(), calls);
    // And the encoder still starts on an IDR afterwards.
    assert!(enc(&mut c, &p, false).unwrap().keyframe);
}

#[test]
fn strides_wider_than_the_width_are_accepted() {
    let mut c = core();
    let (w, h, stride) = (640usize, 360usize, 704usize);
    let y = vec![1u8; stride * h];
    let u = vec![2u8; stride / 2 * h / 2];
    let v = vec![3u8; stride / 2 * h / 2];
    let out = c
        .encode(&y, &u, &v, (stride, stride / 2, stride / 2), false)
        .unwrap();
    assert!(out.keyframe);
    let _ = w;
}

#[test]
fn odd_sizes_encode_with_cropping_to_even() {
    let cfg = EncoderConfig {
        width: 641,
        height: 361,
        ..cfg()
    };
    let mut c = core_with(cfg, ALL_PACKED, Fake::new());
    let (w, h) = (641usize, 361usize);
    let y = vec![1u8; w * h];
    let u = vec![2u8; w.div_ceil(2) * h.div_ceil(2)];
    let v = u.clone();
    let out = c
        .encode(&y, &u, &v, (w, w.div_ceil(2), w.div_ceil(2)), false)
        .unwrap();
    assert!(out.keyframe);
    let seq = pic_of(&c).seq().unwrap();
    assert_eq!(
        (seq.picture_width_in_mbs, seq.picture_height_in_mbs),
        (40, 23)
    );
    assert_eq!(seq.frame_crop_bottom_offset, 4);
}

#[test]
fn bigger_frames_pick_a_higher_level() {
    let cfg = EncoderConfig {
        width: 1920,
        height: 1080,
        ..cfg()
    };
    let mut c = core_with(cfg, ALL_PACKED, Fake::new());
    enc(&mut c, &planes(1920, 1080), false).unwrap();
    let seq = pic_of(&c).seq().unwrap();
    assert_eq!(seq.level_idc, 40);
    assert_eq!(seq.frame_crop_bottom_offset, 4);
    let _ = pod_bytes(&seq);
}
